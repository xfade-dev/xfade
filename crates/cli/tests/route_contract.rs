mod common;

use axum::http::StatusCode;
use common::{setup_test_core_for_tool, spawn_proxy_with_svc, MockAction, MockServer};
use xfade_core::model_alias::{RouteSource, Tier};
use xfade_core::models::{Provider, ProviderProtocol, ToolKind};
use xfade_core::proxy::ProxyService;

fn ok_chat_json() -> String {
    r#"{"id":"c1","choices":[{"message":{"role":"assistant","content":"ok"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#.to_string()
}

async fn post_chat(proxy_url: &str, token: &str, model: &str) -> reqwest::Response {
    reqwest::Client::new()
        .post(format!("{proxy_url}/v1/chat/completions"))
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/json")
        .body(
            serde_json::json!({
                "model": model,
                "messages": [{"role": "user", "content": "hi"}]
            })
            .to_string(),
        )
        .send()
        .await
        .unwrap()
}

/// C1: Matrix priority overrides routes order and model name.
#[tokio::test]
async fn c1_matrix_priority_orders_execution_ahead_of_routes() {
    let dir = tempfile::tempdir().unwrap();
    let devops = MockServer::spawn(MockAction::StatusJson(StatusCode::OK, ok_chat_json())).await;
    let office = MockServer::spawn(MockAction::StatusJson(StatusCode::OK, ok_chat_json())).await;
    let core = setup_test_core_for_tool(
        &dir,
        ToolKind::OpenCode,
        &[
            ("devops", &devops.url, ProviderProtocol::Chat),
            ("office", &office.url, ProviderProtocol::Chat),
        ],
    );
    core.db()
        .upsert_tier_route(
            "opencode",
            Tier::Balanced,
            "office",
            "office-sonnet",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();
    core.db()
        .upsert_tier_route(
            "opencode",
            Tier::Balanced,
            "devops",
            "devops-sonnet",
            Some(2),
            None,
            RouteSource::Manual,
        )
        .unwrap();

    let svc = ProxyService::new(core);
    let tok = svc.token_manager.get_or_create(ToolKind::OpenCode).unwrap();
    let (url, _) = spawn_proxy_with_svc(svc).await;
    let resp = post_chat(&url, &tok, "sonnet").await;
    assert_eq!(resp.status(), 200);
    assert_eq!(office.requests.lock().unwrap().len(), 1);
    assert_eq!(devops.requests.lock().unwrap().len(), 0);
    assert_eq!(
        office.requests.lock().unwrap()[0].model_field().as_deref(),
        Some("office-sonnet")
    );
}

/// C2: Provider in routes but NOT in matrix is NotInMatrix and never attempted.
#[tokio::test]
async fn c2_provider_outside_matrix_is_never_attempted() {
    let dir = tempfile::tempdir().unwrap();
    let devops = MockServer::spawn(MockAction::StatusJson(
        StatusCode::INTERNAL_SERVER_ERROR,
        r#"{"error":"boom"}"#.into(),
    ))
    .await;
    let office = MockServer::spawn(MockAction::StatusJson(StatusCode::OK, ok_chat_json())).await;
    let core = setup_test_core_for_tool(
        &dir,
        ToolKind::OpenCode,
        &[
            ("devops", &devops.url, ProviderProtocol::Chat),
            ("office", &office.url, ProviderProtocol::Chat),
        ],
    );
    core.db()
        .upsert_tier_route(
            "opencode",
            Tier::Balanced,
            "devops",
            "devops-sonnet",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();

    let svc = ProxyService::new(core);
    let tok = svc.token_manager.get_or_create(ToolKind::OpenCode).unwrap();
    let (url, _) = spawn_proxy_with_svc(svc).await;
    let resp = post_chat(&url, &tok, "sonnet").await;
    assert!(resp.status().is_server_error());
    assert_eq!(devops.requests.lock().unwrap().len(), 1);
    assert_eq!(office.requests.lock().unwrap().len(), 0);
}

/// C3: Tool-specific matrix row can include a registered provider outside tool_routes.
#[tokio::test]
async fn c3_tool_specific_matrix_can_use_provider_outside_routes() {
    let dir = tempfile::tempdir().unwrap();
    let devops = MockServer::spawn(MockAction::StatusJson(StatusCode::OK, ok_chat_json())).await;
    let extra = MockServer::spawn(MockAction::StatusJson(StatusCode::OK, ok_chat_json())).await;
    let core = setup_test_core_for_tool(
        &dir,
        ToolKind::OpenCode,
        &[("devops", &devops.url, ProviderProtocol::Chat)],
    );
    core.secrets().set("ref:extra", "sk-extra").unwrap();
    core.db()
        .upsert(
            &Provider::new("extra", ToolKind::OpenCode, Some(extra.url.clone()))
                .with_protocol(ProviderProtocol::Chat),
        )
        .unwrap();
    core.db()
        .upsert_tier_route(
            "opencode",
            Tier::Balanced,
            "extra",
            "extra-sonnet",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();

    let svc = ProxyService::new(core);
    let tok = svc.token_manager.get_or_create(ToolKind::OpenCode).unwrap();
    let (url, _) = spawn_proxy_with_svc(svc).await;
    let resp = post_chat(&url, &tok, "sonnet").await;
    assert_eq!(resp.status(), 200);
    assert_eq!(extra.requests.lock().unwrap().len(), 1);
    assert_eq!(devops.requests.lock().unwrap().len(), 0);
}

/// C4: Global '*' row is constrained to tool's routes (R3); otherwise falls back to Legacy.
#[tokio::test]
async fn c4_global_wildcard_outside_tool_routes_falls_back_to_legacy() {
    let dir = tempfile::tempdir().unwrap();
    let devops = MockServer::spawn(MockAction::StatusJson(StatusCode::OK, ok_chat_json())).await;
    let office = MockServer::spawn(MockAction::StatusJson(StatusCode::OK, ok_chat_json())).await;
    let core = setup_test_core_for_tool(
        &dir,
        ToolKind::OpenCode,
        &[("office", &office.url, ProviderProtocol::Chat)],
    );
    core.secrets().set("ref:devops", "sk-devops").unwrap();
    core.db()
        .upsert(
            &Provider::new("devops", ToolKind::OpenCode, Some(devops.url.clone()))
                .with_protocol(ProviderProtocol::Chat),
        )
        .unwrap();
    core.db()
        .upsert_tier_route(
            "*",
            Tier::Balanced,
            "devops",
            "devops-sonnet",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();

    let svc = ProxyService::new(core);
    let tok = svc.token_manager.get_or_create(ToolKind::OpenCode).unwrap();
    let (url, _) = spawn_proxy_with_svc(svc).await;
    let resp = post_chat(&url, &tok, "claude-sonnet-5-5").await;
    assert_eq!(resp.status(), 200);
    assert_eq!(office.requests.lock().unwrap().len(), 1);
    assert_eq!(devops.requests.lock().unwrap().len(), 0);
    assert_eq!(
        office.requests.lock().unwrap()[0].model_field().as_deref(),
        Some("claude-sonnet-5-5")
    );
}

/// C6: codex requesting gpt-5 is never rewritten to Claude via '*'.
#[tokio::test]
async fn c6_codex_gpt5_is_never_rewritten_to_claude() {
    let dir = tempfile::tempdir().unwrap();
    let devops = MockServer::spawn(MockAction::StatusJson(StatusCode::OK, ok_chat_json())).await;
    let core = setup_test_core_for_tool(
        &dir,
        ToolKind::Codex,
        &[("devops", &devops.url, ProviderProtocol::Chat)],
    );
    core.db()
        .upsert_tier_route(
            "*",
            Tier::Balanced,
            "devops",
            "claude-sonnet-5-5",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();

    let svc = ProxyService::new(core);
    let tok = svc.token_manager.get_or_create(ToolKind::Codex).unwrap();
    let (url, _) = spawn_proxy_with_svc(svc).await;
    let resp = post_chat(&url, &tok, "gpt-5").await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        devops.requests.lock().unwrap()[0].model_field().as_deref(),
        Some("gpt-5")
    );
}

/// C7: Unmatched models preserve legacy passthrough behavior.
#[tokio::test]
async fn c7_unmatched_model_preserves_legacy_passthrough() {
    let dir = tempfile::tempdir().unwrap();
    let p1 = MockServer::spawn(MockAction::StatusJson(StatusCode::OK, ok_chat_json())).await;
    let core = setup_test_core_for_tool(
        &dir,
        ToolKind::OpenCode,
        &[("p1", &p1.url, ProviderProtocol::Chat)],
    );
    let svc = ProxyService::new(core);
    let tok = svc.token_manager.get_or_create(ToolKind::OpenCode).unwrap();
    let (url, _) = spawn_proxy_with_svc(svc).await;
    let resp = post_chat(&url, &tok, "custom-passthrough-model").await;
    assert_eq!(resp.status(), 200);
    assert_eq!(
        p1.requests.lock().unwrap()[0].model_field().as_deref(),
        Some("custom-passthrough-model")
    );
}

/// C5: Open circuit skips devops in both explain and forwarding, recording CircuitOpen in excluded.
#[tokio::test]
async fn c5_open_circuit_skips_in_explain_and_forwarding() {
    let dir = tempfile::tempdir().unwrap();
    let devops = MockServer::spawn(MockAction::StatusJson(
        StatusCode::INTERNAL_SERVER_ERROR,
        "{}".into(),
    ))
    .await;
    let office = MockServer::spawn(MockAction::StatusJson(StatusCode::OK, ok_chat_json())).await;
    let core = setup_test_core_for_tool(
        &dir,
        ToolKind::OpenCode,
        &[
            ("devops", &devops.url, ProviderProtocol::Chat),
            ("office", &office.url, ProviderProtocol::Chat),
        ],
    );
    core.db()
        .upsert_tier_route(
            "opencode",
            Tier::Balanced,
            "devops",
            "devops-sonnet",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();
    core.db()
        .upsert_tier_route(
            "opencode",
            Tier::Balanced,
            "office",
            "office-sonnet",
            Some(2),
            None,
            RouteSource::Manual,
        )
        .unwrap();

    let svc = ProxyService::new(core.clone());
    let cb = svc.circuit_breaker.clone();
    // Trip devops circuit
    for _ in 0..5 {
        cb.record_failure("opencode/devops");
    }
    let mut rt = xfade_core::RuntimeSnapshot::default();
    rt.open_circuit_keys.insert("opencode/devops".into());
    let explained = core.explain_route("opencode", "sonnet", Some(&rt)).unwrap();
    assert!(explained.excluded.iter().any(|e| e.provider_id == "devops"
        && e.reason == xfade_core::router::execution::ExcludeReason::CircuitOpen));
    assert_eq!(explained.entries.len(), 1);
    assert_eq!(explained.entries[0].route_id, "office");

    let tok = svc.token_manager.get_or_create(ToolKind::OpenCode).unwrap();
    let (url, _) = spawn_proxy_with_svc(svc).await;
    let resp = post_chat(&url, &tok, "sonnet").await;
    assert_eq!(resp.status(), 200);
    assert_eq!(devops.requests.lock().unwrap().len(), 0);
    assert_eq!(office.requests.lock().unwrap().len(), 1);
}

/// C8: explain.entries order matches actual mock attempt order.
#[tokio::test]
async fn c8_explain_entries_match_actual_attempt_order() {
    let dir = tempfile::tempdir().unwrap();
    let p1 = MockServer::spawn(MockAction::StatusJson(
        StatusCode::INTERNAL_SERVER_ERROR,
        "{}".into(),
    ))
    .await;
    let p2 = MockServer::spawn(MockAction::StatusJson(StatusCode::OK, ok_chat_json())).await;
    let core = setup_test_core_for_tool(
        &dir,
        ToolKind::OpenCode,
        &[
            ("p1", &p1.url, ProviderProtocol::Chat),
            ("p2", &p2.url, ProviderProtocol::Chat),
        ],
    );
    core.db()
        .upsert_tier_route(
            "opencode",
            Tier::Balanced,
            "p2",
            "p2-sonnet",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();
    core.db()
        .upsert_tier_route(
            "opencode",
            Tier::Balanced,
            "p1",
            "p1-sonnet",
            Some(2),
            None,
            RouteSource::Manual,
        )
        .unwrap();

    let explained = core.explain_route("opencode", "sonnet", None).unwrap();
    let explained_ids: Vec<&str> = explained
        .entries
        .iter()
        .map(|e| e.route_id.as_str())
        .collect();
    assert_eq!(explained_ids, vec!["p2", "p1"]);

    let svc = ProxyService::new(core);
    let tok = svc.token_manager.get_or_create(ToolKind::OpenCode).unwrap();
    let (url, _) = spawn_proxy_with_svc(svc).await;
    let resp = post_chat(&url, &tok, "sonnet").await;
    assert_eq!(resp.status(), 200);
    assert_eq!(p2.requests.lock().unwrap().len(), 1);
    assert_eq!(p1.requests.lock().unwrap().len(), 0);
}

/// C9: routing_v2_exec=off preserves 0.16.1 legacy route order.
#[tokio::test]
async fn c9_routing_v2_exec_off_preserves_legacy_order() {
    let dir = tempfile::tempdir().unwrap();
    let devops = MockServer::spawn(MockAction::StatusJson(StatusCode::OK, ok_chat_json())).await;
    let office = MockServer::spawn(MockAction::StatusJson(StatusCode::OK, ok_chat_json())).await;
    let core = setup_test_core_for_tool(
        &dir,
        ToolKind::OpenCode,
        &[
            ("devops", &devops.url, ProviderProtocol::Chat),
            ("office", &office.url, ProviderProtocol::Chat),
        ],
    );
    core.db()
        .upsert_tier_route(
            "opencode",
            Tier::Balanced,
            "office",
            "office-sonnet",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();
    core.set_routing_v2_exec_enabled(false).unwrap();

    let svc = ProxyService::new(core);
    let tok = svc.token_manager.get_or_create(ToolKind::OpenCode).unwrap();
    let (url, _) = spawn_proxy_with_svc(svc).await;
    let resp = post_chat(&url, &tok, "sonnet").await;
    assert_eq!(resp.status(), 200);
    // Legacy order is [devops, office]
    assert_eq!(devops.requests.lock().unwrap().len(), 1);
    assert_eq!(office.requests.lock().unwrap().len(), 0);
}

/// C10: SmartRouter enabled + matrix hit bypasses intent reordering and records trace.
#[tokio::test]
async fn c10_smart_router_bypassed_when_matrix_authoritative() {
    let dir = tempfile::tempdir().unwrap();
    let devops = MockServer::spawn(MockAction::StatusJson(StatusCode::OK, ok_chat_json())).await;
    let core = setup_test_core_for_tool(
        &dir,
        ToolKind::OpenCode,
        &[("devops", &devops.url, ProviderProtocol::Chat)],
    );
    core.db().set_smart_enabled(true).unwrap();
    core.db()
        .upsert_tier_route(
            "opencode",
            Tier::Balanced,
            "devops",
            "devops-sonnet",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();

    let explained = core.explain_route("opencode", "sonnet", None).unwrap();
    assert_eq!(
        explained.mode,
        xfade_core::router::execution::ExecMode::MatrixAuthoritative
    );
    assert!(explained.resolved.unwrap().trace.iter().any(|s| s
        .detail
        .contains("smart router bypassed: matrix authoritative")));
}

/// H1 & H6: ContextHold sticks a session to fallback B even after A recovers,
/// while a different session or a request without session_id goes back to A.
#[tokio::test]
async fn h1_h6_context_hold_sticks_session_and_skips_without_session() {
    let dir = tempfile::tempdir().unwrap();
    let a = MockServer::spawn(MockAction::StatusJson(StatusCode::OK, ok_chat_json())).await;
    let b = MockServer::spawn(MockAction::StatusJson(StatusCode::OK, ok_chat_json())).await;
    let core = setup_test_core_for_tool(
        &dir,
        ToolKind::OpenCode,
        &[
            ("a", &a.url, ProviderProtocol::Chat),
            ("b", &b.url, ProviderProtocol::Chat),
        ],
    );
    core.db()
        .upsert_tier_route(
            "opencode",
            Tier::Balanced,
            "a",
            "a-sonnet",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();
    core.db()
        .upsert_tier_route(
            "opencode",
            Tier::Balanced,
            "b",
            "b-sonnet",
            Some(2),
            None,
            RouteSource::Manual,
        )
        .unwrap();

    let svc = ProxyService::new(core);
    let tok = svc.token_manager.get_or_create(ToolKind::OpenCode).unwrap();
    let cb = svc.circuit_breaker.clone();
    for _ in 0..5 {
        cb.record_failure("opencode/a");
    }
    let (url, _) = spawn_proxy_with_svc(svc).await;

    // Session s1 hits while A is open -> routed to B and held
    let r1 = reqwest::Client::new()
        .post(format!("{url}/v1/chat/completions"))
        .header("Authorization", format!("Bearer {tok}"))
        .header("x-session-id", "sess-1")
        .json(&serde_json::json!({
            "model": "sonnet",
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), 200);
    assert_eq!(b.requests.lock().unwrap().len(), 1);

    // A recovers
    cb.reset("opencode/a");

    // Same session s1 still goes to B (ContextHold!)
    let r2 = reqwest::Client::new()
        .post(format!("{url}/v1/chat/completions"))
        .header("Authorization", format!("Bearer {tok}"))
        .header("x-session-id", "sess-1")
        .json(&serde_json::json!({
            "model": "sonnet",
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status(), 200);
    assert_eq!(b.requests.lock().unwrap().len(), 2);
    assert_eq!(a.requests.lock().unwrap().len(), 0);

    // New session (distinct opener) goes to primary A
    let r3 = reqwest::Client::new()
        .post(format!("{url}/v1/chat/completions"))
        .header("Authorization", format!("Bearer {tok}"))
        .json(&serde_json::json!({
            "model": "sonnet",
            "messages": [{"role": "user", "content": "hello from session 2"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r3.status(), 200);
    assert_eq!(a.requests.lock().unwrap().len(), 1);

    // H6: request without session_id (no user opener) does not hold and goes to primary A
    let r4 = reqwest::Client::new()
        .post(format!("{url}/v1/chat/completions"))
        .header("Authorization", format!("Bearer {tok}"))
        .json(&serde_json::json!({
            "model": "sonnet",
            "messages": [{"role": "system", "content": "ping"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r4.status(), 200);
    assert_eq!(a.requests.lock().unwrap().len(), 2);
}
