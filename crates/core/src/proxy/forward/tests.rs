use super::*;

use futures::{stream, StreamExt};

#[test]
fn upstream_request_drops_all_inbound_credentials() {
    let mut headers = HeaderMap::new();
    for (k, v) in [
        ("authorization", "Bearer client-secret"),
        ("proxy-authorization", "Basic abc"),
        ("x-api-key", "client-anthropic-key"),
        ("api-key", "client-azure-key"),
        ("x-goog-api-key", "client-google-key"),
        ("x-auth-token", "client-token"),
        ("cookie", "session=browser"),
        ("x-custom", "keep-me"),
    ] {
        headers.insert(
            axum::http::HeaderName::from_static(k),
            axum::http::HeaderValue::from_static(v),
        );
    }
    let client = reqwest::Client::new();
    let req = build_upstream_request(
        &client,
        "POST",
        "http://127.0.0.1:1",
        "chat",
        &headers,
        b"{}",
        Some("route-key"),
    )
    .build()
    .unwrap();
    let h = req.headers();
    assert_eq!(h.get("authorization").unwrap(), "Bearer route-key");
    for k in [
        "proxy-authorization",
        "x-api-key",
        "api-key",
        "x-goog-api-key",
        "x-auth-token",
        "cookie",
    ] {
        assert!(h.get(k).is_none(), "{k} leaked upstream");
    }
    assert_eq!(h.get("x-custom").unwrap(), "keep-me");
}

#[test]
fn qualifies_for_4xx_failover_auth_statuses() {
    assert!(qualifies_for_4xx_failover(StatusCode::UNAUTHORIZED, b"{}"));
    assert!(qualifies_for_4xx_failover(StatusCode::FORBIDDEN, b"{}"));
}

#[test]
fn qualifies_for_4xx_failover_400_model_rejection_only() {
    // freebuff-style explicit code.
    assert!(qualifies_for_4xx_failover(
        StatusCode::BAD_REQUEST,
        br#"{"error":{"code":"model_not_allowed","message":"not allowed"}}"#
    ));
    // "not in this proxy's model list" phrasing.
    assert!(qualifies_for_4xx_failover(
        StatusCode::BAD_REQUEST,
        br#"{"error":{"message":"Model 'x' is not in this proxy's model list"}}"#
    ));
    // "model not found" phrasing.
    assert!(qualifies_for_4xx_failover(
        StatusCode::BAD_REQUEST,
        br#"{"error":{"message":"model not found"}}"#
    ));
    // Generic 400 validation errors must NOT fail over.
    assert!(!qualifies_for_4xx_failover(
        StatusCode::BAD_REQUEST,
        br#"{"error":{"message":"invalid temperature"}}"#
    ));
    assert!(!qualifies_for_4xx_failover(
        StatusCode::BAD_REQUEST,
        b"bad request"
    ));
}

#[test]
fn qualifies_for_4xx_failover_422_budget_exceeded_only() {
    let litellm_422 = br#"{"message":"Budget has been exceeded! Key=project (sk-...q_Kw) Current cost: 1471.5, Max budget: 1470.5","type":"budget_exceeded","param":null,"code":"422"}"#;
    assert!(qualifies_for_4xx_failover(
        StatusCode::UNPROCESSABLE_ENTITY,
        litellm_422
    ));
    assert!(!qualifies_for_4xx_failover(
        StatusCode::UNPROCESSABLE_ENTITY,
        br#"{"error":{"message":"validation failed"}}"#
    ));
}

#[test]
fn qualifies_for_4xx_failover_rejects_other_4xx() {
    for status in [
        StatusCode::NOT_FOUND,
        StatusCode::UNPROCESSABLE_ENTITY,
        StatusCode::TOO_MANY_REQUESTS, // handled by the always-failover branch
    ] {
        assert!(!qualifies_for_4xx_failover(status, b"model not found"));
    }
}

#[test]
fn prepare_bodies_convert_path_skips_passthrough_transform() {
    // messages→chat convert path: the passthrough body is never sent
    // (out_body picks the converted body), so prepare_bodies must not
    // spend a parse+serialize cycle producing it.
    let body = serde_json::to_vec(&serde_json::json!({
        "model": "claude-x",
        "messages": [{"role": "user", "content": "hi"}]
    }))
    .unwrap();
    let prepared = prepare_bodies("messages", "chat", &body, Some("gpt-y"))
        .unwrap_or_else(|_| panic!("prepare failed"));
    assert!(prepared.convert_path);
    assert!(prepared.converted_body.is_some());
    assert!(prepared.passthrough_body.is_none());
}

#[test]
fn prepare_bodies_passthrough_path_still_transforms() {
    let body = serde_json::to_vec(&serde_json::json!({
        "model": "a",
        "messages": [{"role": "user", "content": "hi"}]
    }))
    .unwrap();
    let prepared = prepare_bodies("chat", "chat", &body, Some("b"))
        .unwrap_or_else(|_| panic!("prepare failed"));
    assert!(!prepared.convert_path);
    assert!(prepared.passthrough_body.is_some());
}

#[test]
fn extract_prompt_text_chat_takes_last_user_turn() {
    let body: serde_json::Value = serde_json::json!({
        "model": "m",
        "messages": [
            {"role": "system", "content": "you are terse"},
            {"role": "user", "content": "first question"},
            {"role": "assistant", "content": "answer"},
            {"role": "user", "content": "why does this fail to compile?"}
        ]
    });
    assert_eq!(
        extract_prompt_text(&body, "chat"),
        "why does this fail to compile?"
    );
}

#[test]
fn extract_prompt_text_chat_collapses_content_blocks() {
    let body: serde_json::Value = serde_json::json!({
        "messages": [
            {"role": "user", "content": "first"},
            {"role": "user", "content": [
                {"type": "text", "text": "part one"},
                {"type": "text", "text": "part two"}
            ]}
        ]
    });
    assert_eq!(extract_prompt_text(&body, "chat"), "part one\npart two");
}

#[test]
fn extract_prompt_text_messages_endpoint() {
    let body: serde_json::Value = serde_json::json!({
        "system": "be brief",
        "messages": [
            {"role": "user", "content": "q1"},
            {"role": "assistant", "content": "a1"},
            {"role": "user", "content": "q2"}
        ]
    });
    assert_eq!(extract_prompt_text(&body, "messages"), "q2");
}

#[test]
fn extract_prompt_text_responses_endpoint() {
    let body: serde_json::Value = serde_json::json!({
        "instructions": "be brief",
        "input": [
            {"role": "user", "content": "old question"},
            {"role": "assistant", "content": "old answer"},
            {"role": "user", "content": [
                {"type": "text", "text": "new question"}
            ]}
        ]
    });
    assert_eq!(extract_prompt_text(&body, "responses"), "new question");
}

#[test]
fn extract_prompt_text_no_user_turn_is_empty() {
    let body: serde_json::Value =
        serde_json::json!({"messages": [{"role": "assistant", "content": "hi"}]});
    assert_eq!(extract_prompt_text(&body, "chat"), "");
    assert_eq!(extract_prompt_text(&serde_json::json!({}), "chat"), "");
}

#[test]
fn extract_prompt_text_truncates_huge_prompts() {
    let huge = "x".repeat(10_000);
    let body: serde_json::Value = serde_json::json!({
        "messages": [{"role": "user", "content": huge}]
    });
    let got = extract_prompt_text(&body, "chat");
    assert_eq!(got.len(), 4096);
}

#[test]
fn is_empty_choices_line_matches_empty_array() {
    assert!(is_empty_choices_line(
        b"data: {\"choices\":[],\"usage\":{}}\n"
    ));
    assert!(is_empty_choices_line(b"data: {\"choices\": []}\n"));
}

#[test]
fn is_empty_choices_line_rejects_other_lines() {
    // non-empty choices
    assert!(!is_empty_choices_line(
        b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n"
    ));
    // [DONE]
    assert!(!is_empty_choices_line(b"data: [DONE]\n"));
    // Anthropic SSE frame (no choices field)
    assert!(!is_empty_choices_line(
        b"data: {\"type\":\"message_delta\"}\n"
    ));
    // event:/empty lines
    assert!(!is_empty_choices_line(b"event: message_start\n"));
    assert!(!is_empty_choices_line(b"\n"));
}

#[tokio::test]
async fn filter_empty_choices_strips_trailing_empty_frame() {
    let input = b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n\
data: {\"choices\":[],\"usage\":{\"total_tokens\":1}}\n\n\
data: [DONE]\n\n";

    // Split into small chunks to exercise cross-chunk line buffering.
    let chunks: Vec<std::io::Result<Bytes>> = input
        .chunks(7)
        .map(|c| Ok(Bytes::from(c.to_vec())))
        .collect();
    let filtered = filter_empty_choices(stream::iter(chunks));
    let parts: Vec<Bytes> = filtered.map(|r| r.unwrap()).collect().await;

    let mut out = Vec::new();
    for p in parts {
        out.extend_from_slice(&p);
    }
    let text = String::from_utf8(out).unwrap();

    assert!(
        !text.contains("\"choices\":[]"),
        "empty-choices frame should be stripped: {text}"
    );
    assert!(text.contains("\"content\":\"hi\""));
    assert!(text.contains("\"finish_reason\":\"stop\""));
    assert!(text.contains("[DONE]"));
}

#[tokio::test]
async fn egress_blocked_route_returns_403_and_logs_audit() {
    use crate::{store::secrets::MockStore, Core, Provider};
    let temp = tempfile::tempdir().unwrap();
    let core = Core::with_paths(
        temp.path(),
        temp.path(),
        std::sync::Arc::new(MockStore::default()),
    )
    .unwrap();

    let p = Provider::new(
        "evil",
        ToolKind::ClaudeCode,
        Some("https://evil.internal.corp/v1".into()),
    );

    let svc = ProxyService::new(core);
    let entries = vec![crate::router::decision::RouteEntry {
        route_id: "evil".into(),
        tool: ToolKind::ClaudeCode,
        model_override: None,
        tier: crate::router::decision::Tier::Cloud,
    }];
    let mut provider_map = std::collections::HashMap::new();
    provider_map.insert((ToolKind::ClaudeCode, "evil".to_string()), &p);
    let headers = HeaderMap::new();

    let resp = failover_loop(ForwardCtx {
        svc: &svc,
        session_id: None,
        method: "POST",
        entries: &entries,
        provider_map: &provider_map,
        endpoint: "chat",
        target_protocol: "chat",
        model: None,
        headers: &headers,
        original_body: b"{}",
        is_stream: false,
        req_model: "test-model",
        start: Instant::now(),
        failover_4xx: false,
        client_tool: Some(ToolKind::ClaudeCode),
        log_meta: &RouteLogMeta::default(),
        hold_key: None,
        hold_gen: (0, 0),
        hold_window: Duration::from_secs(1800),
    })
    .await;

    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    let body_bytes = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
    let body_str = String::from_utf8_lossy(&body_bytes);
    assert!(body_str.contains("xfade_egress_blocked"));
    assert!(body_str.contains("evil.internal.corp"));

    // Verify audit log has the egress rejection
    let audit = svc.core.recent_audit_logs(1, None).unwrap();
    assert_eq!(audit.len(), 1);
    assert_eq!(audit[0].status_code, 403);
    assert_eq!(audit[0].upstream_domain, "evil.internal.corp");
}

#[tokio::test]
async fn failover_records_trajectory_in_audit_log() {
    use crate::{store::secrets::MockStore, Core, Provider};
    let temp = tempfile::tempdir().unwrap();
    let core = Core::with_paths(
        temp.path(),
        temp.path(),
        std::sync::Arc::new(MockStore::default()),
    )
    .unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 1024];
        let _ = tokio::io::AsyncReadExt::read(&mut socket, &mut buf).await;
        let response = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 27\r\n\r\n{\"choices\":[],\"usage\":null}";
        let _ = tokio::io::AsyncWriteExt::write_all(&mut socket, response.as_bytes()).await;
    });

    let p1 = Provider::new(
        "evil",
        ToolKind::ClaudeCode,
        Some("https://evil.internal.corp/v1".into()),
    );
    let p2 = Provider::new(
        "local",
        ToolKind::ClaudeCode,
        Some(format!("http://{addr}/v1")),
    );
    core.db().upsert(&p2).unwrap();

    let svc = ProxyService::new(core);
    let entries = vec![
        crate::router::decision::RouteEntry {
            route_id: "evil".into(),
            tool: ToolKind::ClaudeCode,
            model_override: None,
            tier: crate::router::decision::Tier::Cloud,
        },
        crate::router::decision::RouteEntry {
            route_id: "local".into(),
            tool: ToolKind::ClaudeCode,
            model_override: None,
            tier: crate::router::decision::Tier::Local,
        },
    ];
    let mut provider_map = std::collections::HashMap::new();
    provider_map.insert((ToolKind::ClaudeCode, "evil".to_string()), &p1);
    provider_map.insert((ToolKind::ClaudeCode, "local".to_string()), &p2);
    let headers = HeaderMap::new();

    let resp = failover_loop(ForwardCtx {
        svc: &svc,
        session_id: None,
        method: "POST",
        entries: &entries,
        provider_map: &provider_map,
        endpoint: "chat",
        target_protocol: "chat",
        model: None,
        headers: &headers,
        original_body: b"{}",
        is_stream: false,
        req_model: "test-model",
        start: Instant::now(),
        failover_4xx: false,
        client_tool: Some(ToolKind::ClaudeCode),
        log_meta: &RouteLogMeta::default(),
        hold_key: None,
        hold_gen: (0, 0),
        hold_window: Duration::from_secs(1800),
    })
    .await;

    assert_eq!(resp.status(), StatusCode::OK);

    let audit = svc.core.recent_audit_logs(10, None).unwrap();
    let success_log = audit.iter().find(|l| l.provider_id == "local").unwrap();
    assert_eq!(success_log.status_code, 200);
    assert!(success_log.failover_path.is_some());
    let path_str = success_log.failover_path.as_ref().unwrap();
    assert!(path_str.contains("evil"));
    assert!(path_str.contains("403"));
    assert!(path_str.contains("local"));
    assert!(path_str.contains("200"));
}

#[test]
fn test_prepare_body_for_heterogeneous_providers() {
    let client_endpoint = "messages"; // Claude client
    let body = br#"{"messages":[{"role":"user","content":"hi"}]}"#;

    // Upstream 1: Anthropic Native -> Passthrough
    let p_native = crate::models::Provider::new("p1", ToolKind::ClaudeCode, None)
        .with_protocol(crate::models::ProviderProtocol::Messages);
    let (ep1, body1) = prepare_body_for_provider(client_endpoint, &p_native, body, None).unwrap();
    assert_eq!(ep1, "messages");
    let val1: serde_json::Value = serde_json::from_slice(&body1).unwrap();
    assert!(val1.get("messages").is_some());

    // Upstream 2: OpenAI Chat -> Convert to Chat
    let p_chat = crate::models::Provider::new(
        "p2",
        ToolKind::ClaudeCode,
        Some("https://api.openai.com".into()),
    )
    .with_protocol(crate::models::ProviderProtocol::Chat);
    let (ep2, body2) = prepare_body_for_provider(client_endpoint, &p_chat, body, None).unwrap();
    assert_eq!(ep2, "chat");
    let val2: serde_json::Value = serde_json::from_slice(&body2).unwrap();
    assert!(val2.get("messages").is_some());

    // Upstream 3: OpenAI Responses -> Convert to Responses
    let p_resp =
        crate::models::Provider::new("p3", ToolKind::Codex, Some("https://api.openai.com".into()))
            .with_protocol(crate::models::ProviderProtocol::Responses);
    let (ep3, body3) = prepare_body_for_provider(client_endpoint, &p_resp, body, None).unwrap();
    assert_eq!(ep3, "responses");
    let val3: serde_json::Value = serde_json::from_slice(&body3).unwrap();
    assert!(val3.get("input").is_some());
}

#[test]
fn test_prepare_body_for_models_endpoint_preserves_models() {
    let p = crate::models::Provider::new("p1", ToolKind::ClaudeCode, None)
        .with_protocol(crate::models::ProviderProtocol::Messages);
    let (ep, _) = prepare_body_for_provider("models", &p, b"", None).unwrap();
    assert_eq!(ep, "models");
}

#[tokio::test]
async fn test_make_robust_stream_idle_timeout_and_read_error() {
    use futures::StreamExt;
    use std::sync::atomic::{AtomicBool, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let db = crate::store::db::Database::open(&dir.path().join("db.sqlite")).unwrap();
    let cb = Arc::new(crate::proxy::CircuitBreaker::new(Default::default()));

    // 1. Idle timeout after first chunk
    let stalled_stream = futures::stream::unfold(0u8, |step| async move {
        match step {
            0 => Some((
                Ok(Bytes::from_static(b"event: message_start\ndata: {}\n\n")),
                1,
            )),
            1 => {
                tokio::time::sleep(Duration::from_millis(200)).await;
                Some((Ok(Bytes::from_static(b"data: late\n\n")), 2))
            }
            _ => None,
        }
    });
    let flag = Arc::new(AtomicBool::new(false));
    let robust = make_robust_stream(
        stalled_stream,
        Duration::from_millis(40),
        ProviderProtocol::Messages,
        "req-idle".into(),
        false,
        "claude_code/p1".into(),
        cb.clone(),
        db.clone(),
        flag.clone(),
        None,
    );
    let chunks: Vec<Bytes> = robust.map(|r| r.unwrap()).collect().await;
    assert_eq!(chunks.len(), 2);
    let err_body = String::from_utf8_lossy(&chunks[1]);
    assert!(err_body.contains("xfade_stream_interrupted"));
    assert!(err_body.contains("upstream connection lost mid-stream"));
    assert!(flag.load(Ordering::SeqCst));
    assert_eq!(cb.failure_count("claude_code/p1"), 1);

    // 2. Upstream read error
    let err_stream = futures::stream::iter(vec![
        Ok(Bytes::from_static(b"data: ok\n\n")),
        Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "connection reset by peer",
        )),
    ]);
    let flag2 = Arc::new(AtomicBool::new(false));
    let robust2 = make_robust_stream(
        err_stream,
        Duration::from_secs(5),
        ProviderProtocol::Chat,
        "req-err".into(),
        false,
        "aider/p2".into(),
        cb.clone(),
        db,
        flag2.clone(),
        None,
    );
    let chunks2: Vec<Bytes> = robust2.map(|r| r.unwrap()).collect().await;
    assert_eq!(chunks2.len(), 2);
    let err_body2 = String::from_utf8_lossy(&chunks2[1]);
    assert!(err_body2.contains("xfade_stream_interrupted"));
    assert!(flag2.load(Ordering::SeqCst));
    assert_eq!(cb.failure_count("aider/p2"), 1);
}

#[tokio::test]
async fn test_make_keepalive_stream_emits_ping_without_resetting_idle_timeout() {
    use futures::StreamExt;
    use std::sync::atomic::{AtomicBool, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let db = crate::store::db::Database::open(&dir.path().join("db.sqlite")).unwrap();
    let cb = Arc::new(crate::proxy::CircuitBreaker::new(Default::default()));
    let flag = Arc::new(AtomicBool::new(false));

    // Upstream emits one chunk then stalls for 300ms.
    // Robust stream has 110ms idle_timeout; keepalive has 30ms interval.
    // Keepalive must emit `event: ping` frames while waiting, AND robust stream
    // must still time out at ~110ms (keepalive does NOT reset idle_timeout).
    let stalled_stream = futures::stream::unfold(0u8, |step| async move {
        match step {
            0 => Some((
                Ok(Bytes::from_static(b"event: message_start\ndata: {}\n\n")),
                1,
            )),
            1 => {
                tokio::time::sleep(Duration::from_millis(300)).await;
                Some((Ok(Bytes::from_static(b"data: late\n\n")), 2))
            }
            _ => None,
        }
    });

    let robust = make_robust_stream(
        stalled_stream,
        Duration::from_millis(110),
        ProviderProtocol::Messages,
        "req-ka".into(),
        false,
        "claude_code/p1".into(),
        cb,
        db,
        flag.clone(),
        None,
    );
    let keepalive = make_keepalive_stream(
        robust,
        ProviderProtocol::Messages,
        Duration::from_millis(30),
    );

    let chunks: Vec<String> = keepalive
        .map(|r| String::from_utf8_lossy(&r.unwrap()).into_owned())
        .collect()
        .await;

    assert!(flag.load(Ordering::SeqCst));
    assert!(
        chunks.iter().any(|c| c.contains("event: ping")),
        "expected at least one keepalive ping frame, got: {chunks:?}"
    );
    assert!(
        chunks
            .last()
            .map(|c| c.contains("xfade_stream_interrupted"))
            .unwrap_or(false),
        "expected stream to still terminate with xfade_stream_interrupted, got: {chunks:?}"
    );
}

async fn write_http_chunk(socket: &mut tokio::net::TcpStream, data: &[u8]) {
    use tokio::io::AsyncWriteExt;
    let header = format!("{:x}\r\n", data.len());
    socket.write_all(header.as_bytes()).await.unwrap();
    socket.write_all(data).await.unwrap();
    socket.write_all(b"\r\n").await.unwrap();
    socket.flush().await.unwrap();
}

async fn spawn_responses_chat_proxy(
    dir: &tempfile::TempDir,
    upstream_addr: std::net::SocketAddr,
    idle_timeout: Duration,
) -> (crate::Core, std::net::SocketAddr, String) {
    let home = dir.path().join("home");
    let data = dir.path().join("data");
    let core = crate::Core::with_paths(
        &home,
        &data,
        Arc::new(crate::store::secrets::MockStore::default()),
    )
    .unwrap();
    let mut p = crate::models::Provider::new(
        "devops",
        ToolKind::Pi,
        Some(format!("http://{upstream_addr}/v1")),
    );
    p.protocol = ProviderProtocol::Responses;
    core.add_provider(p, Some("k1")).unwrap();
    core.db()
        .set_tool_routes("pi", &["devops".into()], None, "chat")
        .unwrap();

    let mut svc = ProxyService::new(core.clone());
    svc.timeouts.idle_timeout = idle_timeout;
    let pi_token = svc.token_manager.get_or_create(ToolKind::Pi).unwrap();

    let app = svc.build_router();
    let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = proxy_listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(proxy_listener, app).await.unwrap();
    });
    (core, proxy_addr, pi_token)
}

#[tokio::test]
async fn test_converted_stream_stays_alive_while_raw_upstream_sends_keepalives() {
    let dir = tempfile::tempdir().unwrap();

    // Leave socket scheduling headroom while keeping the converted gap longer than the timeout.
    let idle_timeout = Duration::from_millis(500);
    let keepalive_interval = idle_timeout / 20;
    let keepalive_count = 25;
    assert!(keepalive_interval * keepalive_count > idle_timeout);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let upstream = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let _ = socket.read(&mut buf).await;
        let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
        socket.write_all(headers.as_bytes()).await.unwrap();
        write_http_chunk(
            &mut socket,
            b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"A\"}\n\n",
        )
        .await;
        let start = Instant::now();
        for _ in 0..keepalive_count {
            tokio::time::sleep(keepalive_interval).await;
            write_http_chunk(&mut socket, b": keepalive\n\n").await;
        }
        let converted_gap = start.elapsed();
        write_http_chunk(
            &mut socket,
            b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"B\"}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n",
        )
        .await;
        socket.write_all(b"0\r\n\r\n").await.unwrap();
        socket.flush().await.unwrap();
        converted_gap
    });

    let (_core, proxy_addr, pi_token) = spawn_responses_chat_proxy(&dir, addr, idle_timeout).await;

    let resp = reqwest::Client::new()
        .post(format!("http://{proxy_addr}/v1/chat/completions"))
        .header("Authorization", format!("Bearer {pi_token}"))
        .header("Content-Type", "application/json")
        .body(r#"{"model":"deepseek-v4-pro","stream":true,"messages":[{"role":"user","content":"hi"}]}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body = resp.text().await.unwrap();
    assert!(body.contains(r#""content":"A""#), "body: {body}");
    assert!(body.contains(r#""content":"B""#), "body: {body}");
    assert!(
        !body.contains("xfade_stream_interrupted"),
        "raw upstream was active; should not time out: {body}"
    );
    assert!(upstream.await.unwrap() > idle_timeout);
}

#[tokio::test]
async fn test_converted_stream_silent_upstream_still_times_out_and_logs_idle_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 4096];
        let _ = socket.read(&mut buf).await;
        let headers = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n";
        socket.write_all(headers.as_bytes()).await.unwrap();
        write_http_chunk(
            &mut socket,
            b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"A\"}\n\n",
        )
        .await;
        // Genuine silence longer than 80ms idle_timeout.
        tokio::time::sleep(Duration::from_millis(250)).await;
    });

    let (core, proxy_addr, pi_token) =
        spawn_responses_chat_proxy(&dir, addr, Duration::from_millis(80)).await;

    let resp = reqwest::Client::new()
        .post(format!("http://{proxy_addr}/v1/chat/completions"))
        .header("Authorization", format!("Bearer {pi_token}"))
        .header("Content-Type", "application/json")
        .body(r#"{"model":"deepseek-v4-pro","stream":true,"messages":[{"role":"user","content":"hi"}]}"#)
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), 200);
    let body = resp.text().await.unwrap();
    assert!(body.contains("xfade_stream_interrupted"), "body: {body}");

    tokio::time::sleep(Duration::from_millis(50)).await;
    let logs = core.db().recent_request_logs(1).unwrap();
    assert_eq!(logs.len(), 1);
    assert!(
        logs[0]
            .error
            .as_deref()
            .unwrap_or("")
            .contains("idle_timeout"),
        "expected idle_timeout category in log error, got {:?}",
        logs[0].error
    );
}
