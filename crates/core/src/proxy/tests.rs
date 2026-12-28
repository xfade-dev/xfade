use super::testsupport::*;
use super::*;

#[tokio::test]
async fn forwards_chat_with_replaced_auth() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "sk-real")]);
    core.db().set_routes(&["yy".into()], None, "chat").unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(
        200,
        r#"{"usage":{"prompt_tokens":10,"completion_tokens":5}}"#,
    );
    let (status, body) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"gpt-x","messages":[]}"#,
        "Bearer sk-whatever",
    )
    .await;
    assert_eq!(status, 200);
    assert!(body.contains("prompt_tokens"));
    let seen = up.last_request().await;
    assert_eq!(seen.authorization, "Bearer sk-real");
    assert!(seen.body.contains("\"model\":\"gpt-x\""));
}

async fn raw_get(url: &str, path: &str, headers: &[(&str, &str)]) -> u16 {
    let mut req = reqwest::Client::new().get(format!("{url}{path}"));
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    req.send().await.unwrap().status().as_u16()
}

#[tokio::test]
async fn loopback_listener_rejects_foreign_host_and_origin() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir, &[]);
    let url = spawn_service(ProxyService::new(core)).await;
    // DNS-rebinding style: attacker hostname resolving to 127.0.0.1.
    assert_eq!(
        raw_get(&url, "/__xfade/status", &[("Host", "evil.example:24860")]).await,
        403
    );
    // Cross-site browser request.
    assert_eq!(
        raw_get(
            &url,
            "/__xfade/status",
            &[("Origin", "https://evil.example")]
        )
        .await,
        403
    );
    assert_eq!(
        raw_get(&url, "/__xfade/status", &[("Origin", "null")]).await,
        403
    );
    // /health is covered too.
    assert_eq!(
        raw_get(&url, "/health", &[("Host", "evil.example")]).await,
        403
    );
    // Legitimate local clients still work.
    assert_eq!(raw_get(&url, "/__xfade/status", &[]).await, 200);
    assert_eq!(
        raw_get(
            &url,
            "/__xfade/status",
            &[("Origin", "http://localhost:3000")]
        )
        .await,
        200
    );
    assert_eq!(
        raw_get(&url, "/__xfade/status", &[("Host", "localhost:24860")]).await,
        200
    );
}

#[tokio::test]
async fn token_accepts_bearer_or_x_api_key_and_rejects_others() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir, &[]);
    let url = spawn_service(ProxyService::new(core).with_auth_token(Some("tok-123".into()))).await;
    assert_eq!(raw_get(&url, "/__xfade/status", &[]).await, 401);
    assert_eq!(
        raw_get(&url, "/__xfade/status", &[("Authorization", "Bearer nope")]).await,
        401
    );
    assert_eq!(
        raw_get(&url, "/__xfade/status", &[("x-api-key", "nope")]).await,
        401
    );
    assert_eq!(
        raw_get(
            &url,
            "/__xfade/status",
            &[("Authorization", "Bearer tok-123")]
        )
        .await,
        200
    );
    assert_eq!(
        raw_get(&url, "/__xfade/status", &[("x-api-key", "tok-123")]).await,
        200
    );
    // /health stays open for liveness probes.
    assert_eq!(raw_get(&url, "/health", &[]).await, 200);
}

#[tokio::test]
async fn empty_token_is_treated_as_unset() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir, &[]);
    let svc = ProxyService::new(core).with_auth_token(Some(String::new()));
    assert!(svc.auth_token.is_none());
}

#[tokio::test]
async fn non_loopback_bind_requires_token() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir, &[]);
    let err = ProxyService::new(core)
        .with_host_port("0.0.0.0", 0)
        .serve_with_shutdown(async {})
        .await
        .unwrap_err();
    assert!(err.to_string().contains("non-loopback"), "{err}");
}

#[tokio::test]
async fn no_route_returns_503() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir, &[]);
    let url = spawn_service(ProxyService::new(core)).await;
    let (status, _) = http_post_json(&url, "/v1/chat/completions", "{}", "Bearer x").await;
    assert_eq!(status, 503);
}

#[tokio::test]
async fn passthrough_model_override_rewrites_model_field() {
    // chat → chat passthrough with a model_override must rewrite the
    // `model` field of the forwarded body. Local runtimes (MLX/Ollama)
    // are chat passthrough targets — dropping the override there would
    // silently route to the wrong local model.
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    core.db()
        .set_routes(&["yy".into()], Some("qwen3-coder"), "chat")
        .unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(
        200,
        r#"{"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );
    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"gpt-x","messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    let seen = up.last_request().await;
    assert!(
        seen.body.contains("\"model\":\"qwen3-coder\""),
        "model field not rewritten: {}",
        seen.body
    );
    assert!(!seen.body.contains("gpt-x"));
}

#[tokio::test]
async fn passthrough_without_override_keeps_model_field() {
    // No model_override: the client's model must reach the upstream
    // untouched.
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    core.db().set_routes(&["yy".into()], None, "chat").unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(200, "{}");
    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"gpt-x","messages":[]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    let seen = up.last_request().await;
    assert!(seen.body.contains("\"model\":\"gpt-x\""));
}

#[tokio::test]
async fn smart_fader_routes_light_intent_local_first() {
    // Smart Fader on: an error-triage prompt must go to the local
    // (loopback) upstream even though the cloud provider is configured
    // first. Both mocks bind 127.0.0.1; tier separation comes from an
    // explicit `extra.tier` on the cloud provider.
    let dir = tempfile::tempdir().unwrap();
    let local = MockUpstream::spawn().await;
    let cloud = MockUpstream::spawn().await;
    let core = test_core(&dir, &[]);

    // Loopback URL → tier local via the base_url heuristic.
    let lp =
        crate::models::Provider::new("local", crate::models::ToolKind::Codex, Some(local.url()));
    core.add_provider(lp, Some("kl")).unwrap();

    let mut cp =
        crate::models::Provider::new("cloud", crate::models::ToolKind::Codex, Some(cloud.url()));
    cp.extra = serde_json::json!({"tier": "cloud"}); // explicit cloud
    core.add_provider(cp, Some("kc")).unwrap();

    core.db()
        .set_routes(&["cloud".into(), "local".into()], None, "chat")
        .unwrap();
    core.db().set_smart_enabled(true).unwrap();

    let url = spawn_service(ProxyService::new(core)).await;
    local.respond_with(200, "{}");
    cloud.respond_with(200, "{}");
    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"m","messages":[{"role":"user","content":"why does this fail to compile?"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(local.call_count().await, 1);
    assert_eq!(cloud.call_count().await, 0);
}

#[tokio::test]
async fn smart_fader_off_keeps_configured_order() {
    // Smart Fader off (default): same setup, but the light-intent prompt
    // must hit the cloud provider first — the configured order wins.
    let dir = tempfile::tempdir().unwrap();
    let local = MockUpstream::spawn().await;
    let cloud = MockUpstream::spawn().await;
    let core = test_core(&dir, &[]);

    let lp =
        crate::models::Provider::new("local", crate::models::ToolKind::Codex, Some(local.url()));
    core.add_provider(lp, Some("kl")).unwrap();

    let mut cp =
        crate::models::Provider::new("cloud", crate::models::ToolKind::Codex, Some(cloud.url()));
    cp.extra = serde_json::json!({"tier": "cloud"});
    core.add_provider(cp, Some("kc")).unwrap();

    core.db()
        .set_routes(&["cloud".into(), "local".into()], None, "chat")
        .unwrap();

    let url = spawn_service(ProxyService::new(core)).await;
    local.respond_with(200, "{}");
    cloud.respond_with(200, "{}");
    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"m","messages":[{"role":"user","content":"why does this fail to compile?"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(cloud.call_count().await, 1);
    assert_eq!(local.call_count().await, 0);
}

#[tokio::test]
async fn smart_fader_routes_heavy_intent_cloud_first() {
    // Smart Fader on: a big-refactor prompt must go to the cloud
    // provider even though the local provider is configured first.
    let dir = tempfile::tempdir().unwrap();
    let local = MockUpstream::spawn().await;
    let cloud = MockUpstream::spawn().await;
    let core = test_core(&dir, &[]);

    let lp =
        crate::models::Provider::new("local", crate::models::ToolKind::Codex, Some(local.url()));
    core.add_provider(lp, Some("kl")).unwrap();

    let mut cp =
        crate::models::Provider::new("cloud", crate::models::ToolKind::Codex, Some(cloud.url()));
    cp.extra = serde_json::json!({"tier": "cloud"});
    core.add_provider(cp, Some("kc")).unwrap();

    core.db()
        .set_routes(&["local".into(), "cloud".into()], None, "chat")
        .unwrap();
    core.db().set_smart_enabled(true).unwrap();

    let url = spawn_service(ProxyService::new(core)).await;
    local.respond_with(200, "{}");
    cloud.respond_with(200, "{}");
    let (status, _) = http_post_json(
            &url,
            "/v1/chat/completions",
            r#"{"model":"m","messages":[{"role":"user","content":"restructure the whole proxy module into layers"}]}"#,
            "Bearer x",
        )
        .await;
    assert_eq!(status, 200);
    assert_eq!(cloud.call_count().await, 1);
    assert_eq!(local.call_count().await, 0);
}

#[tokio::test]
async fn smart_fader_light_intent_local_500_fails_over_to_cloud() {
    // Smart Fader on, light intent: local is primary but returns 500 —
    // the failover loop must continue into the cloud bucket and the
    // request must succeed there.
    let dir = tempfile::tempdir().unwrap();
    let local = MockUpstream::spawn().await;
    let cloud = MockUpstream::spawn().await;
    let core = test_core(&dir, &[]);

    let lp =
        crate::models::Provider::new("local", crate::models::ToolKind::Codex, Some(local.url()));
    core.add_provider(lp, Some("kl")).unwrap();

    let mut cp =
        crate::models::Provider::new("cloud", crate::models::ToolKind::Codex, Some(cloud.url()));
    cp.extra = serde_json::json!({"tier": "cloud"});
    core.add_provider(cp, Some("kc")).unwrap();

    core.db()
        .set_routes(&["cloud".into(), "local".into()], None, "chat")
        .unwrap();
    core.db().set_smart_enabled(true).unwrap();

    let url = spawn_service(ProxyService::new(core)).await;
    local.respond_with(500, r#"{"error":"local model overloaded"}"#);
    cloud.respond_with(
        200,
        r#"{"choices":[{"message":{"role":"assistant","content":"ok"}}]}"#,
    );
    let (status, body) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"m","messages":[{"role":"user","content":"why does this fail to compile?"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200, "body: {body}");
    assert_eq!(local.call_count().await, 1);
    assert_eq!(cloud.call_count().await, 1);
}

#[tokio::test]
async fn smart_fader_circuit_open_local_falls_to_cloud_without_call() {
    // Smart Fader on, light intent, local circuit open after repeated
    // failures: the planner skips local entirely (no upstream call),
    // cloud serves the request.
    let dir = tempfile::tempdir().unwrap();
    let local = MockUpstream::spawn().await;
    let cloud = MockUpstream::spawn().await;
    let core = test_core(&dir, &[]);

    let lp =
        crate::models::Provider::new("local", crate::models::ToolKind::Codex, Some(local.url()));
    core.add_provider(lp, Some("kl")).unwrap();

    let mut cp =
        crate::models::Provider::new("cloud", crate::models::ToolKind::Codex, Some(cloud.url()));
    cp.extra = serde_json::json!({"tier": "cloud"});
    core.add_provider(cp, Some("kc")).unwrap();

    core.db()
        .set_routes(&["cloud".into(), "local".into()], None, "chat")
        .unwrap();
    core.db().set_smart_enabled(true).unwrap();

    let svc = ProxyService::new(core);
    let local_key = super::circuit_key(crate::models::ToolKind::Codex, "local");
    // Blow the circuit: FAIL_THRESHOLD (3) consecutive failures.
    for _ in 0..super::FAIL_THRESHOLD {
        svc.record_failure(&local_key);
    }
    assert!(svc.circuit_open(&local_key));

    let url = spawn_service(svc).await;
    cloud.respond_with(200, "{}");
    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"m","messages":[{"role":"user","content":"why does this fail to compile?"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(
        local.call_count().await,
        0,
        "circuit-open local must not be called"
    );
    assert_eq!(cloud.call_count().await, 1);
}

#[tokio::test]
async fn smart_fader_toggle_flips_routing_without_restart() {
    // `xfade proxy smart on|off` writes proxy_state.smart_enabled and
    // the daemon re-reads it per request (active_router), so flipping
    // the flag mid-flight must reroute immediately — no restart.
    let dir = tempfile::tempdir().unwrap();
    let local = MockUpstream::spawn().await;
    let cloud = MockUpstream::spawn().await;
    let core = test_core(&dir, &[]);

    let lp =
        crate::models::Provider::new("local", crate::models::ToolKind::Codex, Some(local.url()));
    core.add_provider(lp, Some("kl")).unwrap();

    let mut cp =
        crate::models::Provider::new("cloud", crate::models::ToolKind::Codex, Some(cloud.url()));
    cp.extra = serde_json::json!({"tier": "cloud"});
    core.add_provider(cp, Some("kc")).unwrap();

    core.db()
        .set_routes(&["cloud".into(), "local".into()], None, "chat")
        .unwrap();
    // smart starts OFF (default).

    let handle = core.clone();
    let url = spawn_service(ProxyService::new(core)).await;
    cloud.respond_with(200, "{}");
    local.respond_with(200, "{}");

    let light =
        r#"{"model":"m","messages":[{"role":"user","content":"why does this fail to compile?"}]}"#;

    // OFF: configured order wins → cloud serves the light prompt.
    let (status, _) = http_post_json(&url, "/v1/chat/completions", light, "Bearer x").await;
    assert_eq!(status, 200);
    assert_eq!(cloud.call_count().await, 1);
    assert_eq!(local.call_count().await, 0);

    // Flip ON mid-flight: the next light prompt goes local-first.
    handle.db().set_smart_enabled(true).unwrap();
    let (status, _) = http_post_json(&url, "/v1/chat/completions", light, "Bearer x").await;
    assert_eq!(status, 200);
    assert_eq!(
        local.call_count().await,
        1,
        "smart on must reroute without restart"
    );
    assert_eq!(
        cloud.call_count().await,
        1,
        "no extra cloud call after flip"
    );

    // Flip back OFF: configured order wins again.
    handle.db().set_smart_enabled(false).unwrap();
    let (status, _) = http_post_json(&url, "/v1/chat/completions", light, "Bearer x").await;
    assert_eq!(status, 200);
    assert_eq!(cloud.call_count().await, 2);
    assert_eq!(
        local.call_count().await,
        1,
        "smart off must restore static order"
    );
}

#[tokio::test]
async fn upstream_4xx_no_failover() {
    // Default off: even a qualifying 4xx is passed through unchanged.
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1"), ("bak", &up2.url(), "k2")]);
    core.db()
        .set_routes(&["yy".into(), "bak".into()], None, "chat")
        .unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(403, r#"{"error":"denied"}"#);
    let (status, body) = http_post_json(&url, "/v1/chat/completions", "{}", "Bearer x").await;
    assert_eq!(status, 403);
    assert!(body.contains("denied"));
    assert_eq!(up2.call_count().await, 0);
}

#[tokio::test]
async fn per_route_models_reach_each_upstream() {
    // Heterogeneous upstreams: `--route-model` gives each provider its
    // own valid model. The primary 500 forces failover so both bodies
    // are observable and must carry different `model` values.
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = test_core(
        &dir,
        &[("freebuff", &up.url(), "k1"), ("omni", &up2.url(), "k2")],
    );
    let mut models: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    models.insert("freebuff".into(), "z-ai/glm-5.3-flash".into());
    models.insert("omni".into(), "auto/best-fast".into());
    core.db()
        .set_routes_with_models(&["freebuff".into(), "omni".into()], None, "chat", &models)
        .unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(500, "boom");
    up2.respond_with(
        200,
        r#"{"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );
    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"client-model","messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        up.last_request()
            .await
            .body
            .contains(r#""model":"z-ai/glm-5.3-flash""#),
        "primary did not receive its per-route model"
    );
    assert!(
        up2.last_request()
            .await
            .body
            .contains(r#""model":"auto/best-fast""#),
        "fallback did not receive its per-route model"
    );
}

#[tokio::test]
async fn route_model_overrides_global_fallback() {
    // A provider with no explicit entry falls back to the global --model.
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1"), ("bak", &up2.url(), "k2")]);
    let mut models: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    models.insert("yy".into(), "specific-model".into());
    core.db()
        .set_routes_with_models(
            &["yy".into(), "bak".into()],
            Some("global-fallback"),
            "chat",
            &models,
        )
        .unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(500, "boom");
    up2.respond_with(200, "{}");
    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"client-model","messages":[]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    assert!(up
        .last_request()
        .await
        .body
        .contains(r#""model":"specific-model""#));
    assert!(up2
        .last_request()
        .await
        .body
        .contains(r#""model":"global-fallback""#));
}

#[tokio::test]
async fn failover_4xx_on_fails_over_on_403() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1"), ("bak", &up2.url(), "k2")]);
    core.db()
        .set_routes(&["yy".into(), "bak".into()], None, "chat")
        .unwrap();
    core.db().set_failover_4xx(true).unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(403, r#"{"error":"denied"}"#);
    up2.respond_with(200, r#"{"usage":{}}"#);
    let (status, _) = http_post_json(&url, "/v1/chat/completions", "{}", "Bearer x").await;
    assert_eq!(status, 200);
    assert_eq!(up.call_count().await, 1);
    assert_eq!(up2.call_count().await, 1);
}

#[tokio::test]
async fn failover_4xx_on_fails_over_on_model_rejection() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1"), ("bak", &up2.url(), "k2")]);
    core.db()
        .set_routes(&["yy".into(), "bak".into()], None, "chat")
        .unwrap();
    core.db().set_failover_4xx(true).unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(
        400,
        r#"{"error":{"code":"model_not_allowed","message":"not in model list"}}"#,
    );
    up2.respond_with(200, r#"{"usage":{}}"#);
    let (status, _) = http_post_json(&url, "/v1/chat/completions", "{}", "Bearer x").await;
    assert_eq!(status, 200);
    assert_eq!(up2.call_count().await, 1);
}

#[tokio::test]
async fn failover_4xx_on_ignores_non_qualifying_4xx() {
    // Even with the toggle on, a generic 400/404 is a client error and
    // must not be retried against every fallback.
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1"), ("bak", &up2.url(), "k2")]);
    core.db()
        .set_routes(&["yy".into(), "bak".into()], None, "chat")
        .unwrap();
    core.db().set_failover_4xx(true).unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(404, "not found");
    let (status, _) = http_post_json(&url, "/v1/chat/completions", "{}", "Bearer x").await;
    assert_eq!(status, 404);
    assert_eq!(up2.call_count().await, 0);
}

#[tokio::test]
async fn auth_token_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    core.db().set_routes(&["yy".into()], None, "chat").unwrap();
    let url = spawn_service(ProxyService::new(core).with_auth_token(Some("t1".into()))).await;
    let (s1, _) = http_post_json(&url, "/v1/chat/completions", "{}", "Bearer wrong").await;
    assert_eq!(s1, 401);
    up.respond_with(200, "{}");
    let (s2, _) = http_post_json(&url, "/v1/chat/completions", "{}", "Bearer t1").await;
    assert_eq!(s2, 200);
}

#[tokio::test]
async fn non_stream_usage_logged() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    core.db().set_routes(&["yy".into()], None, "chat").unwrap();
    let db = core.db().clone();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(
        200,
        r#"{"usage":{"prompt_tokens":10,"completion_tokens":5}}"#,
    );
    let _ = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"m1","messages":[]}"#,
        "Bearer x",
    )
    .await;
    let stats = db
        .stats_since(
            "2020-01-01T00:00:00Z",
            crate::store::db::StatsGroupBy::Provider,
            None,
        )
        .unwrap();
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].prompt_tokens, 10);
    assert_eq!(stats[0].completion_tokens, 5);
}

#[tokio::test]
async fn responses_and_messages_reach_correct_upstream_path() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(
        &dir,
        &[("p_resp", &up.url(), "k1"), ("p_msg", &up.url(), "k2")],
    );
    let p_resp = core
        .db()
        .get(crate::models::ToolKind::Codex, "p_resp")
        .unwrap()
        .unwrap()
        .with_protocol(crate::models::ProviderProtocol::Responses);
    core.db().upsert(&p_resp).unwrap();
    let p_msg = core
        .db()
        .get(crate::models::ToolKind::Codex, "p_msg")
        .unwrap()
        .unwrap()
        .with_protocol(crate::models::ProviderProtocol::Messages);
    core.db().upsert(&p_msg).unwrap();

    // Route pointing to Responses provider -> /v1/responses reaches /v1/responses
    core.db()
        .set_routes(&["p_resp".into()], None, "responses")
        .unwrap();
    let url = spawn_service(ProxyService::new(core.clone())).await;

    up.respond_with(200, "{}");
    let (s1, _) = http_post_json(&url, "/v1/responses", "{}", "Bearer x").await;
    assert_eq!(s1, 200);
    assert_eq!(up.last_request().await.path, "/v1/responses");

    // Route pointing to Messages provider -> /v1/messages reaches /v1/messages
    core.db()
        .set_routes(&["p_msg".into()], None, "messages")
        .unwrap();
    up.respond_with(200, "{}");
    let (s2, _) = http_post_json(&url, "/v1/messages", "{}", "Bearer x").await;
    assert_eq!(s2, 200);
    assert_eq!(up.last_request().await.path, "/v1/messages");
}

#[tokio::test]
async fn html_200_from_upstream_returns_actionable_502() {
    // Regression: a wrong base_url (missing /v1) makes gateways answer
    // 200 HTML (their web UI); relaying that broke Pi with a cryptic
    // "Stream ended without finish_reason".
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    core.db().set_routes(&["yy".into()], None, "chat").unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(200, "<!doctype html><html><body>web ui</body></html>");
    let (status, body) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"m","messages":[],"stream":true}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 502);
    assert!(body.contains("base_url"), "body: {body}");
    assert!(body.contains("yy"), "body should name the provider: {body}");
}

#[tokio::test]
async fn empty_200_body_returns_502() {
    // Locks the guard's behavior for degenerate upstreams: a 200 with an
    // empty body is treated as a broken upstream, not relayed as success.
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    core.db().set_routes(&["yy".into()], None, "chat").unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(200, "");
    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"m","messages":[]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 502);
}

#[tokio::test]
async fn stream_chat_passthrough_and_usage() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    let db = core.db().clone();
    core.db().set_routes(&["yy".into()], None, "chat").unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_sse(vec![
        r#"data: {"choices":[{"delta":{"content":"o"}}]}"#,
        r#"data: {"choices":[],"usage":{"prompt_tokens":7,"completion_tokens":1}}"#,
        "data: [DONE]",
    ]);
    let (status, body) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"m","messages":[],"stream":true}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    assert!(body.contains("\"content\":\"o\""));
    assert!(body.contains("[DONE]"));
    let stats = db
        .stats_since(
            "2020-01-01T00:00:00Z",
            crate::store::db::StatsGroupBy::Provider,
            None,
        )
        .unwrap();
    assert_eq!(stats[0].prompt_tokens, 7);
    assert_eq!(stats[0].completion_tokens, 1);
    assert!(up.last_request().await.body.contains("include_usage"));
}

#[tokio::test]
async fn failover_on_429_then_succeeds() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1"), ("bak", &up2.url(), "k2")]);
    let db = core.db().clone();
    core.db()
        .set_routes(&["yy".into(), "bak".into()], None, "chat")
        .unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(429, "rate limited");
    up2.respond_with(
        200,
        r#"{"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );
    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"m","messages":[]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(up.call_count().await, 1);
    assert_eq!(up2.call_count().await, 1);
    let stats = db
        .stats_since(
            "2020-01-01T00:00:00Z",
            crate::store::db::StatsGroupBy::Provider,
            None,
        )
        .unwrap();
    assert_eq!(stats.iter().find(|s| s.group == "yy").unwrap().errors, 1);
    assert_eq!(stats.iter().find(|s| s.group == "bak").unwrap().requests, 1);
}

#[tokio::test]
async fn circuit_opens_after_threshold_and_skips() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1"), ("bak", &up2.url(), "k2")]);
    core.db()
        .set_routes(&["yy".into(), "bak".into()], None, "chat")
        .unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(500, "boom");
    up2.respond_with(200, "{}");
    for _ in 0..super::FAIL_THRESHOLD {
        let _ = http_post_json(&url, "/v1/chat/completions", "{}", "Bearer x").await;
    }
    let calls_after_threshold = up.call_count().await;
    let _ = http_post_json(&url, "/v1/chat/completions", "{}", "Bearer x").await;
    assert_eq!(up.call_count().await, calls_after_threshold);
    assert!(up2.call_count().await > super::FAIL_THRESHOLD as usize);
}

#[tokio::test]
async fn upstream_redirects_never_reach_the_target() {
    for status in [301, 302, 303, 307, 308] {
        let dir = tempfile::tempdir().unwrap();
        let upstream = MockUpstream::spawn().await;
        let target = MockUpstream::spawn().await;
        let location = format!("{}/v1/chat/completions", target.url());
        upstream.respond_with_headers(status, &[("location", &location)], "redirect");
        let core = test_core(&dir, &[("primary", &upstream.url(), "route-secret")]);
        core.db()
            .set_routes(&["primary".into()], None, "chat")
            .unwrap();
        let url = spawn_service(ProxyService::new(core)).await;
        let (code, _) =
            http_post_json(&url, "/v1/chat/completions", "{}", "Bearer client-secret").await;
        assert!(
            code >= 400,
            "redirect {status} must not count as success: {code}"
        );
        assert_eq!(target.call_count().await, 0, "followed {status}");
        assert_eq!(
            upstream.last_request().await.authorization,
            "Bearer route-secret"
        );
    }
}

#[tokio::test]
async fn serve_with_shutdown_stops_and_releases_port() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir, &[]);
    // grab a free port
    let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);

    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let core2 = core.clone();
    let handle = tokio::spawn(async move {
        ProxyService::new(core2)
            .with_host_port("127.0.0.1", port)
            .serve_with_shutdown(async move {
                let _ = rx.await;
            })
            .await
    });
    // wait for the listener to be ready
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let resp = reqwest::get(format!("http://127.0.0.1:{port}/health"))
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);

    tx.send(()).unwrap();
    handle.await.unwrap().unwrap();

    // port released: can rebind
    let rebind = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}")).await;
    assert!(
        rebind.is_ok(),
        "port should be released after graceful shutdown"
    );
}

#[tokio::test]
async fn status_endpoint_returns_state() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    core.db()
        .set_routes(&["yy".into()], Some("gpt-x"), "chat")
        .unwrap();
    let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        ProxyService::new(core)
            .with_host_port("127.0.0.1", port)
            .serve_with_shutdown(async move {
                let _ = rx.await;
            })
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let v: serde_json::Value = reqwest::get(format!("http://127.0.0.1:{port}/__xfade/status"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["running"], true);
    assert_eq!(v["port"], port);
    assert_eq!(v["auth_enabled"], false);
    assert_eq!(v["routes"][0], "yy");
    assert_eq!(v["model_override"], "gpt-x");
    assert_eq!(v["target_protocol"], "chat");
    tx.send(()).unwrap();
    handle.await.unwrap().unwrap();
}

#[tokio::test]
async fn status_endpoint_requires_auth_token() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir, &[]);
    let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        ProxyService::new(core)
            .with_host_port("127.0.0.1", port)
            .with_auth_token(Some("t1".into()))
            .serve_with_shutdown(async move {
                let _ = rx.await;
            })
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let s = reqwest::get(format!("http://127.0.0.1:{port}/__xfade/status"))
        .await
        .unwrap()
        .status();
    assert_eq!(s, 401);
    let s2 = reqwest::Client::new()
        .get(format!("http://127.0.0.1:{port}/__xfade/status"))
        .header("Authorization", "Bearer t1")
        .send()
        .await
        .unwrap()
        .status();
    assert_eq!(s2, 200);
    tx.send(()).unwrap();
    handle.await.unwrap().unwrap();
}

// ----- C4: anthropic→openai conversion end-to-end tests -----

#[tokio::test]
async fn serve_with_shutdown_uses_configured_host_port() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir, &[]);
    let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = probe.local_addr().unwrap().port();
    drop(probe);
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        ProxyService::new(core)
            .with_host_port("127.0.0.1", port)
            .serve_with_shutdown(async move {
                let _ = rx.await;
            })
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let resp = reqwest::get(format!("http://127.0.0.1:{port}/health"))
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    tx.send(()).unwrap();
    handle.await.unwrap().unwrap();
}

// ----- C4: anthropic→openai conversion end-to-end tests -----

#[tokio::test]
async fn e2e_responses_to_chat_streaming() {
    // Codex-shaped /v1/responses request converted to chat upstream.
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    core.db()
        .set_routes(&["yy".into()], Some("glm-5-2-260617"), "chat")
        .unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_sse(vec![
            r#"data: {"id":"chatcmpl-1","choices":[{"delta":{"content":"hi"}}]}"#,
            r#"data: {"id":"chatcmpl-1","choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":2,"completion_tokens":1,"total_tokens":3}}"#,
            "data: [DONE]",
        ]);
    let (status, body) = http_post_json(
            &url,
            "/v1/responses",
            r#"{"model":"glm-5-2-260617","stream":true,"instructions":"be brief","input":[{"type":"message","role":"user","content":[{"type":"input_text","text":"hello"}]}]}"#,
            "Bearer x",
        )
        .await;
    assert_eq!(status, 200);
    assert!(body.contains("response.created"), "body: {body}");
    assert!(body.contains(r#""delta":"hi""#));
    assert!(body.contains("response.output_item.done"));
    assert!(body.contains("response.completed"));
    assert!(body.contains(r#""input_tokens":2"#));
    // upstream received a chat request with instructions as system message
    let seen = up.last_request().await;
    assert_eq!(seen.path, "/v1/chat/completions");
    let seen_v: serde_json::Value = serde_json::from_str(&seen.body).unwrap();
    assert_eq!(seen_v["model"], "glm-5-2-260617");
    assert_eq!(seen_v["messages"][0]["role"], "system");
    assert_eq!(seen_v["messages"][0]["content"], "be brief");
    assert_eq!(seen_v["messages"][1]["content"], "hello");
}

#[tokio::test]
async fn e2e_chat_to_responses_streaming_without_sse_event_lines() {
    // Pi Chat SDK (/v1/chat/completions) talking to a Responses upstream that
    // identifies events solely via JSON `type` (no SSE `event:` lines).
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let home = dir.path().join("home");
    let data = dir.path().join("data");
    let core = Core::with_paths(
        &home,
        &data,
        Arc::new(crate::store::secrets::MockStore::default()),
    )
    .unwrap();
    let mut p = crate::models::Provider::new("devops", crate::models::ToolKind::Pi, Some(up.url()));
    p.protocol = crate::models::ProviderProtocol::Responses;
    core.add_provider(p, Some("k1")).unwrap();
    core.db()
        .set_tool_routes("pi", &["devops".into()], None, "chat")
        .unwrap();

    let svc = ProxyService::new(core);
    let pi_token = svc
        .token_manager
        .get_or_create(crate::models::ToolKind::Pi)
        .unwrap();
    let url = spawn_service(svc).await;
    up.respond_sse(vec![
        r#"data: {"type":"response.created","response":{"id":"resp_e2e","model":"deepseek-v4-pro"}}"#,
        r#"data: {"type":"response.reasoning_summary_text.delta","delta":"thinking"}"#,
        r#"data: {"type":"response.output_text.delta","delta":"OK"}"#,
        r#"data: {"type":"response.completed","response":{"id":"resp_e2e","status":"completed","usage":{"input_tokens":87,"output_tokens":21,"total_tokens":108}}}"#,
        "data: [DONE]",
    ]);

    let (status, body) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"deepseek-v4-pro","stream":true,"max_tokens":128,"messages":[{"role":"user","content":"hi"}]}"#,
        &format!("Bearer {pi_token}"),
    )
    .await;

    assert_eq!(status, 200);
    assert!(body.contains(r#""content":"OK""#), "body: {body}");
    assert!(
        body.contains(r#""reasoning_content":"thinking""#),
        "body: {body}"
    );
    assert!(body.contains(r#""finish_reason":"stop""#), "body: {body}");
    assert!(body.contains(r#""prompt_tokens":87"#), "body: {body}");
    assert!(body.contains(r#""completion_tokens":21"#), "body: {body}");

    let seen = up.last_request().await;
    assert_eq!(seen.path, "/v1/responses");
    let seen_v: serde_json::Value = serde_json::from_str(&seen.body).unwrap();
    assert_eq!(seen_v["max_output_tokens"], 128);
    assert_eq!(seen_v["input"][0]["role"], "user");
    assert_eq!(seen_v["input"][0]["content"], "hi");
}

#[tokio::test]
async fn e2e_anthropic_to_openai_text() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    core.db()
        .set_routes(&["yy".into()], Some("gpt-5.6-luna"), "chat")
        .unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    // mock returns OpenAI-format response
    up.respond_with(
            200,
            r#"{"id":"r1","model":"gpt-x","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":1}}"#,
        );
    // client sends Anthropic-format request
    let (status, body) = http_post_json(
            &url,
            "/v1/messages",
            r#"{"model":"claude-sonnet-4-6","max_tokens":100,"messages":[{"role":"user","content":"say ok"}]}"#,
            "Bearer x",
        )
        .await;
    assert_eq!(status, 200);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["type"], "message");
    assert_eq!(v["content"][0]["text"], "ok");
    assert_eq!(v["stop_reason"], "end_turn");
    // upstream received OpenAI-format + model_override
    let seen = up.last_request().await;
    assert_eq!(seen.path, "/v1/chat/completions");
    let seen_v: serde_json::Value = serde_json::from_str(&seen.body).unwrap();
    assert_eq!(seen_v["model"], "gpt-5.6-luna");
    assert!(seen_v["messages"].is_array());
}

#[tokio::test]
async fn e2e_anthropic_to_openai_streaming_tool_use() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    core.db()
        .set_routes(&["yy".into()], Some("gpt-5.6-luna"), "chat")
        .unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_sse(vec![
            r#"data: {"choices":[{"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"t1","type":"function","function":{"name":"ls","arguments":"{\"path\":\""}}]}}]}"#,
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"/\"}"}}]}}]}"#,
            r#"data: {"choices":[{"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":2,"completion_tokens":4}}"#,
            "data: [DONE]",
        ]);
    let (status, body) = http_post_json(
            &url,
            "/v1/messages",
            r#"{"model":"m","max_tokens":100,"stream":true,"messages":[{"role":"user","content":"list files"}]}"#,
            "Bearer x",
        )
        .await;
    assert_eq!(status, 200);
    assert!(body.contains("message_start"));
    assert!(body.contains(r#""type":"tool_use""#));
    assert!(body.contains(r#""id":"t1""#));
    assert!(body.contains(r#""name":"ls""#));
    assert!(body.contains(r#""input_json_delta""#));
    assert!(body.contains(r#""partial_json":"{\"path\":\"/\"}""#));
    assert!(body.contains("content_block_stop"));
    assert!(body.contains("message_stop"));
}

#[tokio::test]
async fn target_messages_passthrough_regression() {
    // target=messages still goes through v0.2 passthrough, no conversion
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    core.db()
        .set_routes(&["yy".into()], None, "messages")
        .unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(
        200,
        r#"{"type":"message","content":[{"type":"text","text":"ok"}]}"#,
    );
    let (status, body) = http_post_json(
        &url,
        "/v1/messages",
        r#"{"model":"m","max_tokens":1,"messages":[{"role":"user","content":"x"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    assert!(body.contains(r#""type":"text","text":"ok""#));
    // upstream received the original Anthropic request (unconverted)
    let seen = up.last_request().await;
    assert_eq!(seen.path, "/v1/messages");
    assert!(seen.body.contains(r#""role":"user""#));
}

#[tokio::test]
async fn interrupted_stream_marked_in_logs() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    let db = core.db().clone();
    core.db().set_routes(&["yy".into()], None, "chat").unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    // Emit two SSE lines then error mid-stream.
    up.respond_sse_error(vec![
        r#"data: {"choices":[{"delta":{"content":"o"}}]}"#,
        r#"data: {"choices":[],"usage":{"prompt_tokens":2,"completion_tokens":1}}"#,
    ]);
    // Tolerate the mid-stream body error (lossy helper).
    let _ = http_post_json_lossy(
        &url,
        "/v1/chat/completions",
        r#"{"model":"m","messages":[],"stream":true}"#,
        "Bearer x",
    )
    .await;
    // Give the deferred stream-completion logger a moment to flush.
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    let logs = db.recent_request_logs(5).unwrap();
    assert!(!logs.is_empty(), "expected a request log row");
    let last = &logs[0];
    assert_eq!(last.endpoint, "chat");
    assert_eq!(last.provider_id, "yy");
    assert_eq!(last.status, 200);
    assert!(
        last.error.as_deref().unwrap_or("").contains("interrupted"),
        "expected error field set to 'upstream stream interrupted', got {:?}",
        last.error
    );
}

// ----- V2 session identity end-to-end -----

#[tokio::test]
async fn session_id_stable_across_turns_and_backfills_handover() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    let db = core.db().clone();
    core.db().set_routes(&["yy".into()], None, "chat").unwrap();
    core.db().set_handover_auto_inject_enabled(true).unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_sequence(vec![
            (
                200,
                r#"{"id":"r1","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":2}}"#,
            ),
            (
                200,
                r#"{"id":"r2","choices":[{"index":0,"message":{"role":"assistant","content":"ok2"},"finish_reason":"stop"}],"usage":{"prompt_tokens":5,"completion_tokens":3}}"#,
            ),
        ]);

    // Turn 1 of a conversation.
    let (status, headers, _body) = http_post_json_with_headers(
            &url,
            "/v1/chat/completions",
            r#"{"model":"m","messages":[{"role":"system","content":"s"},{"role":"user","content":"hello"}]}"#,
            "Bearer x",
        )
        .await;
    assert_eq!(status, 200);
    let sid = headers
        .iter()
        .find(|(k, _)| k == "x-xfade-session-id")
        .expect("session id header on turn 1")
        .1
        .clone();
    assert!(!sid.is_empty());

    // A mid-session model switch (`xfade proxy use --model` records this;
    // session_id starts NULL).
    crate::sessions::record_handover(&db, "", Some("old-m"), Some("new-m")).unwrap();

    // Turn 2: same opener, grown history → same session id.
    let (status, headers2, _body) = http_post_json_with_headers(
            &url,
            "/v1/chat/completions",
            r#"{"model":"m","messages":[{"role":"system","content":"s"},{"role":"user","content":"hello"},{"role":"assistant","content":"ok"},{"role":"user","content":"and now?"}]}"#,
            "Bearer x",
        )
        .await;
    assert_eq!(status, 200);
    let sid2 = headers2
        .iter()
        .find(|(k, _)| k == "x-xfade-session-id")
        .expect("session id header on turn 2")
        .1
        .clone();
    assert_eq!(
        sid, sid2,
        "same opener within the sticky window keeps the session"
    );

    // Both request-log rows carry the session id.
    let logs = db.recent_request_logs(5).unwrap();
    assert_eq!(logs.len(), 2);
    assert!(logs
        .iter()
        .all(|l| l.session_id.as_deref() == Some(sid.as_str())));

    // The session row folded in both turns.
    let sessions = db.list_sessions(10).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, sid);
    assert_eq!(sessions[0].prompt_tokens, 15);
    assert_eq!(sessions[0].completion_tokens, 5);
    assert_eq!(sessions[0].status, "ok");
    assert_eq!(sessions[0].tool, "codex"); // provider yy is registered under codex
    assert_eq!(sessions[0].provider_id.as_deref(), Some("yy"));
    assert_eq!(sessions[0].first_prompt.as_deref(), Some("s\nhello"));

    // The mid-session handover got backfilled onto this session and injected.
    let hs = db.list_handovers(&sid).unwrap();
    assert_eq!(hs.len(), 1);
    assert_eq!(hs[0].from_model.as_deref(), Some("old-m"));
    assert_eq!(hs[0].to_model.as_deref(), Some("new-m"));
    assert!(hs[0].injected, "handover should be marked as injected");

    // The upstream received user-level handover context on Turn 2; system untouched.
    let turn2_req = up.last_request().await;
    let turn2: serde_json::Value = serde_json::from_str(&turn2_req.body).unwrap();
    assert_eq!(turn2["messages"][0]["content"], "s");
    assert!(
        turn2["messages"].as_array().unwrap().last().unwrap()["content"]
            .as_str()
            .unwrap()
            .contains("<xfade_handover_context>"),
        "Turn 2 last user message should carry injected handover context"
    );
    assert!(
        turn2_req.body.contains("Model Transition: old-m -> new-m"),
        "Turn 2 should include model transition info"
    );

    // Turn 3: No new model switch → no re-injection.
    up.respond_sequence(vec![(
            200,
            r#"{"id":"r3","choices":[{"index":0,"message":{"role":"assistant","content":"ok3"},"finish_reason":"stop"}],"usage":{"prompt_tokens":20,"completion_tokens":4}}"#,
        )]);
    let (status, _headers3, _body) = http_post_json_with_headers(
            &url,
            "/v1/chat/completions",
            r#"{"model":"m","messages":[{"role":"system","content":"s"},{"role":"user","content":"hello"},{"role":"assistant","content":"ok"},{"role":"user","content":"and now?"},{"role":"assistant","content":"ok2"},{"role":"user","content":"turn 3"}]}"#,
            "Bearer x",
        )
        .await;
    assert_eq!(status, 200);
    let turn3_req = up.last_request().await;
    assert!(
        !turn3_req.body.contains("<xfade_handover_context>"),
        "Turn 3 body should NOT re-inject handover context"
    );
}

#[tokio::test]
async fn test_proxy_records_cost_in_request_logs_and_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    let db = core.db().clone();
    core.db().set_routes(&["yy".into()], None, "chat").unwrap();
    let url = spawn_service(ProxyService::new(core)).await;

    // Turn 1: 10_000 prompt tokens (2_000 cached), 1_000 completion tokens
    // For claude-3-7-sonnet:
    // uncached prompt: 8,000 * $3.00/M = $0.0240 = 24,000 micros
    // cached prompt:   2,000 * $0.30/M = $0.0006 =    600 micros
    // completion:      1,000 * $15.00/M = $0.0150 = 15,000 micros
    // Total Turn 1 = 39,600 micros ($0.0396)
    up.respond_sequence(vec![(
            200,
            r#"{"id":"r1","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10000,"completion_tokens":1000,"prompt_tokens_details":{"cached_tokens":2000}}}"#,
        )]);

    let (status, headers, _body) = http_post_json_with_headers(
        &url,
        "/v1/chat/completions",
        r#"{"model":"claude-3-7-sonnet","messages":[{"role":"user","content":"hello"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    let sid = headers
        .iter()
        .find(|(k, _)| k == "x-xfade-session-id")
        .expect("session id header")
        .1
        .clone();

    let logs = db.recent_request_logs(1).unwrap();
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].cost_usd_micros, 39_600);

    let sessions = db.list_sessions(1).unwrap();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].id, sid);
    assert_eq!(sessions[0].cost_usd_micros, 39_600);

    // Streaming Turn 2: same session, gpt-4o, SSE stream with usage tail
    // 1,000 prompt tokens (no cache), 500 completion tokens
    // For gpt-4o:
    // prompt:     1,000 * $2.50/M = $0.0025 = 2,500 micros
    // completion:   500 * $10.00/M = $0.0050 = 5,000 micros
    // Turn 2 = 7,500 micros ($0.0075)
    // Accumulated Session cost = 39,600 + 7,500 = 47,100 micros ($0.0471)
    up.clear_responses();
    up.respond_sse(vec![
        r#"data: {"choices":[{"delta":{"content":"streaming text"}}]}"#,
        r#"data: {"choices":[],"usage":{"prompt_tokens":1000,"completion_tokens":500}}"#,
        r#"data: [DONE]"#,
    ]);

    let (status, _headers, _body) = http_post_json_with_headers(
            &url,
            "/v1/chat/completions",
            r#"{"model":"gpt-4o","stream":true,"messages":[{"role":"user","content":"hello"},{"role":"assistant","content":"ok"},{"role":"user","content":"streaming please"}]}"#,
            "Bearer x",
        )
        .await;
    assert_eq!(status, 200);

    // Give stream logger moment to flush
    tokio::time::sleep(std::time::Duration::from_millis(60)).await;

    let logs = db.recent_request_logs(2).unwrap();
    assert_eq!(logs.len(), 2);
    assert_eq!(logs[0].cost_usd_micros, 7_500);

    let sessions = db.list_sessions(1).unwrap();
    assert_eq!(sessions[0].cost_usd_micros, 47_100);
}

#[tokio::test]
async fn test_proxy_streaming_large_response_preserves_head_usage() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    let db = core.db().clone();
    core.db().set_routes(&["yy".into()], None, "chat").unwrap();
    let url = spawn_service(ProxyService::new(core)).await;

    // Simulate Anthropic streaming:
    // 1. message_start with 50 input_tokens, 20,000 cache_read_input_tokens
    // 2. Many output text chunks totaling > 15 KB to force eviction from an 8 KB tail buffer
    // 3. message_delta with cumulative output_tokens = 500
    let mut sse_lines = Vec::new();
    sse_lines.push("event: message_start".to_string());
    sse_lines.push(r#"data: {"type":"message_start","message":{"usage":{"input_tokens":50,"cache_read_input_tokens":20000}}}"#.to_string());

    // 100 chunks of 150 bytes = 15,000 bytes > 8KB SSE_TAIL_CAP
    for _ in 0..100 {
        sse_lines.push(format!(
            r#"data: {{"choices":[{{"delta":{{"content":"{}"}}}}]}}"#,
            "a".repeat(150)
        ));
    }
    sse_lines.push("event: message_delta".to_string());
    sse_lines.push(r#"data: {"type":"message_delta","usage":{"output_tokens":500}}"#.to_string());
    sse_lines.push("data: [DONE]".to_string());

    let lines_ref: Vec<&str> = sse_lines.iter().map(|s| s.as_str()).collect();
    up.respond_sse(lines_ref);

    let (status, _headers, _body) = http_post_json_with_headers(
            &url,
            "/v1/chat/completions",
            r#"{"model":"claude-3-7-sonnet","stream":true,"messages":[{"role":"user","content":"write long text"}]}"#,
            "Bearer x",
        )
        .await;
    assert_eq!(status, 200);

    tokio::time::sleep(std::time::Duration::from_millis(60)).await;

    let logs = db.recent_request_logs(1).unwrap();
    assert_eq!(logs.len(), 1);
    // Prompt tokens should not be lost despite tail buffer overflow!
    // Total prompt: 50 uncached + 20,000 cached = 20,050
    assert_eq!(logs[0].prompt_tokens, 20_050);
    assert_eq!(logs[0].completion_tokens, 500);
    // Cost:
    // uncached: 50 * $3.00/M = 150 micros
    // cached read: 20,000 * $0.30/M = 6,000 micros
    // completion: 500 * $15.00/M = 7,500 micros
    // Total = 150 + 6,000 + 7,500 = 13,650 micros
    assert_eq!(logs[0].cost_usd_micros, 13_650);
}

#[tokio::test]
async fn test_proxy_calculates_cost_with_model_override_and_alias() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    let db = core.db().clone();
    // Route model override sets model to "claude-3-7-sonnet"
    core.db()
        .set_routes_with_models(
            &["yy".into()],
            Some("claude-3-7-sonnet"),
            "chat",
            &Default::default(),
        )
        .unwrap();
    let url = spawn_service(ProxyService::new(core)).await;

    up.respond_sequence(vec![(
            200,
            r#"{"id":"r1","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1000,"completion_tokens":200}}"#,
        )]);

    // Client request specifies generic alias "sonnet"
    let (status, _headers, _body) = http_post_json_with_headers(
        &url,
        "/v1/chat/completions",
        r#"{"model":"sonnet","messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);

    let logs = db.recent_request_logs(1).unwrap();
    assert_eq!(logs.len(), 1);
    // Cost should be calculated on claude-3-7-sonnet: 1000 * 3 + 200 * 15 = 3000 + 3000 = 6000 micros
    assert_eq!(logs[0].cost_usd_micros, 6000);
}

#[tokio::test]
async fn handover_auto_injection_off_by_default() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    let db = core.db().clone();
    core.db().set_routes(&["yy".into()], None, "chat").unwrap();
    assert!(!db.handover_auto_inject_enabled().unwrap());
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_sequence(vec![
            (
                200,
                r#"{"id":"r1","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":10,"completion_tokens":2}}"#,
            ),
            (
                200,
                r#"{"id":"r2","choices":[{"index":0,"message":{"role":"assistant","content":"ok2"},"finish_reason":"stop"}],"usage":{"prompt_tokens":5,"completion_tokens":3}}"#,
            ),
        ]);

    let (status, _headers, _body) = http_post_json_with_headers(
            &url,
            "/v1/chat/completions",
            r#"{"model":"m","messages":[{"role":"system","content":"s"},{"role":"user","content":"hello"}]}"#,
            "Bearer x",
        )
        .await;
    assert_eq!(status, 200);

    crate::sessions::record_handover(&db, "", Some("old-m"), Some("new-m")).unwrap();

    let (status, _headers2, _body) = http_post_json_with_headers(
            &url,
            "/v1/chat/completions",
            r#"{"model":"m","messages":[{"role":"system","content":"s"},{"role":"user","content":"hello"},{"role":"assistant","content":"ok"},{"role":"user","content":"and now?"}]}"#,
            "Bearer x",
        )
        .await;
    assert_eq!(status, 200);
    let turn2_req = up.last_request().await;
    assert!(
        !turn2_req.body.contains("<xfade_handover_context>"),
        "default-off must not rewrite upstream body"
    );
}

#[tokio::test]
async fn handover_not_consumed_when_upstream_fails() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    let db = core.db().clone();
    core.db().set_routes(&["yy".into()], None, "chat").unwrap();
    core.db().set_handover_auto_inject_enabled(true).unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    let ok = r#"{"id":"r","choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#;
    up.respond_sequence(vec![(200, ok), (500, r#"{"error":"boom"}"#), (200, ok)]);

    let (status, headers, _) = http_post_json_with_headers(
        &url,
        "/v1/chat/completions",
        r#"{"model":"m","messages":[{"role":"user","content":"hello"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    let sid = headers
        .iter()
        .find(|(k, _)| k == "x-xfade-session-id")
        .unwrap()
        .1
        .clone();
    crate::sessions::record_handover(&db, "", Some("a"), Some("b")).unwrap();

    let turn2 = r#"{"model":"m","messages":[{"role":"user","content":"hello"},{"role":"assistant","content":"ok"},{"role":"user","content":"next"}]}"#;
    let (status, _, _) =
        http_post_json_with_headers(&url, "/v1/chat/completions", turn2, "Bearer x").await;
    assert_ne!(status, 200, "upstream 500 must surface");
    assert!(
        !db.list_handovers(&sid).unwrap().iter().any(|h| h.injected),
        "failed request must not consume the handover"
    );
    let cutoff = crate::sessions::cutoff_rfc3339(crate::sessions::SESSION_STICKY_WINDOW_SECS);
    assert!(db
        .find_pending_handover(Some(&sid), &cutoff)
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn handover_auto_injection_anthropic_messages_endpoint() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    let db = core.db().clone();
    core.db()
        .set_routes(&["yy".into()], None, "messages")
        .unwrap();
    core.db().set_handover_auto_inject_enabled(true).unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_sequence(vec![
            (
                200,
                r#"{"id":"m1","type":"message","role":"assistant","content":[{"type":"text","text":"hello"}],"model":"claude-3-7-sonnet","stop_reason":"end_turn","usage":{"input_tokens":10,"output_tokens":2}}"#,
            ),
            (
                200,
                r#"{"id":"m2","type":"message","role":"assistant","content":[{"type":"text","text":"sure"}],"model":"claude-3-7-sonnet","stop_reason":"end_turn","usage":{"input_tokens":25,"output_tokens":4}}"#,
            ),
        ]);

    // Turn 1
    let (status, headers, _body) = http_post_json_with_headers(
            &url,
            "/v1/messages",
            r#"{"model":"claude-3-7-sonnet","system":"You are Claude.","messages":[{"role":"user","content":"hi"}]}"#,
            "Bearer x",
        )
        .await;
    assert_eq!(status, 200);
    let sid = headers
        .iter()
        .find(|(k, _)| k == "x-xfade-session-id")
        .expect("session id on turn 1")
        .1
        .clone();

    // Model switch during session
    crate::sessions::record_handover(
        &db,
        "claude",
        Some("claude-3-5-sonnet"),
        Some("claude-3-7-sonnet"),
    )
    .unwrap();

    // Turn 2
    let (status, _headers2, _body) = http_post_json_with_headers(
            &url,
            "/v1/messages",
            r#"{"model":"claude-3-7-sonnet","system":"You are Claude.","messages":[{"role":"user","content":"hi"},{"role":"assistant","content":"hello"},{"role":"user","content":"help me write code"}]}"#,
            "Bearer x",
        )
        .await;
    assert_eq!(status, 200);

    // Verify upstream received user-level handover context; system untouched.
    let req2 = up.last_request().await;
    let v: serde_json::Value = serde_json::from_str(&req2.body).unwrap();
    let sys_str = match &v["system"] {
        serde_json::Value::String(s) => s.as_str(),
        serde_json::Value::Array(a) => a[0]["text"].as_str().unwrap(),
        _ => panic!("unexpected system format"),
    };
    assert_eq!(sys_str, "You are Claude.");
    let last_user = v["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "user")
        .unwrap();
    let content = match &last_user["content"] {
        serde_json::Value::String(s) => s.as_str(),
        serde_json::Value::Array(a) => a[0]["text"].as_str().unwrap(),
        _ => panic!("unexpected content format"),
    };
    assert!(content.contains("<xfade_handover_context>"));
    assert!(content.contains("Model Transition: claude-3-5-sonnet -> claude-3-7-sonnet"));
    assert!(content.ends_with("help me write code"));

    // Verify handover record in DB is marked injected
    let hs = db.list_handovers(&sid).unwrap();
    assert_eq!(hs.len(), 1);
    assert!(hs[0].injected);
}

#[tokio::test]
async fn distinct_conversations_get_distinct_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    let db = core.db().clone();
    core.db().set_routes(&["yy".into()], None, "chat").unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(
            200,
            r#"{"id":"r","choices":[{"message":{"role":"assistant","content":"ok"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
        );

    for opener in ["first question", "a different question"] {
        let body =
            format!(r#"{{"model":"m","messages":[{{"role":"user","content":"{opener}"}}]}}"#);
        let (status, headers, _) =
            http_post_json_with_headers(&url, "/v1/chat/completions", &body, "Bearer x").await;
        assert_eq!(status, 200);
        assert!(headers
            .iter()
            .any(|(k, v)| k == "x-xfade-session-id" && !v.is_empty()));
    }
    // Two openers → two sessions.
    assert_eq!(db.list_sessions(10).unwrap().len(), 2);
}

// ── Aggregated /v1/models (`models-merge`) ────────────────────────────

fn models_catalog(ids: &[&str]) -> String {
    let data: Vec<serde_json::Value> = ids
        .iter()
        .map(|id| serde_json::json!({ "id": id, "object": "model" }))
        .collect();
    serde_json::json!({ "object": "list", "data": data }).to_string()
}

fn two_upstreams(dir: &tempfile::TempDir, up: &MockUpstream, up2: &MockUpstream) -> Core {
    test_core(
        dir,
        &[("freebuff", &up.url(), "k1"), ("omni", &up2.url(), "k2")],
    )
}

fn two_routes() -> Vec<String> {
    vec!["freebuff".to_string(), "omni".to_string()]
}

/// Spawn two upstreams and a service wired to both routes with the given
/// models-merge toggle. Returns the upstreams, a clone of the shared
/// `Database` (for asserting the persisted map), and the base URL.
async fn two_route_service(
    dir: &tempfile::TempDir,
    merge: bool,
) -> (
    MockUpstream,
    MockUpstream,
    crate::store::db::Database,
    String,
) {
    let up = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = two_upstreams(dir, &up, &up2);
    let db = core.db().clone();
    core.db()
        .set_routes_with_models(&two_routes(), None, "chat", &Default::default())
        .unwrap();
    core.db().set_models_merge_enabled(merge).unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    (up, up2, db, url)
}

fn catalog_ids(v: &serde_json::Value) -> Vec<&str> {
    v["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect()
}

#[tokio::test]
async fn models_merge_off_is_first_success_passthrough() {
    // With the toggle off, /v1/models must behave exactly as before: the
    // first successful upstream's catalog verbatim, second one never queried.
    let dir = tempfile::tempdir().unwrap();
    let (up, up2, _db, url) = two_route_service(&dir, false).await;
    let expected = models_catalog(&["m-a"]);
    up.respond_with(200, &expected);
    up2.respond_with(200, &models_catalog(&["m-b"]));

    let (status, body) = http_get(&url, "/v1/models", "Bearer x").await;
    assert_eq!(status, 200);
    assert_eq!(
        body, expected,
        "OFF must pass the first catalog through verbatim"
    );
    assert_eq!(up2.call_count().await, 0);
}

#[tokio::test]
async fn models_merge_on_aggregates_all_route_catalogs() {
    let dir = tempfile::tempdir().unwrap();
    let (up, up2, _db, url) = two_route_service(&dir, true).await;
    up.respond_with(200, &models_catalog(&["m-a", "m-c"]));
    up2.respond_with(200, &models_catalog(&["m-b"]));

    let (status, headers, body) = http_get_with_headers(&url, "/v1/models", "Bearer x").await;
    assert_eq!(status, 200);
    assert!(headers
        .iter()
        .any(|(k, v)| k == "content-type" && v.contains("application/json")));
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["object"], "list");
    let ids = catalog_ids(&v);
    assert_eq!(ids.len(), 3);
    for expected in ["m-a", "m-c", "m-b"] {
        assert!(ids.contains(&expected), "missing {expected} in {ids:?}");
    }
    assert_eq!(up.call_count().await, 1);
    assert_eq!(up2.call_count().await, 1);
}

#[tokio::test]
async fn models_merge_on_namespaces_colliding_ids() {
    let dir = tempfile::tempdir().unwrap();
    let (up, up2, _db, url) = two_route_service(&dir, true).await;
    up.respond_with(200, &models_catalog(&["gpt-x", "only-a"]));
    up2.respond_with(200, &models_catalog(&["gpt-x", "only-b"]));

    let (status, body) = http_get(&url, "/v1/models", "Bearer x").await;
    assert_eq!(status, 200);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    let ids = catalog_ids(&v);
    assert!(
        !ids.contains(&"gpt-x"),
        "ambiguous raw id must not be exposed"
    );
    for expected in ["freebuff/gpt-x", "omni/gpt-x", "only-a", "only-b"] {
        assert!(ids.contains(&expected), "missing {expected} in {ids:?}");
    }
}

#[tokio::test]
async fn models_merge_on_persists_model_to_route_map() {
    let dir = tempfile::tempdir().unwrap();
    let (up, up2, db, url) = two_route_service(&dir, true).await;
    up.respond_with(200, &models_catalog(&["only-a", "shared"]));
    up2.respond_with(200, &models_catalog(&["only-b", "shared"]));

    let (status, _) = http_get(&url, "/v1/models", "Bearer x").await;
    assert_eq!(status, 200);
    let map = db.get_model_routes().unwrap();
    assert_eq!(map["only-a"].route_id, "freebuff");
    assert_eq!(map["only-a"].upstream_model, "only-a");
    assert_eq!(map["only-b"].route_id, "omni");
    assert_eq!(map["freebuff/shared"].route_id, "freebuff");
    assert_eq!(map["freebuff/shared"].upstream_model, "shared");
    assert_eq!(map["omni/shared"].route_id, "omni");
    assert_eq!(map["omni/shared"].upstream_model, "shared");
    assert!(
        !map.contains_key("shared"),
        "ambiguous raw id is not mapped"
    );
}

#[tokio::test]
async fn post_pinned_model_routes_to_owner_with_real_id() {
    let dir = tempfile::tempdir().unwrap();
    let (up, up2, _db, url) = two_route_service(&dir, true).await;
    up.respond_with(200, &models_catalog(&["a-model"]));
    up2.respond_with(200, &models_catalog(&["auto/best-fast"]));

    let (status, _) = http_get(&url, "/v1/models", "Bearer x").await;
    assert_eq!(status, 200);
    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"auto/best-fast","messages":[]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    // The model is owned by the *second* route, so it must be pinned first.
    assert_eq!(up2.call_count().await, 2, "omni should see GET + POST");
    assert_eq!(up.call_count().await, 1, "freebuff should only see the GET");
    assert!(up2
        .last_request()
        .await
        .body
        .contains(r#""model":"auto/best-fast""#));
}

#[tokio::test]
async fn post_namespaced_model_forwards_real_upstream_id() {
    let dir = tempfile::tempdir().unwrap();
    let (up, up2, _db, url) = two_route_service(&dir, true).await;
    up.respond_with(200, &models_catalog(&["gpt-x"]));
    up2.respond_with(200, &models_catalog(&["gpt-x"]));

    let (status, _) = http_get(&url, "/v1/models", "Bearer x").await;
    assert_eq!(status, 200);
    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"omni/gpt-x","messages":[]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(up2.call_count().await, 2);
    assert_eq!(up.call_count().await, 1);
    let seen = up2.last_request().await;
    assert!(
        seen.body.contains(r#""model":"gpt-x""#),
        "namespaced id must be stripped to the real upstream id: {}",
        seen.body
    );
}

#[tokio::test]
async fn post_unknown_model_keeps_existing_override_behavior() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = two_upstreams(&dir, &up, &up2);
    let mut models = std::collections::BTreeMap::new();
    models.insert("freebuff".to_string(), "z-ai/glm-5.3-flash".to_string());
    models.insert("omni".to_string(), "auto/best-fast".to_string());
    core.db()
        .set_routes_with_models(&two_routes(), None, "chat", &models)
        .unwrap();
    core.db().set_models_merge_enabled(true).unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(200, &models_catalog(&["a-model"]));
    up2.respond_with(200, &models_catalog(&["b-model"]));

    let (status, _) = http_get(&url, "/v1/models", "Bearer x").await;
    assert_eq!(status, 200);
    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"legacy-unknown","messages":[]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    // No pin: the primary keeps its --route-model override.
    assert!(up
        .last_request()
        .await
        .body
        .contains(r#""model":"z-ai/glm-5.3-flash""#));
    assert_eq!(
        up2.call_count().await,
        1,
        "only the catalog GET reached omni"
    );
}

#[tokio::test]
async fn models_merge_off_post_ignores_map() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = two_upstreams(&dir, &up, &up2);
    core.db().set_routes(&two_routes(), None, "chat").unwrap();
    // Manually populate a map while the toggle stays off.
    let mut map = crate::store::db::ModelRoutes::new();
    map.insert(
        "auto/best-fast".to_string(),
        crate::store::db::ModelRoute {
            route_id: "omni".to_string(),
            upstream_model: "auto/best-fast".to_string(),
        },
    );
    core.db().set_model_routes(&map).unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(200, "{}");
    up2.respond_with(200, "{}");

    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"auto/best-fast","messages":[]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(up.call_count().await, 1, "primary should receive the POST");
    assert_eq!(up2.call_count().await, 0, "no pin when the toggle is off");
    assert!(up
        .last_request()
        .await
        .body
        .contains(r#""model":"auto/best-fast""#));
}

#[tokio::test]
async fn models_merge_on_skips_circuit_open_upstream() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = two_upstreams(&dir, &up, &up2);
    core.db()
        .set_routes_with_models(&two_routes(), None, "chat", &Default::default())
        .unwrap();
    core.db().set_models_merge_enabled(true).unwrap();
    let svc = ProxyService::new(core);
    let freebuff_key = super::circuit_key(crate::models::ToolKind::Codex, "freebuff");
    for _ in 0..super::FAIL_THRESHOLD {
        svc.record_failure(&freebuff_key);
    }
    let url = spawn_service(svc).await;
    up.respond_with(200, &models_catalog(&["a-model"]));
    up2.respond_with(200, &models_catalog(&["b-model"]));

    let (status, body) = http_get(&url, "/v1/models", "Bearer x").await;
    assert_eq!(status, 200);
    assert!(body.contains("b-model"));
    assert!(!body.contains("a-model"));
    assert_eq!(up.call_count().await, 0);
}

#[tokio::test]
async fn models_merge_on_one_upstream_down_degrades() {
    let dir = tempfile::tempdir().unwrap();
    let (up, up2, _db, url) = two_route_service(&dir, true).await;
    up.respond_with(500, "boom");
    up2.respond_with(200, &models_catalog(&["b-model"]));

    let (status, body) = http_get(&url, "/v1/models", "Bearer x").await;
    assert_eq!(status, 200);
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(catalog_ids(&v), vec!["b-model"]);
}

#[tokio::test]
async fn models_merge_on_zero_success_degrades_to_first_success() {
    let dir = tempfile::tempdir().unwrap();
    let (up, up2, db, url) = two_route_service(&dir, true).await;
    // Seed a last-known map; a zero-success probe must NOT clear it.
    let mut seed = crate::store::db::ModelRoutes::new();
    seed.insert(
        "m-old".to_string(),
        crate::store::db::ModelRoute {
            route_id: "freebuff".to_string(),
            upstream_model: "m-old".to_string(),
        },
    );
    db.set_model_routes(&seed).unwrap();
    up.respond_with(500, "boom");
    up2.respond_with(500, "boom");

    let (status, _) = http_get(&url, "/v1/models", "Bearer x").await;
    assert_ne!(
        status, 200,
        "zero-success must not return an empty 200 catalog"
    );
    assert_eq!(
        db.get_model_routes().unwrap(),
        seed,
        "last-known map must survive the zero-success degrade"
    );
}

#[tokio::test]
async fn models_probe_does_not_mutate_circuit_state() {
    let dir = tempfile::tempdir().unwrap();
    let (up, up2, _db, url) = two_route_service(&dir, true).await;
    up.respond_with(500, "boom");
    up2.respond_with(200, &models_catalog(&["b-model"]));

    let (status, _) = http_get(&url, "/v1/models", "Bearer x").await;
    assert_eq!(status, 200);

    // A failed discovery probe must not feed the chat circuit breaker.
    let v: serde_json::Value = reqwest::get(format!("{url}/__xfade/status"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let freebuff = v["circuits"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["provider_id"] == "freebuff");
    assert!(
        freebuff.is_none() || freebuff.unwrap()["fails"] == 0,
        "failed models probe must not record a circuit failure: {v}"
    );
}

#[tokio::test]
async fn status_endpoint_surfaces_models_merge_toggle() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("yy", &up.url(), "k1")]);
    core.db().set_routes(&["yy".into()], None, "chat").unwrap();
    core.db().set_models_merge_enabled(true).unwrap();
    let url = spawn_service(ProxyService::new(core)).await;
    let v: serde_json::Value = reqwest::get(format!("{url}/__xfade/status"))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(v["models_merge"], true);
}

#[tokio::test]
async fn test_proxy_auto_injects_cache_control_and_survives_circuit_trip() {
    let dir = tempfile::tempdir().unwrap();
    let up_failing = MockUpstream::spawn().await;
    let up_backup = MockUpstream::spawn().await;

    let core = test_core(
        &dir,
        &[
            ("failing", &up_failing.url(), "k1"),
            ("backup", &up_backup.url(), "k2"),
        ],
    );
    core.db()
        .set_routes(&["failing".into(), "backup".into()], None, "messages")
        .unwrap();

    let svc = ProxyService::new(core);
    let url = spawn_service(svc).await;

    // up_failing returns 500s to trip circuit breaker
    up_failing.respond_with(500, r#"{"error":"overloaded"}"#);
    up_backup.respond_with(
            200,
            r#"{"id":"resp-1","type":"message","role":"assistant","content":[{"type":"text","text":"ok"}]}"#,
        );

    // Send request through xfade proxy to Anthropic endpoint (/v1/messages)
    let body = r#"{"model":"claude-3-7-sonnet","messages":[{"role":"user","content":"hello"}]}"#;
    let (status, text) = http_post_json(&url, "/v1/messages", body, "Bearer test").await;

    assert_eq!(
        status, 200,
        "proxy must seamlessly fail over without client 500: {text}"
    );
    assert!(text.contains("resp-1"));

    // Verify auto-injected cache_control was received by the backup provider
    let backup_req = up_backup.last_request().await;
    assert!(
        backup_req.body.contains("cache_control"),
        "target Anthropic messages request must have auto-injected cache_control, but got: {}",
        backup_req.body
    );

    // Verify failing provider was called and circuit breaker tracked failure
    assert_eq!(up_failing.call_count().await, 1);
    assert_eq!(up_backup.call_count().await, 1);

    // Send remaining requests so failing provider reaches FAIL_THRESHOLD (5)
    for _ in 1..super::FAIL_THRESHOLD {
        let (s, _) = http_post_json(&url, "/v1/messages", body, "Bearer test").await;
        assert_eq!(s, 200);
    }
    assert_eq!(
        up_failing.call_count().await,
        super::FAIL_THRESHOLD as usize
    );
    assert_eq!(up_backup.call_count().await, super::FAIL_THRESHOLD as usize);

    // Next request: circuit is OPEN on failing provider, so it must be skipped without an HTTP call!
    let (s4, t4) = http_post_json(&url, "/v1/messages", body, "Bearer test").await;
    assert_eq!(s4, 200);
    assert!(t4.contains("resp-1"));
    assert_eq!(
        up_failing.call_count().await,
        super::FAIL_THRESHOLD as usize,
        "circuit-open provider must be skipped without network call"
    );
    assert_eq!(
        up_backup.call_count().await,
        super::FAIL_THRESHOLD as usize + 1
    );
}

#[tokio::test]
async fn test_proxy_rectifies_thinking_error_and_retries() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;

    let core = test_core(&dir, &[("primary", &up.url(), "k1")]);
    core.db()
        .set_routes(&["primary".into()], None, "messages")
        .unwrap();

    let svc = ProxyService::new(core);
    let url = spawn_service(svc).await;

    // First attempt returns 400 with max_tokens budget error
    up.respond_with(
            400,
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"max_tokens: 100 must be greater than budget_tokens: 1024"}}"#,
        );
    // Retry attempt on the same upstream succeeds
    up.respond_with(
            200,
            r#"{"id":"resp-rectified","type":"message","role":"assistant","content":[{"type":"text","text":"healed"}]}"#,
        );

    let body = r#"{"model":"claude-3-7-sonnet","max_tokens":100,"thinking":{"type":"enabled","budget_tokens":1024},"messages":[{"role":"user","content":"test"}]}"#;
    let (status, text) = http_post_json(&url, "/v1/messages", body, "Bearer test").await;

    assert_eq!(
        status, 200,
        "thinking error should be rectified and succeed: {text}"
    );
    assert!(text.contains("resp-rectified"));

    // Verify upstream received 2 requests and the second request had rectified max_tokens
    assert_eq!(up.call_count().await, 2);
    let last_req = up.last_request().await;
    assert!(
        last_req.body.contains("\"max_tokens\":2048"),
        "rectified request should have bumped max_tokens above budget, got: {}",
        last_req.body
    );
}

#[tokio::test]
async fn test_probe_non_qualifying_4xx_releases_reservation_and_does_not_hang_half_open() {
    let dir = tempfile::tempdir().unwrap();
    let up_primary = MockUpstream::spawn().await;
    let up_backup = MockUpstream::spawn().await;

    let core = test_core(
        &dir,
        &[
            ("pri", &up_primary.url(), "k1"),
            ("bak", &up_backup.url(), "k2"),
        ],
    );
    core.db()
        .set_routes(&["pri".into(), "bak".into()], None, "chat")
        .unwrap();

    let cb = Arc::new(CircuitBreaker::new(CircuitBreakerConfig {
        failure_threshold: 1,
        success_threshold: 1,
        timeout_seconds: 0, // Instant cooldown for probe testing
        error_rate_threshold: 0.5,
        min_requests: 1,
    }));

    let svc = ProxyService::new(core).with_circuit_breaker(cb.clone());
    let url = spawn_service(svc).await;

    // 1. Primary returns 500 -> trips to Open
    up_primary.respond_sequence(vec![
        (500, "overloaded"),
        (400, r#"{"error":"invalid syntax"}"#),
        (404, "not found"),
    ]);
    up_backup.respond_with(200, r#"{"choices":[]}"#);

    let pri_key = super::circuit_key(crate::models::ToolKind::Codex, "pri");
    let (s1, _) = http_post_json(&url, "/v1/chat/completions", "{}", "Bearer x").await;
    assert_eq!(s1, 200);
    assert_eq!(cb.state(&pri_key), CircuitState::Open);

    // 2. Next request probes in HalfOpen: primary returns unrectified 400
    let (s2, _) = http_post_json(&url, "/v1/chat/completions", "{}", "Bearer x").await;
    assert_eq!(s2, 400);

    // Verify probe slot was released and did not hang HalfOpen:
    assert_eq!(cb.state(&pri_key), CircuitState::HalfOpen);
    assert!(
        cb.allow_request(&pri_key),
        "probe in flight must be released on unrectified 400"
    );
    cb.release_probe(&pri_key); // release probe slot claimed in assertion

    // 3. Next probe returns 404:
    let (s3, _) = http_post_json(&url, "/v1/chat/completions", "{}", "Bearer x").await;
    assert_eq!(s3, 404);
    assert!(
        cb.allow_request("pri"),
        "probe in flight must be released on 404"
    );
}

#[tokio::test]
async fn test_half_open_probe_slot_released_on_missing_base_url() {
    use crate::models::{Provider, ToolKind};

    let dir = tempfile::tempdir().unwrap();

    // A single route entry whose provider has no base_url (official): the
    // failover loop skips it immediately after admitting the probe, which
    // used to leak the HalfOpen probe slot and permanently reject the route
    // with `503 no usable provider`.
    let core = test_core(&dir, &[]);
    core.add_provider(Provider::new("p", ToolKind::Pi, None), None)
        .unwrap();
    core.db()
        .set_tool_routes("pi", &["p".into()], None, "chat")
        .unwrap();

    let cb = Arc::new(CircuitBreaker::new(CircuitBreakerConfig {
        failure_threshold: 3,
        success_threshold: 2,
        timeout_seconds: 0, // instant cooldown for probe testing
        error_rate_threshold: 0.5,
        min_requests: 1,
    }));
    let p_key = super::circuit_key(ToolKind::Pi, "p");
    cb.record_failure(&p_key);
    cb.record_failure(&p_key);
    cb.record_failure(&p_key);
    assert_eq!(cb.state(&p_key), CircuitState::Open);

    let svc = ProxyService::new(core).with_circuit_breaker(cb.clone());
    let token_pi = svc.token_manager.get_or_create(ToolKind::Pi).unwrap();
    let url = spawn_service(svc).await;

    let (status, body) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"messages":[{"role":"user","content":"hi"}]}"#,
        &format!("Bearer {token_pi}"),
    )
    .await;
    assert_eq!(status, 503);
    let err_json: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(err_json["error"]["code"], "no_usable_provider");
    assert_eq!(err_json["error"]["message"], "no usable provider");

    // The probe slot must have been released (not leaked): a subsequent
    // request can admit a probe instead of being rejected forever.
    assert!(
        cb.allow_request(&p_key),
        "HalfOpen probe slot must be released after a missing-base-url skip"
    );
}

#[tokio::test]
async fn test_restoring_expired_cooldown_circuit_starts_in_closed_state() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir, &[("expired_provider", "http://127.0.0.1:9999", "k1")]);
    let expired_key = super::circuit_key(crate::models::ToolKind::Codex, "expired_provider");

    // Save a circuit whose cooldown expired 100 seconds ago
    let past = now_secs() - 100;
    let circuit = Circuit {
        fails: 3,
        cooldown_until_secs: past,
    };
    core.db().save_circuit(&expired_key, &circuit).unwrap();

    // Start ProxyService with this core DB
    let svc = ProxyService::new(core.clone());

    // Verify provider is in Closed state, not Open!
    assert_eq!(
        svc.circuit_breaker.state(&expired_key),
        CircuitState::Closed
    );
    assert!(svc.circuit_breaker.allow_request(&expired_key));
    assert!(!svc.circuit_open(&expired_key));

    // Verify the expired circuit was cleaned from the database
    let loaded = core.db().load_circuits().unwrap();
    assert!(!loaded.contains_key(&expired_key));
}

#[tokio::test]
async fn test_multi_tool_route_isolation_via_client_tokens() {
    use crate::models::ToolKind;

    let dir = tempfile::tempdir().unwrap();
    let up_claude = MockUpstream::spawn().await;
    let up_codex = MockUpstream::spawn().await;

    let core = test_core(
        &dir,
        &[
            ("prov-claude", &up_claude.url(), "key-claude"),
            ("prov-codex", &up_codex.url(), "key-codex"),
        ],
    );

    // Set tool routes: Claude Code -> prov-claude, Codex -> prov-codex
    core.db()
        .set_tool_routes("claude", &["prov-claude".into()], None, "chat")
        .unwrap();
    core.db()
        .set_tool_routes("codex", &["prov-codex".into()], None, "chat")
        .unwrap();

    let svc = ProxyService::new(core);
    let token_claude = svc
        .token_manager
        .get_or_create(ToolKind::ClaudeCode)
        .unwrap();
    let token_codex = svc.token_manager.get_or_create(ToolKind::Codex).unwrap();

    let url = spawn_service(svc).await;

    up_claude.respond_with(200, r#"{"from":"claude"}"#);
    up_codex.respond_with(200, r#"{"from":"codex"}"#);

    // Request with Claude's token goes to up_claude
    let (s1, b1) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"messages":[{"role":"user","content":"hi"}]}"#,
        &format!("Bearer {token_claude}"),
    )
    .await;
    assert_eq!(s1, 200);
    assert!(
        b1.contains("claude"),
        "expected response from claude, got {b1}"
    );

    // Request with Codex's token goes to up_codex
    let (s2, b2) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"messages":[{"role":"user","content":"hi"}]}"#,
        &format!("Bearer {token_codex}"),
    )
    .await;
    assert_eq!(s2, 200);
    assert!(
        b2.contains("codex"),
        "expected response from codex, got {b2}"
    );
}

#[tokio::test]
async fn test_same_provider_id_across_tools_uses_isolated_keys_and_circuits() {
    use crate::models::{Provider, ToolKind};

    let dir = tempfile::tempdir().unwrap();
    let up_claude = MockUpstream::spawn().await;
    let up_pi = MockUpstream::spawn().await;
    let core = test_core(&dir, &[]);

    core.add_provider(
        Provider::new("devops", ToolKind::ClaudeCode, Some(up_claude.url())),
        Some("sk-claude-devops"),
    )
    .unwrap();
    core.add_provider(
        Provider::new("devops", ToolKind::Pi, Some(up_pi.url())),
        Some("sk-pi-devops"),
    )
    .unwrap();
    core.db()
        .set_tool_routes("claude", &["devops".into()], None, "chat")
        .unwrap();
    core.db()
        .set_tool_routes("pi", &["devops".into()], None, "chat")
        .unwrap();

    let svc = ProxyService::new(core);
    // Trip circuit for pi/devops only; claude/devops must remain usable.
    let pi_key = super::circuit_key(ToolKind::Pi, "devops");
    for _ in 0..super::FAIL_THRESHOLD {
        svc.record_failure(&pi_key);
    }
    assert!(svc.circuit_open(&pi_key));
    assert!(!svc.circuit_open(&super::circuit_key(ToolKind::ClaudeCode, "devops")));

    let token_claude = svc
        .token_manager
        .get_or_create(ToolKind::ClaudeCode)
        .unwrap();
    let url = spawn_service(svc).await;
    up_claude.respond_with(200, r#"{"ok":"claude"}"#);

    let (status, body) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"messages":[{"role":"user","content":"hi"}]}"#,
        &format!("Bearer {token_claude}"),
    )
    .await;
    assert_eq!(status, 200);
    assert!(body.contains("claude"));
    assert_eq!(
        up_claude.last_request().await.authorization,
        "Bearer sk-claude-devops"
    );
}

#[tokio::test]
async fn test_proxy_explicit_model_mapping_cascades_across_routes() {
    let dir = tempfile::tempdir().unwrap();
    let up1 = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("p1", &up1.url(), "k1"), ("p2", &up2.url(), "k2")]);
    core.db()
        .set_routes(&["p1".into(), "p2".into()], None, "chat")
        .unwrap();
    core.db()
        .set_model_mapping("sonnet", "p1", "claude-3-7-sonnet")
        .unwrap();
    core.db()
        .set_model_mapping("sonnet", "p2", "deepseek-chat")
        .unwrap();

    let url = spawn_service(ProxyService::new(core)).await;
    up1.respond_with(500, "boom");
    up2.respond_with(
        200,
        r#"{"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );

    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"sonnet","messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;

    assert_eq!(status, 200);
    assert!(
        up1.last_request()
            .await
            .body
            .contains(r#""model":"claude-3-7-sonnet""#),
        "primary p1 did not receive its mapped model"
    );
    assert!(
        up2.last_request()
            .await
            .body
            .contains(r#""model":"deepseek-chat""#),
        "fallback p2 did not receive its mapped model"
    );
}

#[tokio::test]
async fn test_proxy_explicit_model_mapping_bypasses_stage_2c_pinning() {
    let dir = tempfile::tempdir().unwrap();
    let up1 = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("p1", &up1.url(), "k1"), ("p2", &up2.url(), "k2")]);
    core.db()
        .set_routes(&["p1".into(), "p2".into()], None, "chat")
        .unwrap();
    core.db().set_models_merge_enabled(true).unwrap();

    // Seed model_routes to simulate "sonnet" was pinned to p2
    let mut seed = crate::store::db::ModelRoutes::new();
    seed.insert(
        "sonnet".to_string(),
        crate::store::db::ModelRoute {
            route_id: "p2".to_string(),
            upstream_model: "pinned-p2-model".to_string(),
        },
    );
    core.db().set_model_routes(&seed).unwrap();

    // Configure explicit model mapping for sonnet
    core.db()
        .set_model_mapping("sonnet", "p1", "claude-3-7-sonnet")
        .unwrap();
    core.db()
        .set_model_mapping("sonnet", "p2", "deepseek-chat")
        .unwrap();

    let url = spawn_service(ProxyService::new(core)).await;
    up1.respond_with(
        200,
        r#"{"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );

    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"sonnet","messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;

    assert_eq!(status, 200);
    // p1 must be called (NOT pinned to p2!)
    assert_eq!(
        up1.call_count().await,
        1,
        "p1 should have been called first"
    );
    assert_eq!(up2.call_count().await, 0, "p2 should not have been called");
    assert!(
        up1.last_request()
            .await
            .body
            .contains(r#""model":"claude-3-7-sonnet""#),
        "p1 should have received its mapped model"
    );
}

#[tokio::test]
async fn test_aggregate_models_includes_aliases_without_polluting_model_routes() {
    let dir = tempfile::tempdir().unwrap();
    let up1 = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("p1", &up1.url(), "k1")]);
    core.db().set_routes(&["p1".into()], None, "chat").unwrap();
    core.db().set_models_merge_enabled(true).unwrap();
    core.db()
        .set_model_mapping("sonnet", "p1", "claude-3-7-sonnet")
        .unwrap();

    up1.respond_with(200, &models_catalog(&["model-from-up1", "sonnet"]));

    let url = spawn_service(ProxyService::new(core.clone())).await;
    let (status, body) = http_get(&url, "/v1/models", "Bearer x").await;
    assert_eq!(status, 200);

    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    let data = v["data"].as_array().expect("data array");

    // Verify sonnet alias is present, exactly once, and owned_by xfade
    let sonnet_matches: Vec<_> = data.iter().filter(|m| m["id"] == "sonnet").collect();
    assert_eq!(
        sonnet_matches.len(),
        1,
        "sonnet should be deduplicated in /v1/models: {v}"
    );
    assert_eq!(sonnet_matches[0]["owned_by"], "xfade");

    // Verify alias is NOT cached in model_routes
    let cached = core.db().model_route_for("sonnet").unwrap();
    assert!(
        cached.is_none(),
        "aliases must not be saved to model_routes cache"
    );
}

#[tokio::test]
async fn test_proxy_pre_commit_200_error_body_fails_over() {
    let dir = tempfile::tempdir().unwrap();
    let up1 = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("p1", &up1.url(), "k1"), ("p2", &up2.url(), "k2")]);
    core.db()
        .set_routes(&["p1".into(), "p2".into()], None, "chat")
        .unwrap();

    let url = spawn_service(ProxyService::new(core)).await;
    // p1 returns 200 OK with error body
    up1.respond_with(
        200,
        r#"{"error":{"message":"upstream overloaded","type":"server_error"}}"#,
    );
    // p2 returns 200 OK with valid response
    up2.respond_with(
        200,
        r#"{"choices":[{"message":{"content":"healthy from p2"}}]}"#,
    );

    let (status, body) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;

    assert_eq!(status, 200);
    assert!(
        body.contains("healthy from p2"),
        "expected failover to p2, got: {body}"
    );
}

#[tokio::test]
async fn test_proxy_retry_after_under_2s_retries_same_route() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("p1", &up.url(), "k1")]);
    core.db().set_routes(&["p1".into()], None, "chat").unwrap();

    let url = spawn_service(ProxyService::new(core)).await;
    // First attempt returns 429 with Retry-After: 0
    up.respond_with_headers(429, &[("retry-after", "0")], r#"{"error":"rate_limited"}"#);
    // Second attempt on the same provider returns 200 OK
    up.respond_with(
        200,
        r#"{"choices":[{"message":{"content":"success after retry"}}]}"#,
    );

    let (status, body) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;

    assert_eq!(status, 200);
    assert!(
        body.contains("success after retry"),
        "expected retry on same route to succeed, got: {body}"
    );
}

#[tokio::test]
async fn test_proxy_streaming_post_commit_interruption_synthesizes_error() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("p1", &up.url(), "k1")]);
    core.db().set_routes(&["p1".into()], None, "chat").unwrap();

    let svc = ProxyService::new(core);
    let cb = svc.circuit_breaker.clone();
    let url = spawn_service(svc).await;

    up.respond_sse_error(vec![r#"data: {"choices":[{"delta":{"content":"Hello"}}]}"#]);

    let (status, body) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;

    assert_eq!(status, 200);
    assert!(
        body.contains("Hello"),
        "client must receive committed tokens"
    );
    assert!(
        body.contains("xfade_stream_interrupted"),
        "expected synthesized xfade_stream_interrupted frame, got: {body}"
    );
    assert_eq!(
        cb.failure_count(&super::circuit_key(crate::models::ToolKind::Codex, "p1")),
        1,
        "failure must be recorded on circuit breaker"
    );
}

#[tokio::test]
async fn test_proxy_streaming_pre_commit_error_frame_fails_over() {
    let dir = tempfile::tempdir().unwrap();
    let up1 = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("p1", &up1.url(), "k1"), ("p2", &up2.url(), "k2")]);
    core.db()
        .set_routes(&["p1".into(), "p2".into()], None, "chat")
        .unwrap();

    let svc = ProxyService::new(core);
    let cb = svc.circuit_breaker.clone();
    let url = spawn_service(svc).await;

    // p1 returns 200 OK SSE, but first line is an error payload
    up1.respond_sse(vec![
        r#"data: {"error":{"message":"overloaded","type":"server_error"}}"#,
    ]);
    // p2 returns 200 OK SSE with valid text
    up2.respond_sse(vec![
        r#"data: {"choices":[{"delta":{"content":"hello from p2"}}]}"#,
        r#"data: [DONE]"#,
    ]);

    let (status, body) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;

    assert_eq!(status, 200);
    assert!(
        body.contains("hello from p2"),
        "expected failover to p2, got: {body}"
    );
    assert_eq!(
        cb.failure_count(&super::circuit_key(crate::models::ToolKind::Codex, "p1")),
        1,
        "pre-commit failure must trip circuit on p1"
    );
}

#[tokio::test]
async fn test_circuit_open_503_returns_json_retry_after_and_logs() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("p1", &up.url(), "k1")]);
    core.db().set_routes(&["p1".into()], None, "chat").unwrap();

    let cb = Arc::new(CircuitBreaker::new(CircuitBreakerConfig {
        failure_threshold: 1,
        success_threshold: 1,
        timeout_seconds: 15,
        error_rate_threshold: 0.9,
        min_requests: 20,
    }));
    let p_key = super::circuit_key(crate::models::ToolKind::Codex, "p1");
    cb.record_failure(&p_key);
    assert_eq!(cb.state(&p_key), CircuitState::Open);

    let svc = ProxyService::new(core.clone()).with_circuit_breaker(cb);
    let url = spawn_service(svc).await;

    let resp = reqwest::Client::new()
        .post(format!("{url}/v1/chat/completions"))
        .header("content-type", "application/json")
        .body(r#"{"messages":[{"role":"user","content":"hi"}]}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 503);
    let retry_after = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());
    assert!(retry_after.is_some(), "expected Retry-After header");
    assert!(retry_after.unwrap() <= 15);

    let body_json: serde_json::Value = resp.json().await.unwrap();
    assert_eq!(body_json["error"]["code"], "circuit_open");

    let logs = core.db().recent_request_logs(10).unwrap();
    assert!(
        logs.iter()
            .any(|l| l.status == 503 && l.error.as_deref() == Some("circuit_open")),
        "expected circuit_open 503 entry in request_logs, got: {logs:?}"
    );
}

#[tokio::test]
async fn test_stream_ended_before_commit_retries_once_and_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("p1", &up.url(), "k1")]);
    core.db().set_routes(&["p1".into()], None, "chat").unwrap();

    let svc = ProxyService::new(core);
    let cb = svc.circuit_breaker.clone();
    let url = spawn_service(svc).await;

    // First response: 200 SSE that ends immediately before commit
    up.respond_sse(vec![]);
    // Second response (same-route retry): valid SSE
    up.respond_sse(vec![
        r#"data: {"choices":[{"delta":{"content":"recovered"}}]}"#,
        r#"data: [DONE]"#,
    ]);

    let (status, body) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;

    assert_eq!(status, 200);
    assert!(
        body.contains("recovered"),
        "expected retry to succeed, got: {body}"
    );
    assert_eq!(
        cb.failure_count(&super::circuit_key(crate::models::ToolKind::Codex, "p1")),
        0,
        "successful same-route retry must not record failure"
    );
}

#[tokio::test]
async fn test_upstream_read_error_before_commit_retries_once_and_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("p1", &up.url(), "k1")]);
    core.db().set_routes(&["p1".into()], None, "chat").unwrap();

    let svc = ProxyService::new(core);
    let cb = svc.circuit_breaker.clone();
    let url = spawn_service(svc).await;

    // First response: 200 SSE that errors mid-stream before commit
    up.respond_sse_error(vec![]);
    // Second response (same-route retry): valid SSE
    up.respond_sse(vec![
        r#"data: {"choices":[{"delta":{"content":"recovered-read-err"}}]}"#,
        r#"data: [DONE]"#,
    ]);

    let (status, body) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"stream":true,"messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;

    assert_eq!(status, 200);
    assert!(
        body.contains("recovered-read-err"),
        "expected retry to succeed, got: {body}"
    );
    assert_eq!(
        cb.failure_count(&super::circuit_key(crate::models::ToolKind::Codex, "p1")),
        0,
        "successful same-route retry must not record failure"
    );
}

#[tokio::test]
async fn test_403_passthrough_does_not_count_against_circuit_breaker() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("p1", &up.url(), "k1")]);
    core.db().set_routes(&["p1".into()], None, "chat").unwrap();

    let svc = ProxyService::new(core);
    let cb = svc.circuit_breaker.clone();
    let url = spawn_service(svc).await;

    up.respond_with(403, r#"{"error":{"message":"invalid model"}}"#);

    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;

    assert_eq!(status, 403);
    assert_eq!(
        cb.failure_count(&super::circuit_key(crate::models::ToolKind::Codex, "p1")),
        0,
        "403 must passthrough without counting as a circuit failure"
    );
}

#[tokio::test]
async fn test_client_accept_encoding_not_forwarded_upstream() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("p1", &up.url(), "k1")]);
    core.db().set_routes(&["p1".into()], None, "chat").unwrap();

    let svc = ProxyService::new(core);
    let url = spawn_service(svc).await;

    up.respond_sse(vec![
        r#"data: {"choices":[{"delta":{"content":"ok"}}]}"#,
        r#"data: [DONE]"#,
    ]);

    let resp = reqwest::Client::new()
        .post(format!("{url}/v1/chat/completions"))
        .header("Authorization", "Bearer x")
        .header("Accept-Encoding", "gzip, deflate, br")
        .header("Content-Type", "application/json")
        .body(r#"{"stream":true,"messages":[{"role":"user","content":"hi"}]}"#)
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), 200);
    let _ = resp.text().await.unwrap();

    let recorded = up.last_request().await;
    assert_eq!(
        recorded.accept_encoding, None,
        "client Accept-Encoding must be stripped before forwarding upstream"
    );
}

#[test]
fn test_proxy_service_reads_ttft_timeout_from_config() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir, &[]);

    // Default is 90s when unset in config.json
    let svc_default = ProxyService::new(core.clone());
    assert_eq!(
        svc_default.timeouts.ttft_timeout,
        std::time::Duration::from_secs(90)
    );

    // Persisting ttft_timeout_secs updates newly created ProxyService instances
    core.set_ttft_timeout_secs(Some(180)).unwrap();
    let svc_custom = ProxyService::new(core.clone());
    assert_eq!(
        svc_custom.timeouts.ttft_timeout,
        std::time::Duration::from_secs(180)
    );

    // Zero is rejected
    assert!(core.set_ttft_timeout_secs(Some(0)).is_err());

    // Resetting to None restores default
    core.set_ttft_timeout_secs(None).unwrap();
    let svc_reset = ProxyService::new(core.clone());
    assert_eq!(
        svc_reset.timeouts.ttft_timeout,
        std::time::Duration::from_secs(90)
    );

    // Default idle_timeout is 60s when unset in config.json
    assert_eq!(
        svc_reset.timeouts.idle_timeout,
        std::time::Duration::from_secs(60)
    );

    // Persisting idle_timeout_secs updates newly created ProxyService instances
    core.set_idle_timeout_secs(Some(120)).unwrap();
    let svc_idle_custom = ProxyService::new(core.clone());
    assert_eq!(
        svc_idle_custom.timeouts.idle_timeout,
        std::time::Duration::from_secs(120)
    );

    // Zero is rejected
    assert!(core.set_idle_timeout_secs(Some(0)).is_err());

    // Resetting to None restores default
    core.set_idle_timeout_secs(None).unwrap();
    let svc_idle_reset = ProxyService::new(core);
    assert_eq!(
        svc_idle_reset.timeouts.idle_timeout,
        std::time::Duration::from_secs(60)
    );
}

#[tokio::test]
async fn test_anthropic_beta_forwarded_only_for_messages_target() {
    let dir = tempfile::tempdir().unwrap();
    let up_msg = MockUpstream::spawn().await;
    let up_chat = MockUpstream::spawn().await;

    let core = test_core(&dir, &[("p_chat", &up_chat.url(), "k1")]);
    let p_msg = crate::models::Provider::new(
        "p_msg",
        crate::models::ToolKind::ClaudeCode,
        Some(up_msg.url()),
    )
    .with_protocol(crate::models::ProviderProtocol::Messages);
    core.add_provider(p_msg, Some("k2")).unwrap();

    let url = spawn_service(ProxyService::new(core.clone())).await;

    // 1. Messages provider: anthropic-beta is forwarded and path is /v1/messages
    core.db()
        .set_routes(&["p_msg".into()], None, "chat")
        .unwrap();
    up_msg.respond_with(
            200,
            r#"{"id":"m1","type":"message","role":"assistant","content":[{"type":"text","text":"ok"}],"model":"claude-sonnet-5-5","stop_reason":"end_turn","usage":{"input_tokens":10,"output_tokens":2}}"#,
        );
    let resp = reqwest::Client::new()
            .post(format!("{url}/v1/messages"))
            .header("Authorization", "Bearer x")
            .header("anthropic-beta", "context-1m-2025-08-07")
            .header("Content-Type", "application/json")
            .body(r#"{"model":"claude-sonnet-5-5","max_tokens":8,"messages":[{"role":"user","content":"hi"}]}"#)
            .send()
            .await
            .unwrap();
    assert_eq!(resp.status(), 200);
    let rec_msg = up_msg.last_request().await;
    assert_eq!(rec_msg.path, "/v1/messages");
    assert_eq!(
        rec_msg.anthropic_beta.as_deref(),
        Some("context-1m-2025-08-07"),
        "anthropic-beta must be forwarded to Anthropic messages upstream"
    );

    // 2. Chat provider: anthropic-beta is stripped and path is /v1/chat/completions
    core.db()
        .set_routes(&["p_chat".into()], None, "chat")
        .unwrap();
    up_chat.respond_with(
            200,
            r#"{"id":"c1","choices":[{"message":{"role":"assistant","content":"ok"}}],"usage":{"prompt_tokens":10,"completion_tokens":2}}"#,
        );
    let resp2 = reqwest::Client::new()
            .post(format!("{url}/v1/messages"))
            .header("Authorization", "Bearer x")
            .header("anthropic-beta", "context-1m-2025-08-07")
            .header("Content-Type", "application/json")
            .body(r#"{"model":"claude-sonnet-5-5","max_tokens":8,"messages":[{"role":"user","content":"hi"}]}"#)
            .send()
            .await
            .unwrap();
    assert_eq!(resp2.status(), 200);
    let rec_chat = up_chat.last_request().await;
    assert_eq!(rec_chat.path, "/v1/chat/completions");
    assert_eq!(
        rec_chat.anthropic_beta, None,
        "anthropic-beta must be stripped for non-Anthropic upstreams"
    );
}

#[tokio::test]
async fn test_request_logs_record_route_match_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("p1", &up.url(), "k1")]);
    core.db().set_routes(&["p1".into()], None, "chat").unwrap();

    let svc = ProxyService::new(core.clone());
    let url = spawn_service(svc).await;

    // 1. Unmatched model -> recorded as "unmatched" and appears in recent_unmatched
    up.respond_with(
            200,
            r#"{"id":"c1","choices":[{"message":{"role":"assistant","content":"ok"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
        );
    let (st1, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"mystery-unconfigured-model","messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(st1, 200);
    let unmatched = core.db().list_recent_unmatched_models(7).unwrap();
    assert!(unmatched
        .iter()
        .any(|u| u.model == "mystery-unconfigured-model"));

    // 2. Legacy model_mappings hit -> recorded as "legacy"
    core.db()
        .set_model_mapping("legacy-alias", "p1", "upstream-legacy")
        .unwrap();
    up.respond_with(
            200,
            r#"{"id":"c2","choices":[{"message":{"role":"assistant","content":"ok"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
        );
    let (st2, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"legacy-alias","messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(st2, 200);
    let logs2 = core.db().recent_request_logs(1).unwrap();
    assert_eq!(logs2[0].route_match_status.as_deref(), Some("legacy"));

    // 3. v2 tier_routes hit -> recorded as "matched", matched_tier="balanced", match_layer="tier"
    core.db()
        .upsert_tier_route(
            "*",
            crate::model_alias::Tier::Balanced,
            "p1",
            "claude-sonnet-5-5",
            None,
            None,
            crate::model_alias::RouteSource::Manual,
        )
        .unwrap();
    up.respond_with(
            200,
            r#"{"id":"c3","choices":[{"message":{"role":"assistant","content":"ok"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
        );
    let (st3, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"claude-sonnet-5-5","messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(st3, 200);
    let logs3 = core.db().recent_request_logs(1).unwrap();
    assert_eq!(logs3[0].route_match_status.as_deref(), Some("matched"));
    assert_eq!(logs3[0].matched_tier.as_deref(), Some("balanced"));
    assert_eq!(logs3[0].match_layer.as_deref(), Some("tier"));
}

#[tokio::test]
async fn test_proxy_strips_cache_control_for_non_anthropic_model_on_messages_provider() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;

    let home = dir.path().join("home");
    let data = dir.path().join("data");
    let core = Core::with_paths(
        &home,
        &data,
        std::sync::Arc::new(crate::store::secrets::MockStore::default()),
    )
    .unwrap();

    let devops = crate::models::Provider::new(
        "devops",
        crate::models::ToolKind::ClaudeCode,
        Some(up.url()),
    )
    .with_protocol(crate::models::ProviderProtocol::Messages);
    core.add_provider(devops, Some("k1")).unwrap();
    core.db()
        .set_tool_routes("claude", &["devops".into()], None, "messages")
        .unwrap();
    core.db()
        .upsert_tier_route(
            "claude",
            crate::model_alias::Tier::Balanced,
            "devops",
            "gemini-4-hydrogen",
            None,
            None,
            crate::model_alias::RouteSource::Preset,
        )
        .unwrap();

    let svc = ProxyService::new(core);
    let claude_token = svc
        .token_manager
        .get_or_create(crate::models::ToolKind::ClaudeCode)
        .unwrap();
    let url = spawn_service(svc).await;

    up.respond_with(
        200,
        r#"{"id":"msg-1","type":"message","role":"assistant","content":[{"type":"text","text":"pong"}]}"#,
    );

    // Client sends /v1/messages with client-supplied cache_control breakpoints + null tool extras
    let req_body = serde_json::json!({
        "model": "claude-sonnet-4-6",
        "system": [
            {"type": "text", "text": "System instructions", "cache_control": {"type": "ephemeral"}}
        ],
        "tools": [
            {"name": "bash", "description": "run", "cache_control": {"type": "ephemeral"}}
        ],
        "messages": [
            {
                "role": "assistant",
                "cache_control": {"type": "ephemeral"},
                "content": [
                    {
                        "type": "tool_use",
                        "id": "toolu_1",
                        "name": "bash",
                        "input": {"cmd": "echo ok"},
                        "toolset_name": null,
                        "caller": null,
                        "cache_control": {"type": "ephemeral"}
                    }
                ]
            },
            {
                "role": "user",
                "content": [
                    {
                        "type": "tool_result",
                        "tool_use_id": "toolu_1",
                        "content": [
                            {"type": "text", "text": "ok", "cache_control": {"type": "ephemeral"}}
                        ],
                        "extra_null_flag": null
                    }
                ]
            }
        ]
    });

    let (status, text) = http_post_json(
        &url,
        "/v1/messages",
        &req_body.to_string(),
        &format!("Bearer {claude_token}"),
    )
    .await;

    assert_eq!(status, 200, "unexpected proxy error: {text}");
    assert!(text.contains("pong"));

    let upstream_req = up.last_request().await;
    assert!(
        !upstream_req.body.contains("cache_control"),
        "non-anthropic upstream model must have all cache_control stripped, got: {}",
        upstream_req.body
    );

    let forwarded: serde_json::Value = serde_json::from_str(&upstream_req.body).unwrap();
    assert_eq!(forwarded["model"], "gemini-4-hydrogen");
    // Null extra fields on tool_use / tool_result must still be stripped
    let tool_use = &forwarded["messages"][0]["content"][0];
    assert!(tool_use.get("toolset_name").is_none());
    assert!(tool_use.get("caller").is_none());
    assert_eq!(tool_use["name"], "bash");
    let tool_result = &forwarded["messages"][1]["content"][0];
    assert!(tool_result.get("extra_null_flag").is_none());
}

#[tokio::test]
async fn test_proxy_keeps_and_injects_cache_control_for_anthropic_models_incl_bedrock_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;

    let home = dir.path().join("home");
    let data = dir.path().join("data");
    let core = Core::with_paths(
        &home,
        &data,
        std::sync::Arc::new(crate::store::secrets::MockStore::default()),
    )
    .unwrap();

    let devops = crate::models::Provider::new(
        "devops",
        crate::models::ToolKind::ClaudeCode,
        Some(up.url()),
    )
    .with_protocol(crate::models::ProviderProtocol::Messages);
    core.add_provider(devops, Some("k1")).unwrap();
    core.db()
        .set_tool_routes("claude", &["devops".into()], None, "messages")
        .unwrap();
    core.db()
        .upsert_tier_route(
            "claude",
            crate::model_alias::Tier::Balanced,
            "devops",
            "us.anthropic.claude-sonnet-4-5-20250929-v1:0",
            None,
            None,
            crate::model_alias::RouteSource::Preset,
        )
        .unwrap();

    let svc = ProxyService::new(core);
    let claude_token = svc
        .token_manager
        .get_or_create(crate::models::ToolKind::ClaudeCode)
        .unwrap();
    let url = spawn_service(svc).await;

    up.respond_with(
        200,
        r#"{"id":"msg-2","type":"message","role":"assistant","content":[{"type":"text","text":"ok"}]}"#,
    );

    let req_body = serde_json::json!({
        "model": "claude-sonnet-4-6",
        "system": [
            {"type": "text", "text": "Existing cached system", "cache_control": {"type": "ephemeral"}}
        ],
        "tools": [
            {"name": "bash", "description": "run"}
        ],
        "messages": [
            {"role": "user", "content": "turn 1"},
            {"role": "assistant", "content": "ack"},
            {"role": "user", "content": "turn 2"}
        ]
    });

    let (status, _) = http_post_json(
        &url,
        "/v1/messages",
        &req_body.to_string(),
        &format!("Bearer {claude_token}"),
    )
    .await;
    assert_eq!(status, 200);

    let upstream_req = up.last_request().await;
    let forwarded: serde_json::Value = serde_json::from_str(&upstream_req.body).unwrap();
    assert_eq!(
        forwarded["model"],
        "us.anthropic.claude-sonnet-4-5-20250929-v1:0"
    );
    // Existing system breakpoint + injected tools + messages_latest + messages_penultimate = 4 total
    assert_eq!(forwarded["system"][0]["cache_control"]["type"], "ephemeral");
    assert_eq!(forwarded["tools"][0]["cache_control"]["type"], "ephemeral");
    assert_eq!(
        forwarded["messages"][0]["content"][0]["cache_control"]["type"],
        "ephemeral"
    );
    assert_eq!(
        forwarded["messages"][2]["content"][0]["cache_control"]["type"],
        "ephemeral"
    );
}

#[tokio::test]
async fn test_pi_glm_model_hits_matrix_authoritative_tier_route() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;

    let home = dir.path().join("home");
    let data = dir.path().join("data");
    let core = Core::with_paths(
        &home,
        &data,
        std::sync::Arc::new(crate::store::secrets::MockStore::default()),
    )
    .unwrap();

    let devops =
        crate::models::Provider::new("devops", crate::models::ToolKind::Pi, Some(up.url()));
    core.add_provider(devops, Some("k1")).unwrap();
    core.db()
        .set_tool_routes("pi", &["devops".into()], None, "chat")
        .unwrap();

    let plan = core
        .build_preset_plan("cost-saver", "pi", true, false, Some("devops"))
        .unwrap();
    core.commit_route_plan(
        &plan,
        &crate::router::plan::ApplyOptions {
            force_overwrite_manual: true,
            dry_run_days: 7,
        },
    )
    .unwrap();

    let explained = core.explain_route("pi", "glm-5.3", None).unwrap();
    assert_eq!(
        explained.mode,
        crate::router::execution::ExecMode::MatrixAuthoritative
    );
    let resolved = explained.resolved.as_ref().expect("resolved route");
    assert_eq!(
        resolved.normalized.inferred_tier,
        Some(crate::model_alias::Tier::Balanced)
    );
    assert_eq!(resolved.matched_layer.label(), "tier");
    let expected_upstream_model = explained
        .entries
        .first()
        .and_then(|e| e.model_override.clone())
        .expect("balanced upstream model from cost-saver template");

    let svc = ProxyService::new(core.clone());
    let pi_token = svc
        .token_manager
        .get_or_create(crate::models::ToolKind::Pi)
        .unwrap();
    let url = spawn_service(svc).await;

    up.respond_with(
        200,
        r#"{"id":"pi-1","choices":[{"message":{"role":"assistant","content":"ok"}}],"usage":{"prompt_tokens":10,"completion_tokens":5}}"#,
    );

    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"glm-5.3","messages":[{"role":"user","content":"hi"}]}"#,
        &format!("Bearer {pi_token}"),
    )
    .await;
    assert_eq!(status, 200);

    let upstream_req = up.last_request().await;
    let forwarded: serde_json::Value = serde_json::from_str(&upstream_req.body).unwrap();
    assert_eq!(forwarded["model"], expected_upstream_model);

    let logs = core.db().recent_request_logs(1).unwrap();
    assert_eq!(logs[0].route_match_status.as_deref(), Some("matched"));
    assert_eq!(logs[0].matched_tier.as_deref(), Some("balanced"));
    assert_eq!(logs[0].match_layer.as_deref(), Some("tier"));
}

#[tokio::test]
async fn instant_pin_routing_state_ignores_db_route_changes() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(
        &dir,
        &[
            ("pinned", "https://upstream.example/v1", "sk-pin"),
            ("other", "https://other.example/v1", "sk-other"),
        ],
    );
    // Shared DB routes point at a different provider — pin must ignore this.
    core.db()
        .set_routes(&["other".into()], Some("db-model"), "chat")
        .unwrap();
    core.db().set_smart_enabled(true).unwrap();
    core.db().set_routing_v2_exec_enabled(true).unwrap();

    let mut pinned = crate::models::Provider::new(
        "pinned",
        crate::models::ToolKind::Codex,
        Some("https://upstream.example/v1".into()),
    );
    pinned.extra = serde_json::json!({"model": "pin-model"});
    pinned.protocol = crate::models::ProviderProtocol::Chat;

    let svc = ProxyService::new(core.clone()).with_instant_route(pinned);
    let state = svc.routing_state();

    assert_eq!(state.providers.len(), 1);
    assert_eq!(state.providers[0].id, "pinned");
    assert!(!state.smart_enabled);
    assert!(!state.routing_v2_exec);
    assert!(state.tier_routes.is_empty());
    assert!(state.model_routes.is_empty());
    assert!(state.overrides.is_empty());

    let routes = state
        .effective_routes_for_tool(Some(crate::models::ToolKind::Codex))
        .expect("pinned tool routes");
    assert_eq!(routes.0, vec!["pinned".to_string()]);
    assert_eq!(routes.1.as_deref(), Some("pin-model"));
    assert_eq!(routes.2, "chat");

    // Mutate DB after pin: routing_state must stay frozen.
    core.db()
        .set_routes(&["other".into()], Some("after"), "responses")
        .unwrap();
    let again = svc.routing_state();
    assert_eq!(again.providers.len(), 1);
    assert_eq!(again.providers[0].id, "pinned");
    assert_eq!(
        again
            .effective_routes_for_tool(Some(crate::models::ToolKind::Codex))
            .unwrap()
            .0,
        vec!["pinned".to_string()]
    );
}

#[test]
fn resolve_secret_prefers_in_memory_override() {
    let dir = tempfile::tempdir().unwrap();
    let core = test_core(&dir, &[("yy", "https://up.example/v1", "sk-vault")]);
    let p = core
        .list(Some(crate::models::ToolKind::Codex))
        .unwrap()
        .into_iter()
        .find(|p| p.id == "yy")
        .unwrap();

    let svc = ProxyService::new(core).with_secret_override(&p.key_ref, "sk-override");
    assert_eq!(
        svc.resolve_secret(&p.key_ref).as_deref(),
        Some("sk-override")
    );
    assert_eq!(svc.resolve_secret("missing-ref"), None);
}

#[tokio::test]
async fn instant_temp_gateway_forwards_with_override_and_enforces_egress() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    up.respond_with(
        200,
        r#"{"choices":[{"message":{"content":"ok"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );
    let decoy = MockUpstream::spawn().await;

    let core = test_core(&dir, &[("decoy", &decoy.url(), "sk-decoy")]);
    core.db()
        .set_routes(&["decoy".into()], None, "chat")
        .unwrap();

    let mut pinned =
        crate::models::Provider::new("pinned-one", crate::models::ToolKind::Aider, Some(up.url()));
    pinned.protocol = crate::models::ProviderProtocol::Chat;

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let key_ref = pinned.key_ref.clone();
    let svc = ProxyService::new(core.clone())
        .with_host_port("127.0.0.1", port)
        .with_require_client_token(true)
        .with_instant_route(pinned)
        .with_secret_override(key_ref, "sk-override-key")
        .with_drain_budget(std::time::Duration::from_secs(1));
    let token = svc
        .token_manager
        .get_or_create(crate::models::ToolKind::Aider)
        .unwrap();

    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let handle = tokio::spawn(async move {
        svc.serve_with_listener_and_shutdown(listener, async move {
            let _ = rx.await;
        })
        .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let (code, body) = http_post_json(
        &format!("http://127.0.0.1:{port}"),
        "/v1/chat/completions",
        r#"{"model":"gpt-4o","messages":[{"role":"user","content":"hi"}]}"#,
        &format!("Bearer {token}"),
    )
    .await;
    assert_eq!(code, 200, "temp gateway forward failed: {body}");
    assert_eq!(
        up.last_request().await.authorization,
        "Bearer sk-override-key"
    );
    assert_eq!(decoy.call_count().await, 0);

    let _ = tx.send(());
    handle.await.unwrap().unwrap();

    // Off-whitelist non-loopback domain pinned in memory must still be blocked by egress.
    let mut blocked = crate::models::Provider::new(
        "off-whitelist",
        crate::models::ToolKind::Aider,
        Some("https://blocked-override.invalid/v1".into()),
    );
    blocked.protocol = crate::models::ProviderProtocol::Chat;
    let blocked_ref = blocked.key_ref.clone();
    let svc2 = ProxyService::new(core)
        .with_require_client_token(true)
        .with_instant_route(blocked)
        .with_secret_override(blocked_ref, "sk-secret");
    let url2 = spawn_service(svc2).await;
    let (code2, body2) = http_post_json(
        &url2,
        "/v1/chat/completions",
        r#"{"model":"gpt-4o","messages":[{"role":"user","content":"hi"}]}"#,
        &format!("Bearer {token}"),
    )
    .await;
    assert_eq!(code2, 403, "{body2}");
    assert!(body2.contains("xfade_egress_blocked"), "{body2}");
}

#[tokio::test]
async fn instant_temp_gateways_stay_isolated_under_concurrency() {
    let dir = tempfile::tempdir().unwrap();
    let up_a = MockUpstream::spawn().await;
    let up_b = MockUpstream::spawn().await;
    up_a.respond_with(
        200,
        r#"{"id":"a","usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );
    up_b.respond_with(
        200,
        r#"{"id":"b","usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );

    let core = test_core(&dir, &[]);
    let mut prov_a =
        crate::models::Provider::new("prov-a", crate::models::ToolKind::Codex, Some(up_a.url()));
    prov_a.protocol = crate::models::ProviderProtocol::Chat;
    let mut prov_b =
        crate::models::Provider::new("prov-b", crate::models::ToolKind::Codex, Some(up_b.url()));
    prov_b.protocol = crate::models::ProviderProtocol::Chat;

    let ref_a = prov_a.key_ref.clone();
    let ref_b = prov_b.key_ref.clone();
    let svc_a = ProxyService::new(core.clone())
        .with_require_client_token(true)
        .with_instant_route(prov_a)
        .with_secret_override(ref_a, "sk-a");
    let svc_b = ProxyService::new(core)
        .with_require_client_token(true)
        .with_instant_route(prov_b)
        .with_secret_override(ref_b, "sk-b");

    let tok_a = svc_a
        .token_manager
        .get_or_create(crate::models::ToolKind::Codex)
        .unwrap();
    let tok_b = svc_b
        .token_manager
        .get_or_create(crate::models::ToolKind::Codex)
        .unwrap();

    let url_a = spawn_service(svc_a).await;
    let url_b = spawn_service(svc_b).await;
    let auth_a = format!("Bearer {tok_a}");
    let auth_b = format!("Bearer {tok_b}");

    let ((ca, _), (cb, _)) = tokio::join!(
        http_post_json(
            &url_a,
            "/v1/chat/completions",
            r#"{"model":"m","messages":[]}"#,
            &auth_a,
        ),
        http_post_json(
            &url_b,
            "/v1/chat/completions",
            r#"{"model":"m","messages":[]}"#,
            &auth_b,
        ),
    );
    assert_eq!(ca, 200);
    assert_eq!(cb, 200);
    assert_eq!(up_a.last_request().await.authorization, "Bearer sk-a");
    assert_eq!(up_b.last_request().await.authorization, "Bearer sk-b");
    assert_eq!(up_a.call_count().await, 1);
    assert_eq!(up_b.call_count().await, 1);
}

#[tokio::test]
async fn switching_pi_tool_routes_overrides_stale_model_routes_pin() {
    let dir = tempfile::tempdir().unwrap();
    let up1 = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = test_core(&dir, &[]);
    core.add_provider(
        crate::models::Provider::new("p1", crate::models::ToolKind::Pi, Some(up1.url())),
        Some("k1"),
    )
    .unwrap();
    core.add_provider(
        crate::models::Provider::new("p2", crate::models::ToolKind::Pi, Some(up2.url())),
        Some("k2"),
    )
    .unwrap();
    core.db()
        .set_tool_routes("pi", &["p1".into(), "p2".into()], None, "chat")
        .unwrap();
    core.db().set_models_merge_enabled(true).unwrap();

    // Seed stale model_routes pin to p1 (created by an earlier aggregated /v1/models).
    let mut seed = crate::store::db::ModelRoutes::new();
    seed.insert(
        "gpt-4o".to_string(),
        crate::store::db::ModelRoute {
            route_id: "p1".to_string(),
            upstream_model: "gpt-4o".to_string(),
        },
    );
    core.db().set_model_routes(&seed).unwrap();

    let svc = ProxyService::new(core.clone());
    let pi_token = svc
        .token_manager
        .get_or_create(crate::models::ToolKind::Pi)
        .unwrap();
    let url = spawn_service(svc).await;
    let auth = format!("Bearer {pi_token}");

    up1.respond_with(
        422,
        r#"{"message":"Budget has been exceeded!","type":"budget_exceeded","param":null,"code":"422"}"#,
    );
    up2.respond_with(
        200,
        r#"{"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );

    // Simulate TUI/CLI switching Pi from p1 to p2 while keeping p1 as fallback.
    core.db()
        .set_tool_routes("pi", &["p2".into(), "p1".into()], None, "chat")
        .unwrap();

    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"gpt-4o","messages":[{"role":"user","content":"hi"}]}"#,
        &auth,
    )
    .await;

    assert_eq!(status, 200);
    assert_eq!(
        up2.call_count().await,
        1,
        "switched primary p2 should handle the same model immediately"
    );
    assert_eq!(
        up1.call_count().await,
        0,
        "stale model_routes pin must not route back to p1"
    );
}

#[tokio::test]
async fn failover_on_422_budget_exceeded_when_failover_4xx_enabled() {
    let dir = tempfile::tempdir().unwrap();
    let up1 = MockUpstream::spawn().await;
    let up2 = MockUpstream::spawn().await;
    let core = test_core(&dir, &[("p1", &up1.url(), "k1"), ("p2", &up2.url(), "k2")]);
    core.db()
        .set_routes(&["p1".into(), "p2".into()], None, "chat")
        .unwrap();
    core.db().set_failover_4xx(true).unwrap();

    let url = spawn_service(ProxyService::new(core)).await;
    up1.respond_with(
        422,
        r#"{"message":"Budget has been exceeded!","type":"budget_exceeded","param":null,"code":"422"}"#,
    );
    up2.respond_with(
        200,
        r#"{"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );

    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"gpt-4o","messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;

    assert_eq!(status, 200);
    assert_eq!(up1.call_count().await, 1);
    assert_eq!(up2.call_count().await, 1);
}

#[tokio::test]
async fn proxy_combo_prefix_routes_without_mutating_global_state() {
    use crate::model_alias::RouteSource;

    let dir = tempfile::tempdir().unwrap();
    let up_a = MockUpstream::spawn().await;
    let up_b = MockUpstream::spawn().await;
    let core = test_core(&dir, &[]);
    core.add_provider(
        crate::models::Provider::new("pa", crate::models::ToolKind::Codex, Some(up_a.url())),
        Some("ka"),
    )
    .unwrap();
    core.add_provider(
        crate::models::Provider::new("pb", crate::models::ToolKind::Codex, Some(up_b.url())),
        Some("kb"),
    )
    .unwrap();
    core.db()
        .set_routes(&["pa".into(), "pb".into()], None, "chat")
        .unwrap();

    // Save profile "daily" -> alias routes to pa.
    core.db()
        .set_model_mapping("alias", "pa", "model-daily")
        .unwrap();
    core.db()
        .upsert_model_override(
            "*",
            "alias",
            "pa",
            "model-daily",
            Some(1),
            RouteSource::Manual,
        )
        .unwrap();
    core.db()
        .save_model_map_profile("daily", "daily combo", None)
        .unwrap();
    // Save profile "heavy" -> alias routes to pb.
    core.db().clear_model_mappings().unwrap();
    core.db().delete_model_override("*", "alias", "pa").unwrap();
    core.db()
        .set_model_mapping("alias", "pb", "model-heavy")
        .unwrap();
    core.db()
        .upsert_model_override(
            "*",
            "alias",
            "pb",
            "model-heavy",
            Some(1),
            RouteSource::Manual,
        )
        .unwrap();
    core.db()
        .save_model_map_profile("heavy", "heavy combo", None)
        .unwrap();
    // Clear global tables so only profile overlays supply routing rules.
    core.db().clear_model_mappings().unwrap();
    core.db().delete_model_override("*", "alias", "pb").unwrap();

    let url = spawn_service(ProxyService::new(core.clone())).await;
    up_a.respond_with(
        200,
        r#"{"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );
    up_b.respond_with(
        200,
        r#"{"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );

    let (s1, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"combo/daily:alias","messages":[{"role":"user","content":"a"}]}"#,
        "Bearer x",
    )
    .await;
    let (s2, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"combo/heavy:alias","messages":[{"role":"user","content":"b"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(s1, 200);
    assert_eq!(s2, 200);
    assert_eq!(up_a.call_count().await, 1);
    assert_eq!(up_b.call_count().await, 1);
    assert!(core.db().get_model_mappings().unwrap().is_empty());
    assert!(core.db().list_model_overrides(None).unwrap().is_empty());
}

#[tokio::test]
async fn proxy_combo_prefix_overrides_scoped_token_for_single_request() {
    use crate::model_alias::RouteSource;

    let dir = tempfile::tempdir().unwrap();
    let up_a = MockUpstream::spawn().await;
    let up_b = MockUpstream::spawn().await;
    let core = test_core(&dir, &[]);
    core.add_provider(
        crate::models::Provider::new("pa", crate::models::ToolKind::Codex, Some(up_a.url())),
        Some("ka"),
    )
    .unwrap();
    core.add_provider(
        crate::models::Provider::new("pb", crate::models::ToolKind::Codex, Some(up_b.url())),
        Some("kb"),
    )
    .unwrap();
    core.db()
        .set_routes(&["pa".into(), "pb".into()], None, "chat")
        .unwrap();
    core.db()
        .set_model_mapping("alias", "pa", "model-daily")
        .unwrap();
    core.db()
        .upsert_model_override(
            "codex",
            "alias",
            "pa",
            "model-daily",
            Some(1),
            RouteSource::Manual,
        )
        .unwrap();
    core.db()
        .save_model_map_profile("daily", "daily combo", None)
        .unwrap();
    core.db().clear_model_mappings().unwrap();
    core.db()
        .delete_model_override("codex", "alias", "pa")
        .unwrap();
    core.db()
        .set_model_mapping("alias", "pb", "model-heavy")
        .unwrap();
    core.db()
        .upsert_model_override(
            "codex",
            "alias",
            "pb",
            "model-heavy",
            Some(1),
            RouteSource::Manual,
        )
        .unwrap();
    core.db()
        .save_model_map_profile("heavy", "heavy combo", None)
        .unwrap();
    core.db().clear_model_mappings().unwrap();
    core.db()
        .delete_model_override("codex", "alias", "pb")
        .unwrap();

    let svc = ProxyService::new(core.clone());
    let daily_tok = svc
        .token_manager
        .create_profile_token(crate::models::ToolKind::Codex, "daily")
        .unwrap();
    let url = spawn_service(svc).await;
    up_a.respond_with(
        200,
        r#"{"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );
    up_b.respond_with(
        200,
        r#"{"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );

    let auth = format!("Bearer {daily_tok}");
    let (s1, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"combo/heavy:alias","messages":[{"role":"user","content":"1"}]}"#,
        &auth,
    )
    .await;
    let (s2, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"alias","messages":[{"role":"user","content":"2"}]}"#,
        &auth,
    )
    .await;
    assert_eq!(s1, 200);
    assert_eq!(s2, 200);
    assert_eq!(up_b.call_count().await, 1);
    assert_eq!(up_a.call_count().await, 1);
}

#[tokio::test]
async fn proxy_unknown_or_deleted_profile_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[]);
    core.add_provider(
        crate::models::Provider::new("pa", crate::models::ToolKind::Codex, Some(up.url())),
        Some("ka"),
    )
    .unwrap();
    core.db().set_routes(&["pa".into()], None, "chat").unwrap();
    core.db().set_model_mapping("alias", "pa", "m1").unwrap();
    core.db()
        .save_model_map_profile("gone", "temp", None)
        .unwrap();

    let svc = ProxyService::new(core.clone());
    let stale_tok = svc
        .token_manager
        .create_profile_token(crate::models::ToolKind::Codex, "gone")
        .unwrap();
    // Simulate deleting the profile while a window still holds a stale scoped token.
    core.db().delete_model_map_profile("gone").unwrap();
    core.db()
        .upsert_profile_token(&stale_tok, "codex", "gone", 0)
        .unwrap();
    let url = spawn_service(svc).await;

    let (s_unknown, body_unknown) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"combo/missing","messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(s_unknown, 400);
    assert!(body_unknown.contains("unknown_profile"), "{body_unknown}");

    let (s_deleted, body_deleted) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"alias","messages":[{"role":"user","content":"hi"}]}"#,
        &format!("Bearer {stale_tok}"),
    )
    .await;
    assert_eq!(s_deleted, 404);
    assert!(body_deleted.contains("profile_not_found"), "{body_deleted}");
    assert_eq!(up.call_count().await, 0);
}

#[tokio::test]
async fn proxy_combo_prefix_strips_prefix_on_passthrough() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[]);
    core.add_provider(
        crate::models::Provider::new("pa", crate::models::ToolKind::Codex, Some(up.url())),
        Some("ka"),
    )
    .unwrap();
    core.db().set_routes(&["pa".into()], None, "chat").unwrap();
    core.db()
        .save_model_map_profile("empty-pass", "no overrides", None)
        .unwrap();

    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(
        200,
        r#"{"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );

    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"combo/empty-pass:plain-model","messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(up.call_count().await, 1);
    let recorded = up.last_request().await;
    let req_json: serde_json::Value = serde_json::from_str(&recorded.body).unwrap();
    assert_eq!(req_json["model"], "plain-model");
}

#[tokio::test]
async fn proxy_bare_combo_preserves_tier_when_upstream_model_looks_smaller() {
    use crate::model_alias::{RouteSource, Tier};

    let dir = tempfile::tempdir().unwrap();
    let up_a = MockUpstream::spawn().await;
    let up_b = MockUpstream::spawn().await;
    let core = test_core(&dir, &[]);
    core.add_provider(
        crate::models::Provider::new("pa", crate::models::ToolKind::Codex, Some(up_a.url())),
        Some("ka"),
    )
    .unwrap();
    core.add_provider(
        crate::models::Provider::new("pb", crate::models::ToolKind::Codex, Some(up_b.url())),
        Some("kb"),
    )
    .unwrap();
    core.db()
        .set_routes(&["pa".into(), "pb".into()], None, "chat")
        .unwrap();
    // Flagship tier deliberately points to a model name that heuristics classify as Fast.
    core.db()
        .upsert_tier_route(
            "*",
            Tier::Flagship,
            "pb",
            "gpt-5-mini",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();
    core.db()
        .save_model_map_profile("flagship-mini", "tier test", None)
        .unwrap();
    core.db()
        .delete_tier_route("*", Tier::Flagship, "pb")
        .unwrap();

    let url = spawn_service(ProxyService::new(core)).await;
    up_a.respond_with(
        200,
        r#"{"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );
    up_b.respond_with(
        200,
        r#"{"usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
    );

    let (status, _) = http_post_json(
        &url,
        "/v1/chat/completions",
        r#"{"model":"combo/flagship-mini","messages":[{"role":"user","content":"hi"}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(up_a.call_count().await, 0);
    assert_eq!(up_b.call_count().await, 1);
    let recorded = up_b.last_request().await;
    let req_json: serde_json::Value = serde_json::from_str(&recorded.body).unwrap();
    assert_eq!(req_json["model"], "gpt-5-mini");
}

#[tokio::test]
async fn proxy_gemini_combo_keeps_explicit_model_and_clean_body() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[]);
    let mut gem = crate::models::Provider::new("gem", crate::models::ToolKind::Agy, Some(up.url()));
    gem.protocol = crate::models::ProviderProtocol::Gemini;
    core.add_provider(gem, Some("kg")).unwrap();
    core.db()
        .set_routes(&["gem".into()], None, "gemini")
        .unwrap();
    core.db()
        .save_model_map_profile("empty", "empty profile", None)
        .unwrap();

    let url = spawn_service(ProxyService::new(core)).await;
    up.respond_with(
        200,
        r#"{"candidates":[{"content":{"parts":[{"text":"ok"}]}}]}"#,
    );

    let (status, body) = http_post_json(
        &url,
        "/v1beta/models/combo/empty:gemini-custom:generateContent",
        r#"{"contents":[{"parts":[{"text":"hi"}]}]}"#,
        "Bearer x",
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let recorded = up.last_request().await;
    assert_eq!(
        recorded.path,
        "/v1beta/models/gemini-custom:generateContent"
    );
    let req_json: serde_json::Value = serde_json::from_str(&recorded.body).unwrap();
    assert!(req_json.get("model").is_none(), "{req_json}");
}

#[tokio::test]
async fn proxy_malformed_combo_fails_closed_locally() {
    let dir = tempfile::tempdir().unwrap();
    let up = MockUpstream::spawn().await;
    let core = test_core(&dir, &[]);
    core.add_provider(
        crate::models::Provider::new("pa", crate::models::ToolKind::Codex, Some(up.url())),
        Some("ka"),
    )
    .unwrap();
    core.db().set_routes(&["pa".into()], None, "chat").unwrap();

    let url = spawn_service(ProxyService::new(core)).await;
    for bad in ["combo/", "combo/missing:", "combo/:opus"] {
        let (status, body) = http_post_json(
            &url,
            "/v1/chat/completions",
            &serde_json::json!({
                "model": bad,
                "messages": [{"role": "user", "content": "hi"}]
            })
            .to_string(),
            "Bearer x",
        )
        .await;
        assert_eq!(status, 400, "{bad}: {body}");
        assert!(body.contains("invalid_combo_model"), "{bad}: {body}");
    }
    assert_eq!(up.call_count().await, 0);
}
