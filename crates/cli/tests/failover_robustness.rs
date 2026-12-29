mod common;

use axum::http::StatusCode;
use common::{setup_test_core, spawn_proxy_with_svc, MockAction, MockServer};
use std::time::Duration;
use xfade_core::models::{ProviderProtocol, ToolKind};
use xfade_core::proxy::robustness::TimeoutConfig;
use xfade_core::proxy::ProxyService;

// ── Scenario 1: Pre-Commit Upstream Error Body (HTTP 200 with error payload) ──

#[tokio::test]
async fn test_scenario_1_pre_commit_upstream_200_error_body_fails_over() {
    let dir = tempfile::tempdir().unwrap();

    // Upstream 1: Returns HTTP 200 OK with JSON error payload
    let up1 = MockServer::spawn(MockAction::StatusJson(
        StatusCode::OK,
        r#"{"error":{"message":"Internal server capacity error","type":"server_error","code":"server_overloaded"}}"#.to_string(),
    ))
    .await;

    // Upstream 2: Returns HTTP 200 OK with valid choices response
    let up2 = MockServer::spawn(MockAction::StatusJson(
        StatusCode::OK,
        r#"{"choices":[{"message":{"content":"Healthy response from candidate 2"}}],"usage":{"prompt_tokens":10,"completion_tokens":5}}"#.to_string(),
    ))
    .await;

    let core = setup_test_core(
        &dir,
        &[
            ("p1", &up1.url, ProviderProtocol::Chat),
            ("p2", &up2.url, ProviderProtocol::Chat),
        ],
    );

    let (url, cb) = spawn_proxy_with_svc(ProxyService::new(core)).await;

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{url}/v1/chat/completions"))
        .header("authorization", "Bearer test-key")
        .header("x-xfade-tool", "aider")
        .json(&serde_json::json!({
            "model": "mock-model",
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();

    let status = resp.status();
    let failover_header = resp
        .headers()
        .get("x-xfade-failover-path")
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let body = resp.text().await.unwrap();

    assert_eq!(status, StatusCode::OK);
    assert!(
        body.contains("Healthy response from candidate 2"),
        "expected candidate 2 body, got: {body}"
    );
    assert!(
        !body.contains("Internal server capacity error"),
        "error body from candidate 1 must not leak to client"
    );
    assert!(
        failover_header.is_some(),
        "failover header must track trajectory"
    );
    assert_eq!(
        cb.failure_count(&xfade_core::proxy::circuit_key(ToolKind::Aider, "p1")),
        1,
        "candidate 1 failure must be recorded on circuit breaker"
    );
}

// ── Scenario 2: Pre-Commit TTFT Timeout Fails Over ───────────────────────────

#[tokio::test]
async fn test_scenario_2_pre_commit_ttft_timeout_fails_over() {
    let dir = tempfile::tempdir().unwrap();

    // Upstream 1: Sends headers but stalls (sleeps 400ms before sending anything)
    let up1 = MockServer::spawn(MockAction::SseDelayed(
        StatusCode::OK,
        Duration::from_millis(400),
        vec![r#"data: {"choices":[{"delta":{"content":"late"}}]}"#.to_string()],
    ))
    .await;

    // Upstream 2: Returns SSE stream immediately
    let up2 = MockServer::spawn(MockAction::Sse(
        StatusCode::OK,
        vec![
            r#"data: {"choices":[{"delta":{"content":"Fast tokens from candidate 2"}}]}"#
                .to_string(),
            "data: [DONE]".to_string(),
        ],
    ))
    .await;

    let core = setup_test_core(
        &dir,
        &[
            ("p1", &up1.url, ProviderProtocol::Chat),
            ("p2", &up2.url, ProviderProtocol::Chat),
        ],
    );

    // Set tight TTFT timeout (150ms) to trigger pre-commit failover
    let timeouts = TimeoutConfig {
        connect_timeout: Duration::from_secs(5),
        ttft_timeout: Duration::from_millis(150),
        idle_timeout: Duration::from_secs(5),
        total_non_stream_timeout: Duration::from_secs(5),
    };
    let (url, cb) = spawn_proxy_with_svc(ProxyService::new(core).with_timeouts(timeouts)).await;

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{url}/v1/chat/completions"))
        .header("authorization", "Bearer test-key")
        .header("x-xfade-tool", "aider")
        .json(&serde_json::json!({
            "model": "mock-model",
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.text().await.unwrap();

    assert!(
        body.contains("Fast tokens from candidate 2"),
        "expected fast response from candidate 2, got: {body}"
    );
    assert_eq!(
        cb.failure_count(&xfade_core::proxy::circuit_key(ToolKind::Aider, "p1")),
        1,
        "TTFT timeout must record failure on candidate 1"
    );
}

// ── Scenario 3: Post-Commit Mid-Stream Connection Drop ───────────────────────

#[tokio::test]
async fn test_scenario_3_post_commit_mid_stream_connection_drop_synthesizes_error() {
    let dir = tempfile::tempdir().unwrap();

    // Upstream 1: Emits valid text delta, then drops TCP connection mid-stream
    let up1 = MockServer::spawn(MockAction::SseErrorMidStream(
        StatusCode::OK,
        vec![r#"data: {"choices":[{"delta":{"content":"Committed text tokens..."}}]}"#.to_string()],
    ))
    .await;

    // Upstream 2: Fallback route - must NEVER be called once committed!
    let up2 = MockServer::spawn(MockAction::Sse(
        StatusCode::OK,
        vec![
            r#"data: {"choices":[{"delta":{"content":"Should NEVER be replayed!"}}]}"#.to_string(),
            "data: [DONE]".to_string(),
        ],
    ))
    .await;

    let core = setup_test_core(
        &dir,
        &[
            ("p1", &up1.url, ProviderProtocol::Chat),
            ("p2", &up2.url, ProviderProtocol::Chat),
        ],
    );

    let (url, cb) = spawn_proxy_with_svc(ProxyService::new(core)).await;

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{url}/v1/chat/completions"))
        .header("authorization", "Bearer test-key")
        .header("x-xfade-tool", "aider")
        .header("x-request-id", "req-test-scenario-3")
        .json(&serde_json::json!({
            "model": "mock-model",
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.text().await.unwrap();

    // 1. Text before interruption was received
    assert!(
        body.contains("Committed text tokens..."),
        "client must receive committed text, got: {body}"
    );
    // 2. Synthesized protocol-native interruption event
    assert!(
        body.contains(r#""code":"xfade_stream_interrupted""#),
        "body must contain xfade_stream_interrupted code: {body}"
    );
    assert!(
        body.contains(r#""retryable":true"#),
        "text-only interruption must be retryable: true: {body}"
    );
    assert!(
        body.contains(r#""request_id":"req-test-scenario-3""#),
        "interruption event must preserve request_id: {body}"
    );
    assert!(
        body.ends_with("data: [DONE]\n\n"),
        "stream must terminate cleanly with [DONE]: {body}"
    );
    // 3. Fallback route was NEVER called
    assert_eq!(
        up2.requests.lock().unwrap().len(),
        0,
        "post-commit interruption must NEVER replay to candidate 2"
    );
    // 4. Candidate 1 marked failed on circuit breaker
    assert_eq!(
        cb.failure_count(&xfade_core::proxy::circuit_key(ToolKind::Aider, "p1")),
        1,
        "interrupted stream must record failure on circuit breaker"
    );
}

// ── Scenario 4: Post-Commit Tool Call Interruption Non-Retryable ──────────────

#[tokio::test]
async fn test_scenario_4_post_commit_tool_call_interruption_non_retryable() {
    let dir = tempfile::tempdir().unwrap();

    // Upstream 1: Emits tool call start delta, then drops TCP connection
    let up1 = MockServer::spawn(MockAction::SseErrorMidStream(
        StatusCode::OK,
        vec![
            r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_abc","type":"function","function":{"name":"write_file","arguments":""}}]}}]}"#.to_string(),
        ],
    ))
    .await;

    // Upstream 2: Fallback route - must NEVER be called
    let up2 = MockServer::spawn(MockAction::Sse(
        StatusCode::OK,
        vec![
            r#"data: {"choices":[{"delta":{"content":"Should NEVER be replayed!"}}]}"#.to_string(),
            "data: [DONE]".to_string(),
        ],
    ))
    .await;

    let core = setup_test_core(
        &dir,
        &[
            ("p1", &up1.url, ProviderProtocol::Chat),
            ("p2", &up2.url, ProviderProtocol::Chat),
        ],
    );

    let (url, cb) = spawn_proxy_with_svc(ProxyService::new(core)).await;

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{url}/v1/chat/completions"))
        .header("authorization", "Bearer test-key")
        .header("x-xfade-tool", "aider")
        .header("x-request-id", "req-test-tool-call-4")
        .json(&serde_json::json!({
            "model": "mock-model",
            "messages": [{"role": "user", "content": "hi"}],
            "stream": true
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.text().await.unwrap();

    // 1. Tool call delta was received
    assert!(
        body.contains("tool_calls"),
        "client must receive tool_calls delta: {body}"
    );
    // 2. Synthesized protocol-native interruption event with retryable: false
    assert!(
        body.contains(r#""code":"xfade_stream_interrupted""#),
        "body must contain xfade_stream_interrupted code: {body}"
    );
    assert!(
        body.contains(r#""retryable":false"#),
        "tool-call interruption must be retryable: false to prevent duplicate side effects: {body}"
    );
    assert!(
        body.contains(r#""request_id":"req-test-tool-call-4""#),
        "interruption event must preserve request_id: {body}"
    );
    // 3. Fallback route was NEVER called
    assert_eq!(
        up2.requests.lock().unwrap().len(),
        0,
        "tool-call interruption must NEVER replay to candidate 2"
    );
    // 4. Candidate 1 marked failed on circuit breaker
    assert_eq!(
        cb.failure_count(&xfade_core::proxy::circuit_key(ToolKind::Aider, "p1")),
        1,
        "interrupted tool-call stream must record failure on circuit breaker"
    );
}

// ── Scenario 5: Intra-Upstream Retry with Retry-After ─────────────────────────

#[tokio::test]
async fn test_scenario_5_intra_upstream_retry_with_retry_after() {
    let dir = tempfile::tempdir().unwrap();

    // Upstream 1: Returns 429 on first call with Retry-After: 0, then 200 on retry
    let up1 = MockServer::spawn(MockAction::Sequence(vec![
        MockAction::StatusJsonWithHeaders(
            StatusCode::TOO_MANY_REQUESTS,
            vec![("retry-after".to_string(), "0".to_string())],
            r#"{"error":{"message":"rate limited, please back off"}}"#.to_string(),
        ),
        MockAction::StatusJson(
            StatusCode::OK,
            r#"{"choices":[{"message":{"content":"Success on intra-upstream retry"}}],"usage":{"prompt_tokens":12,"completion_tokens":6}}"#.to_string(),
        ),
    ]))
    .await;

    // Upstream 2: Fallback route - should NOT be called because p1 retry succeeds
    let up2 = MockServer::spawn(MockAction::StatusJson(
        StatusCode::OK,
        r#"{"choices":[{"message":{"content":"From candidate 2"}}]}"#.to_string(),
    ))
    .await;

    let core = setup_test_core(
        &dir,
        &[
            ("p1", &up1.url, ProviderProtocol::Chat),
            ("p2", &up2.url, ProviderProtocol::Chat),
        ],
    );

    let (url, cb) = spawn_proxy_with_svc(ProxyService::new(core)).await;

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{url}/v1/chat/completions"))
        .header("authorization", "Bearer test-key")
        .header("x-xfade-tool", "aider")
        .json(&serde_json::json!({
            "model": "mock-model",
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.text().await.unwrap();

    assert!(
        body.contains("Success on intra-upstream retry"),
        "expected success on retry from candidate 1, got: {body}"
    );
    // Candidate 1 was called twice (initial attempt + retry)
    assert_eq!(
        up1.requests.lock().unwrap().len(),
        2,
        "candidate 1 must be called twice"
    );
    // Candidate 2 was not called
    assert_eq!(
        up2.requests.lock().unwrap().len(),
        0,
        "candidate 2 must not be called when intra-upstream retry succeeds"
    );
    // Candidate 1 circuit breaker did not trip
    assert_eq!(
        cb.failure_count(&xfade_core::proxy::circuit_key(ToolKind::Aider, "p1")),
        0,
        "successful retry must not record circuit breaker failure"
    );
}

// ── Scenario 6: Heterogeneous Protocol Post-Commit Interruption ─────────────

#[tokio::test]
async fn test_scenario_6_heterogeneous_protocol_post_commit_interruption_synthesizes_error() {
    let dir = tempfile::tempdir().unwrap();

    // Upstream 1: Chat protocol emits text delta then drops TCP connection mid-stream
    let up1 = MockServer::spawn(MockAction::SseErrorMidStream(
        StatusCode::OK,
        vec![
            r#"data: {"choices":[{"delta":{"role":"assistant","content":"Heterogeneous tokens..."}}]}"#.to_string(),
        ],
    ))
    .await;

    // Upstream 2: Fallback route - must NEVER be called once committed!
    let up2 = MockServer::spawn(MockAction::Sse(
        StatusCode::OK,
        vec![
            r#"data: {"choices":[{"delta":{"content":"Should NEVER replay"}}]}"#.to_string(),
            "data: [DONE]".to_string(),
        ],
    ))
    .await;

    let core = setup_test_core(
        &dir,
        &[
            ("p1", &up1.url, ProviderProtocol::Chat),
            ("p2", &up2.url, ProviderProtocol::Chat),
        ],
    );

    let (url, cb) = spawn_proxy_with_svc(ProxyService::new(core)).await;

    // Inbound client uses Anthropic Messages protocol
    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{url}/v1/messages"))
        .header("authorization", "Bearer test-key")
        .header("x-xfade-tool", "claude_code")
        .header("x-request-id", "req-test-scenario-6")
        .header("anthropic-version", "2023-06-01")
        .json(&serde_json::json!({
            "model": "mock-model",
            "messages": [{"role": "user", "content": "hi"}],
            "max_tokens": 100,
            "stream": true
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.text().await.unwrap();

    // 1. Converted text delta was received by Anthropic client
    assert!(
        body.contains("Heterogeneous tokens..."),
        "client must receive converted text, got: {body}"
    );
    // 2. Synthesized protocol-native Anthropic error event
    assert!(
        body.contains("event: error"),
        "Anthropic client must receive event: error on mid-stream interruption: {body}"
    );
    assert!(
        body.contains(r#""type":"xfade_stream_interrupted""#),
        "interruption payload must have type xfade_stream_interrupted: {body}"
    );
    assert!(
        body.contains(r#""retryable":true"#),
        "text-only interruption must be retryable: true: {body}"
    );
    // 3. Fallback was NEVER called
    assert_eq!(
        up2.requests.lock().unwrap().len(),
        0,
        "post-commit interruption must NEVER replay to candidate 2"
    );
    // 4. Candidate 1 circuit breaker marked failed
    assert_eq!(
        cb.failure_count(&xfade_core::proxy::circuit_key(ToolKind::Aider, "p1")),
        1,
        "interrupted upstream must record circuit breaker failure"
    );
}

// ── Scenario 7: Post-Commit Mid-Stream Idle Timeout ──────────────────────────

#[tokio::test]
async fn test_scenario_7_post_commit_idle_timeout_synthesizes_error() {
    let dir = tempfile::tempdir().unwrap();

    // Upstream emits Anthropic message_start + content_block_delta, then stalls for 500ms.
    let up1 = MockServer::spawn(MockAction::SseStallMidStream(
        StatusCode::OK,
        vec![
            r#"event: message_start
data: {"type":"message_start","message":{"id":"msg_1","type":"message","role":"assistant","content":[],"model":"claude-sonnet-4-20250514"}}"#
                .to_string(),
            r#"event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Thinking..."}}"#
                .to_string(),
        ],
        Duration::from_millis(500),
    ))
    .await;

    let core = setup_test_core(&dir, &[("p1", &up1.url, ProviderProtocol::Messages)]);
    let timeouts = TimeoutConfig {
        connect_timeout: Duration::from_secs(5),
        ttft_timeout: Duration::from_secs(5),
        idle_timeout: Duration::from_millis(120),
        total_non_stream_timeout: Duration::from_secs(5),
    };
    let (url, cb) = spawn_proxy_with_svc(ProxyService::new(core).with_timeouts(timeouts)).await;

    let client = reqwest::Client::new();
    let resp = client
        .post(format!("{url}/v1/messages"))
        .header("x-api-key", "test-key")
        .header("x-xfade-tool", "aider")
        .header("anthropic-version", "2023-06-01")
        .json(&serde_json::json!({
            "model": "mock-model",
            "messages": [{"role": "user", "content": "hi"}],
            "max_tokens": 100,
            "stream": true
        }))
        .send()
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::OK);
    let body = resp.text().await.unwrap();

    assert!(
        body.contains("Thinking..."),
        "expected committed text before stall, got: {body}"
    );
    assert!(
        body.contains(r#""type":"xfade_stream_interrupted""#),
        "expected xfade_stream_interrupted on idle timeout, got: {body}"
    );
    assert!(
        body.contains(r#""message":"upstream connection lost mid-stream""#),
        "expected preserved client error message, got: {body}"
    );
    assert_eq!(
        cb.failure_count(&xfade_core::proxy::circuit_key(ToolKind::Aider, "p1")),
        1,
        "idle timeout must record circuit breaker failure"
    );
}

#[tokio::test]
async fn f1_f2_matrix_failover_and_all_fail_503_with_cb_keys() {
    use xfade_core::model_alias::{RouteSource, Tier};

    let dir = tempfile::tempdir().unwrap();
    let p1 = MockServer::spawn(MockAction::StatusJson(
        StatusCode::INTERNAL_SERVER_ERROR,
        r#"{"error":"p1 down"}"#.into(),
    ))
    .await;
    let p2 = MockServer::spawn(MockAction::StatusJson(
        StatusCode::OK,
        r#"{"id":"c2","choices":[{"message":{"role":"assistant","content":"ok"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#.into(),
    ))
    .await;
    let core = setup_test_core(
        &dir,
        &[
            ("p1", &p1.url, ProviderProtocol::Chat),
            ("p2", &p2.url, ProviderProtocol::Chat),
        ],
    );
    core.db()
        .upsert_tier_route(
            "aider",
            Tier::Balanced,
            "p1",
            "m1",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();
    core.db()
        .upsert_tier_route(
            "aider",
            Tier::Balanced,
            "p2",
            "m2",
            Some(2),
            None,
            RouteSource::Manual,
        )
        .unwrap();

    let svc = ProxyService::new(core.clone());
    let tok = svc.token_manager.get_or_create(ToolKind::Aider).unwrap();
    let (url, cb) = spawn_proxy_with_svc(svc).await;
    let resp = reqwest::Client::new()
        .post(format!("{url}/v1/chat/completions"))
        .header("Authorization", format!("Bearer {tok}"))
        .json(&serde_json::json!({
            "model": "sonnet",
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let path_hdr = resp
        .headers()
        .get("x-xfade-failover-path")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(path_hdr.contains("p1") && path_hdr.contains("p2"));

    // F2/F3: trip both circuits -> 503 with circuit_open; reset one -> recovers
    for _ in 0..5 {
        cb.record_failure("aider/p1");
        cb.record_failure("aider/p2");
    }
    let resp503 = reqwest::Client::new()
        .post(format!("{url}/v1/chat/completions"))
        .header("Authorization", format!("Bearer {tok}"))
        .json(&serde_json::json!({
            "model": "sonnet",
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp503.status(), StatusCode::SERVICE_UNAVAILABLE);
    let body503 = resp503.text().await.unwrap();
    assert!(body503.contains("circuit_open"), "got: {body503}");

    cb.reset("aider/p1");
}

#[tokio::test]
async fn f4_f5_matrix_heterogeneous_protocol_and_tool_beats_wildcard() {
    use xfade_core::model_alias::{RouteSource, Tier};

    let dir = tempfile::tempdir().unwrap();
    let p_ant = MockServer::spawn(MockAction::StatusJson(
        StatusCode::BAD_GATEWAY,
        r#"{"error":"ant down"}"#.into(),
    ))
    .await;
    let p_chat = MockServer::spawn(MockAction::StatusJson(
        StatusCode::OK,
        r#"{"id":"c1","choices":[{"message":{"role":"assistant","content":"ok"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#.into(),
    ))
    .await;
    let core = setup_test_core(
        &dir,
        &[
            ("p_ant", &p_ant.url, ProviderProtocol::Messages),
            ("p_chat", &p_chat.url, ProviderProtocol::Chat),
        ],
    );
    // Global '*' row vs tool-specific row (F5)
    core.db()
        .upsert_tier_route(
            "*",
            Tier::Balanced,
            "p_chat",
            "global-model",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();
    core.db()
        .upsert_tier_route(
            "aider",
            Tier::Balanced,
            "p_ant",
            "ant-sonnet",
            Some(1),
            None,
            RouteSource::Manual,
        )
        .unwrap();
    core.db()
        .upsert_tier_route(
            "aider",
            Tier::Balanced,
            "p_chat",
            "chat-sonnet",
            Some(2),
            None,
            RouteSource::Manual,
        )
        .unwrap();

    let svc = ProxyService::new(core);
    let tok = svc.token_manager.get_or_create(ToolKind::Aider).unwrap();
    let (url, _) = spawn_proxy_with_svc(svc).await;
    let resp = reqwest::Client::new()
        .post(format!("{url}/v1/messages"))
        .header("x-api-key", tok)
        .header("anthropic-version", "2023-06-01")
        .json(&serde_json::json!({
            "model": "sonnet",
            "max_tokens": 16,
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let chat_reqs = p_chat.requests.lock().unwrap();
    assert_eq!(chat_reqs.len(), 1);
    assert_eq!(chat_reqs[0].path, "/v1/chat/completions");
    assert!(
        chat_reqs[0].body.contains("chat-sonnet"),
        "expected chat-sonnet in body, got: {}",
        chat_reqs[0].body
    );
}

/// End-to-end verification for `use_provider` failover preservation + `diagnosis-2026-12-10` contract:
/// 1) With `tool_routes = ["p1", "p2"]`, switching active provider via `use_provider` preserves failover.
/// 2) When only `use_provider` was run (`tool_routes = ["p1"]`), global `proxy use` is masked by `tool_routes`.
#[tokio::test]
async fn test_use_provider_preserves_tool_token_failover_chain() {
    std::env::set_var("XFADE_TEST_SKIP_SPAWN", "1");
    let dir = tempfile::tempdir().unwrap();
    let up_429 = MockServer::spawn(MockAction::StatusJson(
        StatusCode::TOO_MANY_REQUESTS,
        r#"{"error":{"message":"rate limited"}}"#.to_string(),
    ))
    .await;
    let up_ok = MockServer::spawn(MockAction::StatusJson(
        StatusCode::OK,
        r#"{"id":"c1","choices":[{"message":{"role":"assistant","content":"failover ok"}}],"usage":{"prompt_tokens":5,"completion_tokens":3}}"#.to_string(),
    ))
    .await;

    let core = setup_test_core(
        &dir,
        &[
            ("p1", &up_429.url, ProviderProtocol::Chat),
            ("p2", &up_ok.url, ProviderProtocol::Chat),
        ],
    );
    // setup_test_core uses ToolKind::Aider; configure tool_routes failover chain for Aider.
    core.db()
        .set_tool_routes("aider", &["p1".to_string(), "p2".to_string()], None, "chat")
        .unwrap();
    // Re-applying/switching active provider via `use_provider` must keep failover intact.
    core.use_provider(ToolKind::Aider, "p1", false).unwrap();

    let svc = ProxyService::new(core.clone());
    let tok = svc.token_manager.get_or_create(ToolKind::Aider).unwrap();
    let (url, _) = spawn_proxy_with_svc(svc).await;

    let resp = reqwest::Client::new()
        .post(format!("{url}/v1/messages"))
        .header("x-api-key", &tok)
        .header("anthropic-version", "2023-06-01")
        .json(&serde_json::json!({
            "model": "claude-sonnet-4",
            "max_tokens": 16,
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let path_hdr = resp
        .headers()
        .get("x-xfade-failover-path")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        path_hdr.contains("p1") && path_hdr.contains("p2"),
        "expected p1 -> p2 failover path, got: {path_hdr}"
    );

    // Contrast (diagnosis-2026-12-10): if tool_routes has only ["p1"], global `proxy_state.routes`
    // is masked by tool_routes so the tool token hits p1 (429) without failing over to p2.
    core.db()
        .set_tool_routes("aider", &["p1".to_string()], None, "chat")
        .unwrap();
    core.db()
        .set_routes_with_models(
            &["p1".to_string(), "p2".to_string()],
            None,
            "chat",
            &std::collections::BTreeMap::new(),
        )
        .unwrap();
    let resp_masked = reqwest::Client::new()
        .post(format!("{url}/v1/messages"))
        .header("x-api-key", &tok)
        .header("anthropic-version", "2023-06-01")
        .json(&serde_json::json!({
            "model": "claude-sonnet-4",
            "max_tokens": 16,
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(resp_masked.status(), StatusCode::TOO_MANY_REQUESTS);
}

// ── Thinking Capability Routing Boundaries (Phase 1) ─────────────────────────

#[tokio::test]
async fn test_same_protocol_thinking_fields_pass_through_golden_path() {
    let dir = tempfile::tempdir().unwrap();
    let chat_up = MockServer::spawn(MockAction::StatusJson(
        StatusCode::OK,
        r#"{"choices":[{"message":{"content":"ok"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#.to_string(),
    ))
    .await;
    let msg_up = MockServer::spawn(MockAction::StatusJson(
        StatusCode::OK,
        r#"{"id":"msg_1","type":"message","role":"assistant","content":[{"type":"text","text":"ok"}],"usage":{"input_tokens":1,"output_tokens":1}}"#.to_string(),
    ))
    .await;

    let chat_core = setup_test_core(&dir, &[("chat-p", &chat_up.url, ProviderProtocol::Chat)]);
    let chat_svc = ProxyService::new(chat_core);
    let chat_tok = chat_svc
        .token_manager
        .get_or_create(ToolKind::Aider)
        .unwrap();
    let (chat_url, _cb) = spawn_proxy_with_svc(chat_svc).await;
    let client = reqwest::Client::new();

    // Chat reasoning_effort passthrough
    let r1 = client
        .post(format!("{chat_url}/v1/chat/completions"))
        .header("authorization", format!("Bearer {chat_tok}"))
        .json(&serde_json::json!({
            "model": "gpt-test",
            "reasoning_effort": "high",
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::OK);

    // Chat OpenRouter reasoning object passthrough
    let r2 = client
        .post(format!("{chat_url}/v1/chat/completions"))
        .header("authorization", format!("Bearer {chat_tok}"))
        .json(&serde_json::json!({
            "model": "or-test",
            "reasoning": {"effort": "xhigh"},
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status(), StatusCode::OK);

    let chat_reqs = chat_up.requests.lock().unwrap().clone();
    assert_eq!(chat_reqs.len(), 2);
    let b1: serde_json::Value = serde_json::from_str(&chat_reqs[0].body).unwrap();
    assert_eq!(b1["reasoning_effort"], "high");
    assert!(b1.get("reasoning").is_none());
    let b2: serde_json::Value = serde_json::from_str(&chat_reqs[1].body).unwrap();
    assert_eq!(b2["reasoning"], serde_json::json!({"effort": "xhigh"}));
    assert!(b2.get("reasoning_effort").is_none());

    // Messages adaptive thinking + output_config.effort passthrough (isolated single Messages upstream)
    let msg_dir = tempfile::tempdir().unwrap();
    let msg_core = setup_test_core(
        &msg_dir,
        &[("msg-p", &msg_up.url, ProviderProtocol::Messages)],
    );
    let msg_svc = ProxyService::new(msg_core);
    let msg_tok = msg_svc
        .token_manager
        .get_or_create(ToolKind::Aider)
        .unwrap();
    let (msg_url, _cb) = spawn_proxy_with_svc(msg_svc).await;
    let r3 = client
        .post(format!("{msg_url}/v1/messages"))
        .header("x-api-key", &msg_tok)
        .header("anthropic-version", "2023-06-01")
        .json(&serde_json::json!({
            "model": "claude-custom",
            "max_tokens": 1024,
            "thinking": {"type": "adaptive", "display": "omitted"},
            "output_config": {"effort": "max"},
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r3.status(), StatusCode::OK);

    let msg_reqs = msg_up.requests.lock().unwrap().clone();
    assert_eq!(msg_reqs.len(), 1);
    let b3: serde_json::Value = serde_json::from_str(&msg_reqs[0].body).unwrap();
    assert_eq!(
        b3["thinking"],
        serde_json::json!({"type": "adaptive", "display": "omitted"})
    );
    assert_eq!(b3["output_config"], serde_json::json!({"effort": "max"}));
}

#[tokio::test]
async fn test_heterogeneous_chat_failover_alias_and_combo_do_not_rewrite_thinking_dialect() {
    let dir = tempfile::tempdir().unwrap();

    // p1 (e.g. OpenRouter-style) fails with 503; p2 (e.g. DeepSeek-style) serves 200.
    let up1 = MockServer::spawn(MockAction::StatusJson(
        StatusCode::SERVICE_UNAVAILABLE,
        r#"{"error":{"message":"unavailable"}}"#.to_string(),
    ))
    .await;
    let up2 = MockServer::spawn(MockAction::StatusJson(
        StatusCode::OK,
        r#"{"choices":[{"message":{"content":"served by p2"}}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#.to_string(),
    ))
    .await;

    let core = setup_test_core(
        &dir,
        &[
            ("p1", &up1.url, ProviderProtocol::Chat),
            ("p2", &up2.url, ProviderProtocol::Chat),
        ],
    );
    // Alias model mapping for failover route: smart-alias -> deepseek-reasoner on p2.
    let mut models = std::collections::BTreeMap::new();
    models.insert("p1".to_string(), "openrouter/r1".to_string());
    models.insert("p2".to_string(), "deepseek-reasoner".to_string());
    core.db()
        .set_routes_with_models(&["p1".to_string(), "p2".to_string()], None, "chat", &models)
        .unwrap();
    core.db()
        .set_tool_routes("aider", &["p1".to_string(), "p2".to_string()], None, "chat")
        .unwrap();
    // Save a combo profile that maps virtual model name to `deepseek-reasoner` on p2.
    let mut p2_map = std::collections::BTreeMap::new();
    p2_map.insert("alias-m".to_string(), "deepseek-reasoner".to_string());
    let mut mappings = xfade_core::models::ModelMappings::default();
    mappings.insert("p2".to_string(), p2_map);
    core.db()
        .save_model_map_profile("prof1", "boundary test", Some(&mappings))
        .unwrap();

    let svc = ProxyService::new(core);
    let tok = svc.token_manager.get_or_create(ToolKind::Aider).unwrap();
    let (url, _cb) = spawn_proxy_with_svc(svc).await;
    let client = reqwest::Client::new();

    // 1. Failover + alias: OpenRouter `reasoning` arrives verbatim at p2; no silent
    //    translation into `reasoning_effort` or `enable_thinking`.
    let r_failover = client
        .post(format!("{url}/v1/chat/completions"))
        .header("authorization", format!("Bearer {tok}"))
        .json(&serde_json::json!({
            "model": "smart-alias",
            "reasoning": {"effort": "high"},
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_failover.status(), StatusCode::OK);
    let path_hdr = r_failover
        .headers()
        .get("x-xfade-failover-path")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        path_hdr.contains("p1") && path_hdr.contains("p2"),
        "expected p1 -> p2 failover trajectory, got: {path_hdr}"
    );

    // 2. combo/<profile>:<model>: prefix is stripped while thinking dialect stays untouched.
    let r_combo = client
        .post(format!("{url}/v1/chat/completions"))
        .header("authorization", format!("Bearer {tok}"))
        .json(&serde_json::json!({
            "model": "combo/prof1:alias-m",
            "reasoning": {"effort": "low"},
            "messages": [{"role": "user", "content": "hi"}]
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(r_combo.status(), StatusCode::OK);

    let p2_reqs = up2.requests.lock().unwrap().clone();
    assert_eq!(p2_reqs.len(), 2);

    let failover_body: serde_json::Value = serde_json::from_str(&p2_reqs[0].body).unwrap();
    assert_eq!(failover_body["model"], "deepseek-reasoner");
    assert_eq!(
        failover_body["reasoning"],
        serde_json::json!({"effort": "high"})
    );
    assert!(failover_body.get("reasoning_effort").is_none());
    assert!(failover_body.get("enable_thinking").is_none());

    let combo_body: serde_json::Value = serde_json::from_str(&p2_reqs[1].body).unwrap();
    assert_eq!(combo_body["model"], "deepseek-reasoner");
    assert_eq!(
        combo_body["reasoning"],
        serde_json::json!({"effort": "low"})
    );
    assert!(combo_body.get("reasoning_effort").is_none());
    assert!(combo_body.get("enable_thinking").is_none());
}
