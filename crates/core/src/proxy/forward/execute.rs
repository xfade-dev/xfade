use super::*;

/// Handle successful non-streaming response from verified pre-commit bytes.
#[allow(clippy::too_many_arguments)]
pub(super) async fn handle_success_non_streaming(
    svc: &ProxyService,
    session_id: Option<&str>,
    route_id: &str,
    tool: &str,
    status: StatusCode,
    bytes: Bytes,
    endpoint: &str,
    model: Option<String>,
    start: Instant,
    inbound_proto: ProviderProtocol,
    outbound_proto: ProviderProtocol,
    req_model: String,
    failover_path: Option<&str>,
    log_meta: &RouteLogMeta,
) -> Response {
    let duration_ms = start.elapsed().as_millis() as i64;
    let usage = Usage::from_json(&bytes);

    let out_bytes = if inbound_proto != outbound_proto {
        // Step 1: Outbound -> Canonical Chat IR
        let chat_res: crate::error::Result<Bytes> = match outbound_proto {
            ProviderProtocol::Chat => Ok(bytes),
            ProviderProtocol::Messages => {
                crate::proxy::convert::response_anthropic_to_chat(&bytes, &req_model)
            }
            ProviderProtocol::Responses => {
                crate::proxy::convert::response_responses_to_chat(&bytes, &req_model)
            }
            ProviderProtocol::Gemini => {
                crate::proxy::convert::response_gemini_to_chat(&bytes, &req_model)
            }
        };

        // Step 2: Canonical Chat IR -> Inbound
        let final_res: crate::error::Result<Bytes> = match chat_res {
            Ok(chat_bytes) => match inbound_proto {
                ProviderProtocol::Chat => Ok(chat_bytes),
                ProviderProtocol::Messages => {
                    crate::proxy::convert::response_openai_to_anthropic(&chat_bytes, &req_model)
                }
                ProviderProtocol::Responses => {
                    crate::proxy::convert::response_chat_to_responses(&chat_bytes, &req_model)
                }
                ProviderProtocol::Gemini => {
                    crate::proxy::convert::response_chat_to_gemini(&chat_bytes, &req_model)
                }
            },
            Err(e) => Err(e),
        };

        match final_res {
            Ok(converted_bytes) => converted_bytes,
            Err(e) => {
                log_request_full(
                    svc,
                    session_id,
                    endpoint,
                    &model,
                    route_id,
                    tool,
                    status.as_u16() as i64,
                    Usage::default(),
                    duration_ms,
                    Some(format!("convert response: {e}")),
                    None,
                    failover_path,
                    Some(log_meta),
                );
                return Response::builder()
                    .status(StatusCode::BAD_GATEWAY)
                    .body(format!("convert response: {e}").into())
                    .unwrap();
            }
        }
    } else {
        bytes
    };

    log_request_full(
        svc,
        session_id,
        endpoint,
        &model,
        route_id,
        tool,
        status.as_u16() as i64,
        usage,
        duration_ms,
        None,
        None,
        failover_path,
        Some(log_meta),
    );
    let mut builder = Response::builder()
        .status(status)
        .header(axum::http::header::CONTENT_TYPE, "application/json");
    if let Some(hv) = failover_path.and_then(super::failover_header_value) {
        builder = builder.header(
            axum::http::header::HeaderName::from_static("x-xfade-failover-path"),
            hv,
        );
    }
    builder.body(Body::from(out_bytes)).unwrap()
}

/// Whether a 4xx response is a *transient* or *provider-scoped* upstream
/// problem worth failing over on — deliberately narrow, so a bad request from
/// the client (400 validation, 404, generic 422…) is still returned immediately
/// instead of being retried against every fallback with the same broken payload.
///
/// Qualifying:
/// - 401 / 403: a key/permission problem that may be specific to one
///   upstream (e.g. "No active credentials for provider").
/// - 400 only when it looks like a model-rejection from the gateway
///   (`model_not_allowed` / "model … not in/not allowed/not found"), which
///   is exactly the heterogeneous-upstream case `--route-model` addresses.
/// - 422 only for `budget_exceeded` (e.g. LiteLLM exhausted key budget),
///   which is specific to that upstream key rather than the request payload.
pub(super) fn qualifies_for_4xx_failover(status: StatusCode, body: &[u8]) -> bool {
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => true,
        StatusCode::BAD_REQUEST => {
            let text = String::from_utf8_lossy(body).to_ascii_lowercase();
            text.contains("model_not_allowed")
                || (text.contains("model")
                    && (text.contains("not allowed")
                        || text.contains("not in")
                        || text.contains("not found")))
        }
        StatusCode::UNPROCESSABLE_ENTITY => {
            let text = String::from_utf8_lossy(body).to_ascii_lowercase();
            text.contains("budget_exceeded")
        }
        _ => false,
    }
}

/// Handle an upstream error response. Returns `(response, should_continue)`:
/// `should_continue` is true when the failover loop should try the next
/// route (429/5xx always; a qualifying 4xx only when `failover_4xx` is on).
/// A continuing route is also recorded as a circuit-breaker failure; a
/// passthrough 4xx is not.
#[allow(clippy::too_many_arguments)]
pub(super) async fn handle_upstream_error(
    svc: &ProxyService,
    session_id: Option<&str>,
    route_id: &str,
    tool: &str,
    resp: reqwest::Response,
    endpoint: &str,
    model: &Option<String>,
    start: Instant,
    failover_4xx: bool,
) -> (Response, bool) {
    let status = resp.status();
    let bytes = resp.bytes().await.unwrap_or_default();
    let duration_ms = start.elapsed().as_millis() as i64;
    let usage = Usage::from_json(&bytes);
    log_request(
        svc,
        session_id,
        endpoint,
        model,
        route_id,
        tool,
        status.as_u16() as i64,
        usage,
        duration_ms,
        None,
    );

    let should_continue = status == StatusCode::TOO_MANY_REQUESTS
        || status.is_server_error()
        || (failover_4xx && qualifies_for_4xx_failover(status, &bytes));

    if should_continue && status != StatusCode::FORBIDDEN {
        svc.record_failure(&format!("{tool}/{route_id}"));
    }

    let response = Response::builder()
        .status(status)
        .body(Body::from(bytes))
        .unwrap();
    (response, should_continue)
}

/// Fold a pipeline-level failure (no routes, bad conversion, all routes
/// exhausted) into the session so it doesn't stay "running" forever.
pub(super) fn session_failed(svc: &ProxyService, session_id: Option<&str>) {
    if let Some(sid) = session_id {
        let sid = sid.to_string();
        svc.core.db().write_behind(move |db| {
            crate::sessions::record_outcome(db, Some(&sid), "", "", None, 0, 0, 0, 0, false);
        });
    }
}

pub(super) type BodiesCache =
    std::collections::HashMap<(ProviderProtocol, Option<String>), (&'static str, Vec<u8>)>;

/// RAII guard for a circuit-breaker probe reservation.
///
/// `CircuitBreaker::allow_request` is a *stateful* admission gate: in `Open`
/// (cooldown elapsed) or `HalfOpen` it claims the single `probe_in_flight`
/// slot. If the request is then skipped (missing provider, missing base URL,
/// client disconnect) without an explicit `record_success` / `record_failure`
/// / `release_probe`, the slot leaks and the route is permanently rejected
/// with `503 no usable provider`. The guard returns the slot on every early
/// `continue` / `return` / future-drop path; call `disarm()` right before the
/// explicit release points that already free the slot.
pub(super) struct ProbeGuard<'a> {
    cb: &'a CircuitBreaker,
    provider_id: &'a str,
    armed: bool,
}

impl<'a> ProbeGuard<'a> {
    fn new(cb: &'a CircuitBreaker, provider_id: &'a str) -> Self {
        Self {
            cb,
            provider_id,
            armed: true,
        }
    }

    /// The caller has already released the probe slot (via `record_success`,
    /// `record_failure`, or `release_probe`); don't release it again on drop.
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ProbeGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.cb.release_probe(self.provider_id);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_unavailable_503_response(
    svc: &ProxyService,
    session_id: Option<&str>,
    endpoint: &str,
    model: &Option<String>,
    client_tool: Option<ToolKind>,
    cb_keys: &[String],
    start: Instant,
    log_meta: Option<&RouteLogMeta>,
) -> Response {
    let all_circuit_blocked = !cb_keys.is_empty()
        && cb_keys.iter().all(|k| {
            matches!(
                svc.circuit_breaker.state(k),
                crate::proxy::CircuitState::Open | crate::proxy::CircuitState::HalfOpen
            )
        });
    let min_cooldown = if all_circuit_blocked {
        cb_keys
            .iter()
            .filter_map(|k| svc.circuit_breaker.remaining_cooldown_secs(k))
            .filter(|&s| s > 0)
            .min()
    } else {
        None
    };
    let tool_str = client_tool.map(|t| t.as_str()).unwrap_or("-");
    let duration_ms = start.elapsed().as_millis() as i64;
    let (reason, body, retry_after) = match min_cooldown {
        Some(secs) => {
            let msg = format!("all providers cooling down (retry in {secs}s)");
            let body = serde_json::json!({
                "error": {
                    "code": "circuit_open",
                    "message": msg,
                    "retry_after": secs,
                }
            })
            .to_string();
            ("circuit_open", body, Some(secs))
        }
        None => {
            let body = serde_json::json!({
                "error": {
                    "code": "no_usable_provider",
                    "message": "no usable provider",
                }
            })
            .to_string();
            ("no_usable_provider", body, None)
        }
    };
    // Insert directly into request_logs without calling sessions::record_outcome,
    // because the caller already invoked session_failed() and must not record
    // a synthetic "-" provider/tool on the session.
    let request_log = RequestLog {
        ts: now_rfc3339(),
        endpoint: endpoint.to_string(),
        model: model.clone(),
        provider_id: "-".to_string(),
        tool: tool_str.to_string(),
        status: StatusCode::SERVICE_UNAVAILABLE.as_u16() as i64,
        prompt_tokens: 0,
        completion_tokens: 0,
        cached_prompt_tokens: 0,
        cache_write_tokens: 0,
        duration_ms,
        error: Some(reason.to_string()),
        session_id: session_id.map(|s| s.to_string()),
        cost_usd_micros: 0,
        route_match_status: log_meta
            .and_then(|m| m.route_match_status)
            .map(str::to_string),
        matched_tier: log_meta.and_then(|m| m.matched_tier.clone()),
        match_layer: log_meta.and_then(|m| m.match_layer.clone()),
    };
    svc.core.db().write_behind(move |db| {
        let _ = db.insert_request_log(&request_log);
    });
    let mut builder = Response::builder()
        .status(StatusCode::SERVICE_UNAVAILABLE)
        .header(axum::http::header::CONTENT_TYPE, "application/json");
    if let Some(secs) = retry_after {
        builder = builder.header(axum::http::header::RETRY_AFTER, secs.to_string());
    }
    builder.body(body.into()).unwrap()
}

pub(super) enum PreCommitOutcome<S> {
    Committed {
        buffered_chunks: Vec<Bytes>,
        has_tool_call: bool,
        raw_stream: S,
    },
    Failed(String),
}

pub(super) async fn run_streaming_pre_commit(
    resp: reqwest::Response,
    protocol: ProviderProtocol,
    ttft_deadline: tokio::time::Instant,
) -> PreCommitOutcome<impl futures::Stream<Item = Result<Bytes, reqwest::Error>> + Send + 'static> {
    const MAX_PRE_COMMIT_BUFFER_BYTES: usize = 2 * 1024 * 1024; // 2MB
    let mut raw_stream = resp.bytes_stream();
    let mut buffered_chunks: Vec<Bytes> = Vec::new();
    let mut buffered_bytes: usize = 0;
    let mut accumulated_buf: Vec<u8> = Vec::new();

    loop {
        let now = tokio::time::Instant::now();
        if now >= ttft_deadline {
            return PreCommitOutcome::Failed("ttft_timeout".to_string());
        }
        let remaining = ttft_deadline - now;
        match tokio::time::timeout(remaining, raw_stream.next()).await {
            Ok(Some(Ok(chunk))) => {
                buffered_bytes += chunk.len();
                if buffered_bytes > MAX_PRE_COMMIT_BUFFER_BYTES {
                    return PreCommitOutcome::Failed("pre_commit_buffer_overflow".to_string());
                }
                accumulated_buf.extend_from_slice(&chunk);
                match robustness::SemanticDetector::inspect_chunk(&accumulated_buf, protocol) {
                    robustness::CommitDecision::Error(e) => {
                        return PreCommitOutcome::Failed(format!("upstream_stream_error: {e}"));
                    }
                    robustness::CommitDecision::Commit { has_tool_call } => {
                        buffered_chunks.push(chunk);
                        return PreCommitOutcome::Committed {
                            buffered_chunks,
                            has_tool_call,
                            raw_stream,
                        };
                    }
                    robustness::CommitDecision::Buffering => {
                        buffered_chunks.push(chunk);
                    }
                }
            }
            Ok(Some(Err(e))) => {
                return PreCommitOutcome::Failed(format!("upstream_read_error: {e}"));
            }
            Ok(None) => {
                return PreCommitOutcome::Failed("stream_ended_before_commit".to_string());
            }
            Err(_timeout) => {
                return PreCommitOutcome::Failed("ttft_timeout".to_string());
            }
        }
    }
}

/// Releases the session `ContextHold` entry when a route attempt fails or exits early.
pub(super) struct HoldFailureGuard<'a> {
    hold: &'a Mutex<crate::router::execution::ContextHold>,
    key: Option<&'a (String, String, String)>,
    provider_id: &'a str,
    armed: bool,
}

impl Drop for HoldFailureGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            if let Some(hk) = self.key {
                self.hold
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .release(hk, self.provider_id);
            }
        }
    }
}

pub(super) struct ForwardCtx<'a> {
    pub(super) svc: &'a ProxyService,
    pub(super) session_id: Option<&'a str>,
    pub(super) method: &'a str,
    pub(super) entries: &'a [crate::router::decision::RouteEntry],
    pub(super) provider_map:
        &'a std::collections::HashMap<(ToolKind, String), &'a crate::models::Provider>,
    pub(super) endpoint: &'a str,
    pub(super) target_protocol: &'a str,
    pub(super) model: Option<String>,
    pub(super) headers: &'a HeaderMap,
    pub(super) original_body: &'a [u8],
    pub(super) is_stream: bool,
    pub(super) req_model: &'a str,
    pub(super) start: Instant,
    pub(super) failover_4xx: bool,
    pub(super) client_tool: Option<ToolKind>,
    pub(super) log_meta: &'a RouteLogMeta,
    pub(super) hold_key: Option<&'a (String, String, String)>,
    pub(super) hold_gen: (i64, u64),
    pub(super) hold_window: Duration,
}

/// Execute the failover loop: try each route in order, skipping open circuits.
/// Returns the final response (success or last error).
pub(super) async fn failover_loop(ctx: ForwardCtx<'_>) -> Response {
    let ForwardCtx {
        svc,
        session_id,
        method,
        entries,
        provider_map,
        endpoint,
        target_protocol: _target_protocol,
        model,
        headers,
        original_body,
        is_stream,
        req_model,
        start,
        failover_4xx,
        client_tool,
        log_meta,
        hold_key,
        hold_gen,
        hold_window,
    } = ctx;
    let inbound_proto = endpoint_to_inbound_protocol(endpoint);
    let mut last_err: Option<(StatusCode, String, Option<axum::http::HeaderValue>)> = None;
    let mut failover_trajectory: Vec<serde_json::Value> = Vec::new();
    // Per-route body preparation is memoized by (protocol, model_override): adjacent
    // entries sharing protocol and override do not re-run full conversion.
    let mut bodies_cache: BodiesCache = std::collections::HashMap::new();

    'routes: for entry in entries {
        let route_id = entry.route_id.as_str();
        let mut hold_guard = HoldFailureGuard {
            hold: &svc.context_hold,
            key: hold_key,
            provider_id: route_id,
            armed: true,
        };
        let cb_key = crate::proxy::circuit_key(entry.tool, route_id);
        if !svc.circuit_breaker.allow_request(&cb_key) {
            continue;
        }

        // Hold the probe reservation (if any) until an explicit outcome records
        // or the request is skipped/dropped, so a HalfOpen probe slot can never
        // leak and permanently reject the route with `503 no usable provider`.
        let mut probe_guard = ProbeGuard::new(svc.circuit_breaker.as_ref(), &cb_key);

        let provider = match provider_map.get(&(entry.tool, route_id.to_string())) {
            Some(p) => *p,
            None => continue,
        };

        let effective_provider;
        let provider = if provider.protocol == ProviderProtocol::Chat {
            if _target_protocol == "messages" || _target_protocol == "anthropic" {
                effective_provider = (*provider)
                    .clone()
                    .with_protocol(ProviderProtocol::Messages);
                &effective_provider
            } else if _target_protocol == "responses" || _target_protocol == "codex" {
                effective_provider = (*provider)
                    .clone()
                    .with_protocol(ProviderProtocol::Responses);
                &effective_provider
            } else {
                provider
            }
        } else {
            provider
        };

        let base_url = match &provider.base_url {
            Some(u) => u.clone(),
            None => continue,
        };

        if !matches!(svc.core.is_domain_allowed(&base_url), Ok(true)) {
            let duration_ms = start.elapsed().as_millis() as i64;
            let target_domain = extract_domain(&base_url);
            let err_msg = format!("outbound domain '{target_domain}' blocked by egress policy");
            failover_trajectory.push(serde_json::json!({
                "provider": route_id,
                "status": 403,
                "error": "xfade_egress_blocked"
            }));
            log_request_full(
                svc,
                session_id,
                endpoint,
                &model,
                route_id,
                provider.tool.as_str(),
                403,
                Usage::default(),
                duration_ms,
                Some(err_msg.clone()),
                Some(&target_domain),
                None,
                Some(log_meta),
            );
            probe_guard.disarm();
            svc.record_failure(&cb_key);
            last_err = Some((
                StatusCode::FORBIDDEN,
                format!("{{\"error\":\"xfade_egress_blocked\",\"domain\":\"{target_domain}\"}}"),
                None,
            ));
            continue;
        }

        let auth_key = if provider.is_official() {
            None
        } else {
            svc.resolve_secret(&provider.key_ref)
        };

        // Per-route body preparation: each entry may carry its own protocol and model
        // override (Smart Fader per-tier models). Bodies are cached per (protocol, override).
        let cache_key = (provider.protocol, entry.model_override.clone());
        let (upstream_endpoint, sending_body_ref) = match bodies_cache.get(&cache_key) {
            Some((ep, b)) => (*ep, b.as_slice()),
            None => {
                let prepared = match prepare_body_for_provider(
                    endpoint,
                    provider,
                    original_body,
                    entry.model_override.as_deref(),
                ) {
                    Ok(r) => r,
                    Err(resp) => {
                        session_failed(svc, session_id);
                        return *resp;
                    }
                };
                let (cached_ep, cached_b) = bodies_cache.entry(cache_key).or_insert(prepared);
                (*cached_ep, cached_b.as_slice())
            }
        };

        // When target endpoint is Anthropic (/v1/messages) or target protocol is Anthropic,
        // sanitize null tool_use/tool_result extra fields, then gate prompt caching by
        // resolved upstream model vendor (inject only for Anthropic; strip otherwise).
        let is_anthropic_target = upstream_endpoint == "messages"
            || upstream_endpoint == "/v1/messages"
            || provider.protocol == ProviderProtocol::Messages;

        let mut injected_body_vec: Option<Vec<u8>> = None;
        if is_anthropic_target {
            if let Ok(mut json_val) = serde_json::from_slice::<serde_json::Value>(sending_body_ref)
            {
                let stripped =
                    crate::proxy::extra_fields_rectifier::strip_null_extras(&mut json_val);
                if stripped > 0 {
                    eprintln!(
                        "[xfade-proxy] sanitized {stripped} null extra field(s) for tool_use"
                    );
                }
                let effective_model = entry
                    .model_override
                    .as_deref()
                    .or(model.as_deref())
                    .or_else(|| json_val.get("model").and_then(|v| v.as_str()));
                let vendor = effective_model.and_then(crate::model_alias::model_vendor);
                let cache_changed = if crate::proxy::cache_injector::needs_cache_injection(vendor) {
                    let report =
                        crate::proxy::cache_injector::inject_cache_control(&mut json_val, 4);
                    report.injected_breakpoints > 0
                } else {
                    crate::proxy::cache_injector::strip_cache_control(&mut json_val) > 0
                };
                if cache_changed || stripped > 0 {
                    if let Ok(bytes) = serde_json::to_vec(&json_val) {
                        injected_body_vec = Some(bytes);
                    }
                }
            }
        }
        let sending_body: &[u8] = injected_body_vec.as_deref().unwrap_or(sending_body_ref);

        let gemini_ep;
        let forward_endpoint = if upstream_endpoint == "gemini" {
            let target_model = entry
                .model_override
                .as_deref()
                .or(model.as_deref())
                .unwrap_or("gemini-4-hydrogen");
            let action = if is_stream {
                "streamGenerateContent?alt=sse"
            } else {
                "generateContent"
            };
            gemini_ep = format!("/v1beta/models/{target_model}:{action}");
            gemini_ep.as_str()
        } else {
            upstream_endpoint
        };

        let single_route = entries.len() == 1;
        let mut retried_stream_end = false;
        let mut retried_transport = false;
        'attempt: loop {
            let ttft_deadline = tokio::time::Instant::now() + svc.timeouts.ttft_timeout;
            let time_for_headers =
                ttft_deadline.saturating_duration_since(tokio::time::Instant::now());

            let mut resp = match tokio::time::timeout(
                time_for_headers,
                try_forward(
                    &svc.client,
                    method,
                    &base_url,
                    forward_endpoint,
                    headers,
                    sending_body,
                    auth_key.as_deref(),
                ),
            )
            .await
            {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => {
                    if single_route && !retried_transport {
                        retried_transport = true;
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        continue 'attempt;
                    }
                    let duration_ms = start.elapsed().as_millis() as i64;
                    failover_trajectory.push(serde_json::json!({
                        "provider": route_id,
                        "status": 502,
                        "error": &e
                    }));
                    log_request(
                        svc,
                        session_id,
                        endpoint,
                        &model,
                        route_id,
                        provider.tool.as_str(),
                        0,
                        Usage::default(),
                        duration_ms,
                        Some(e.clone()),
                    );
                    probe_guard.disarm();
                    svc.record_failure(&cb_key);
                    last_err = Some((StatusCode::BAD_GATEWAY, e, None));
                    continue 'routes;
                }
                Err(_timeout) => {
                    let duration_ms = start.elapsed().as_millis() as i64;
                    failover_trajectory.push(serde_json::json!({
                        "provider": route_id,
                        "status": 504,
                        "error": "ttft_timeout"
                    }));
                    log_request(
                        svc,
                        session_id,
                        endpoint,
                        &model,
                        route_id,
                        provider.tool.as_str(),
                        0,
                        Usage::default(),
                        duration_ms,
                        Some("ttft_timeout".to_string()),
                    );
                    probe_guard.disarm();
                    svc.record_failure(&cb_key);
                    last_err = Some((
                        StatusCode::GATEWAY_TIMEOUT,
                        "ttft_timeout".to_string(),
                        None,
                    ));
                    continue 'routes;
                }
            };

            // Intra-upstream retry on 429/503 if Retry-After <= 2s (and bounded by remaining TTFT deadline)
            if resp.status() == StatusCode::TOO_MANY_REQUESTS
                || resp.status() == StatusCode::SERVICE_UNAVAILABLE
            {
                if let Some(delay) = robustness::parse_retry_after(resp.headers()) {
                    let now = tokio::time::Instant::now();
                    if delay <= Duration::from_secs(2) && now + delay < ttft_deadline {
                        tokio::time::sleep(delay).await;
                        let remaining =
                            ttft_deadline.saturating_duration_since(tokio::time::Instant::now());
                        if let Ok(Ok(retry_resp)) = tokio::time::timeout(
                            remaining,
                            try_forward(
                                &svc.client,
                                method,
                                &base_url,
                                forward_endpoint,
                                headers,
                                sending_body,
                                auth_key.as_deref(),
                            ),
                        )
                        .await
                        {
                            resp = retry_resp;
                        }
                    }
                }
            }

            // If response is 400 Bad Request, attempt self-healing parameter rectification
            if resp.status() == StatusCode::BAD_REQUEST {
                let err_bytes = resp.bytes().await.unwrap_or_default();
                let err_body = String::from_utf8_lossy(&err_bytes);
                let mut rectified_bytes = None;
                if let Ok(mut body_json) = serde_json::from_slice::<serde_json::Value>(sending_body)
                {
                    if crate::proxy::thinking_rectifier::rectify_thinking_error(
                        &mut body_json,
                        400,
                        &err_body,
                    ) || crate::proxy::extra_fields_rectifier::rectify_extra_fields_error(
                        &mut body_json,
                        400,
                        &err_body,
                    ) {
                        if let Ok(new_bytes) = serde_json::to_vec(&body_json) {
                            rectified_bytes = Some(new_bytes);
                        }
                    }
                }

                if let Some(new_body) = rectified_bytes {
                    // Immediately retry on current provider (bounded by remaining TTFT deadline).
                    let remaining =
                        ttft_deadline.saturating_duration_since(tokio::time::Instant::now());
                    match tokio::time::timeout(
                        remaining,
                        try_forward(
                            &svc.client,
                            method,
                            &base_url,
                            forward_endpoint,
                            headers,
                            &new_body,
                            auth_key.as_deref(),
                        ),
                    )
                    .await
                    {
                        Ok(Ok(retry_resp)) => {
                            resp = retry_resp;
                        }
                        Ok(Err(e)) => {
                            let duration_ms = start.elapsed().as_millis() as i64;
                            failover_trajectory.push(serde_json::json!({
                                "provider": route_id,
                                "status": 502,
                                "error": &e
                            }));
                            log_request(
                                svc,
                                session_id,
                                endpoint,
                                &model,
                                route_id,
                                provider.tool.as_str(),
                                0,
                                Usage::default(),
                                duration_ms,
                                Some(e.clone()),
                            );
                            probe_guard.disarm();
                            svc.record_failure(&cb_key);
                            last_err = Some((StatusCode::BAD_GATEWAY, e, None));
                            continue 'routes;
                        }
                        Err(_timeout) => {
                            let duration_ms = start.elapsed().as_millis() as i64;
                            failover_trajectory.push(serde_json::json!({
                                "provider": route_id,
                                "status": 504,
                                "error": "ttft_timeout"
                            }));
                            log_request(
                                svc,
                                session_id,
                                endpoint,
                                &model,
                                route_id,
                                provider.tool.as_str(),
                                0,
                                Usage::default(),
                                duration_ms,
                                Some("ttft_timeout".to_string()),
                            );
                            probe_guard.disarm();
                            svc.record_failure(&cb_key);
                            last_err = Some((
                                StatusCode::GATEWAY_TIMEOUT,
                                "ttft_timeout".to_string(),
                                None,
                            ));
                            continue 'routes;
                        }
                    }
                } else {
                    // Not rectified: handle this 400 error.
                    let duration_ms = start.elapsed().as_millis() as i64;
                    let usage = Usage::from_json(&err_bytes);
                    log_request(
                        svc,
                        session_id,
                        endpoint,
                        &model,
                        route_id,
                        provider.tool.as_str(),
                        400,
                        usage,
                        duration_ms,
                        None,
                    );
                    let should_continue = failover_4xx
                        && qualifies_for_4xx_failover(StatusCode::BAD_REQUEST, &err_bytes);
                    if should_continue {
                        failover_trajectory.push(serde_json::json!({
                            "provider": route_id,
                            "status": 400,
                            "error": "model_rejection"
                        }));
                        probe_guard.disarm();
                        svc.record_failure(&cb_key);
                        let transcoded = crate::proxy::convert::transcode_error_body(
                            &err_bytes,
                            provider.protocol,
                            inbound_proto,
                        );
                        let text = String::from_utf8_lossy(&transcoded).to_string();
                        last_err = Some((StatusCode::BAD_REQUEST, text, None));
                        continue 'routes;
                    }
                    // Release in-flight probe reservation so HalfOpen is not permanently blocked
                    probe_guard.disarm();
                    svc.circuit_breaker.release_probe(&cb_key);
                    let out_bytes = if inbound_proto != provider.protocol {
                        crate::proxy::convert::transcode_error_body(
                            &err_bytes,
                            provider.protocol,
                            inbound_proto,
                        )
                    } else {
                        err_bytes.to_vec()
                    };
                    return Response::builder()
                        .status(StatusCode::BAD_REQUEST)
                        .header(axum::http::header::CONTENT_TYPE, "application/json")
                        .body(Body::from(out_bytes))
                        .unwrap();
                }
            }

            let status = resp.status();
            if status.is_redirection() {
                log_request(
                    svc,
                    session_id,
                    endpoint,
                    &model,
                    route_id,
                    provider.tool.as_str(),
                    status.as_u16() as i64,
                    Usage::default(),
                    start.elapsed().as_millis() as i64,
                    Some("upstream_redirect_blocked".into()),
                );
                probe_guard.disarm();
                svc.record_failure(&cb_key);
                failover_trajectory.push(serde_json::json!({"provider": route_id, "status": status.as_u16(), "error": "upstream_redirect_blocked"}));
                last_err = Some((
                    StatusCode::BAD_GATEWAY,
                    r#"{"error":"upstream_redirect_blocked"}"#.into(),
                    None,
                ));
                continue 'routes;
            }
            if status.is_success() {
                let is_stream = is_stream_response(&resp);
                let resp_headers = resp.headers().clone();
                if !is_stream {
                    let content_type = resp_headers
                        .get(reqwest::header::CONTENT_TYPE)
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_lowercase();
                    // Non-streaming pre-commit gate: read body and inspect with total timeout
                    let bytes = match tokio::time::timeout(
                        svc.timeouts.total_non_stream_timeout,
                        resp.bytes(),
                    )
                    .await
                    {
                        Ok(Ok(b)) => b,
                        Ok(Err(e)) => {
                            let duration_ms = start.elapsed().as_millis() as i64;
                            log_request(
                                svc,
                                session_id,
                                endpoint,
                                &model,
                                route_id,
                                provider.tool.as_str(),
                                0,
                                Usage::default(),
                                duration_ms,
                                Some(format!("read body: {e}")),
                            );
                            probe_guard.disarm();
                            svc.record_failure(&cb_key);
                            failover_trajectory.push(serde_json::json!({
                                "provider": route_id,
                                "status": 502,
                                "error": format!("read body: {e}"),
                            }));
                            last_err = Some((StatusCode::BAD_GATEWAY, e.to_string(), None));
                            continue 'routes;
                        }
                        Err(_timeout) => {
                            let duration_ms = start.elapsed().as_millis() as i64;
                            log_request(
                                svc,
                                session_id,
                                endpoint,
                                &model,
                                route_id,
                                provider.tool.as_str(),
                                0,
                                Usage::default(),
                                duration_ms,
                                Some("read body timeout".to_string()),
                            );
                            probe_guard.disarm();
                            svc.record_failure(&cb_key);
                            failover_trajectory.push(serde_json::json!({
                                "provider": route_id,
                                "status": 504,
                                "error": "read body timeout",
                            }));
                            last_err = Some((
                                StatusCode::GATEWAY_TIMEOUT,
                                "read body timeout".to_string(),
                                None,
                            ));
                            continue 'routes;
                        }
                    };

                    let is_valid_json = serde_json::from_slice::<serde_json::Value>(&bytes).is_ok();
                    if (!content_type.contains("json") && !body_looks_like_json(&bytes))
                        || !is_valid_json
                    {
                        let msg = format!(
                            "xfade: upstream provider '{route_id}' returned a non-JSON response \
                         (content-type: '{content_type}'); its base_url is probably wrong — \
                         OpenAI/Anthropic-compatible upstreams usually need a /v1 path suffix"
                        );
                        let duration_ms = start.elapsed().as_millis() as i64;
                        log_request(
                            svc,
                            session_id,
                            endpoint,
                            &model,
                            route_id,
                            provider.tool.as_str(),
                            StatusCode::BAD_GATEWAY.as_u16() as i64,
                            Usage::default(),
                            duration_ms,
                            Some(msg.clone()),
                        );
                        probe_guard.disarm();
                        svc.record_failure(&cb_key);
                        failover_trajectory.push(serde_json::json!({
                            "provider": route_id,
                            "status": 502,
                            "error": "non_json_response",
                        }));
                        last_err = Some((StatusCode::BAD_GATEWAY, msg, None));
                        continue 'routes;
                    }

                    if let Some(err_msg) = robustness::SemanticDetector::is_error_payload(&bytes) {
                        let duration_ms = start.elapsed().as_millis() as i64;
                        log_request(
                            svc,
                            session_id,
                            endpoint,
                            &model,
                            route_id,
                            provider.tool.as_str(),
                            StatusCode::BAD_GATEWAY.as_u16() as i64,
                            Usage::default(),
                            duration_ms,
                            Some(format!("upstream 200 error payload: {err_msg}")),
                        );
                        probe_guard.disarm();
                        svc.record_failure(&cb_key);
                        failover_trajectory.push(serde_json::json!({
                            "provider": route_id,
                            "status": 200,
                            "error": format!("error_payload: {err_msg}"),
                        }));
                        let is_rate_limit = err_msg.to_lowercase().contains("rate")
                            || err_msg.to_lowercase().contains("quota")
                            || err_msg.to_lowercase().contains("insufficient");
                        let mapped_status = if is_rate_limit {
                            StatusCode::TOO_MANY_REQUESTS
                        } else {
                            StatusCode::BAD_GATEWAY
                        };
                        last_err = Some((
                            mapped_status,
                            format!(
                                "{{\"error\":{{\"code\":\"upstream_error\",\"message\":{}}}}}",
                                serde_json::to_string(&err_msg)
                                    .unwrap_or_else(|_| "\"upstream error\"".to_string())
                            ),
                            None,
                        ));
                        continue 'routes;
                    }

                    // Verified non-streaming response: commit!
                    probe_guard.disarm();
                    svc.record_success(&cb_key);
                    failover_trajectory.push(serde_json::json!({
                        "provider": route_id,
                        "status": status.as_u16(),
                    }));
                    let failover_path_json = if failover_trajectory.len() > 1 {
                        serde_json::to_string(&failover_trajectory).ok()
                    } else {
                        None
                    };
                    let effective_model = entry.model_override.clone().or_else(|| model.clone());
                    hold_guard.armed = false;
                    if let Some(hk) = hold_key {
                        svc.context_hold
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .record(
                                hk.clone(),
                                route_id.to_string(),
                                entry.model_override.clone().unwrap_or_default(),
                                hold_gen,
                                hold_window,
                            );
                    }
                    return handle_success_non_streaming(
                        svc,
                        session_id,
                        route_id,
                        provider.tool.as_str(),
                        status,
                        bytes,
                        endpoint,
                        effective_model,
                        start,
                        inbound_proto,
                        provider.protocol,
                        req_model.to_string(),
                        failover_path_json.as_deref(),
                        log_meta,
                    )
                    .await;
                } else {
                    // Streaming pre-commit gate: buffer initial chunks up to TTFT timeout.
                    // If the stream ends before commit, retry the same route once with a
                    // short backoff before counting it as a failure.
                    let (buffered_chunks, has_tool_call, raw_stream) =
                        match run_streaming_pre_commit(resp, provider.protocol, ttft_deadline).await
                        {
                            PreCommitOutcome::Committed {
                                buffered_chunks,
                                has_tool_call,
                                raw_stream,
                            } => (buffered_chunks, has_tool_call, raw_stream),
                            PreCommitOutcome::Failed(err_str) => {
                                let is_transient_stream_drop = err_str
                                    == "stream_ended_before_commit"
                                    || err_str.starts_with("upstream_read_error:");
                                if is_transient_stream_drop && !retried_stream_end {
                                    retried_stream_end = true;
                                    tokio::time::sleep(Duration::from_millis(150)).await;
                                    continue 'attempt;
                                }
                                let duration_ms = start.elapsed().as_millis() as i64;
                                log_request(
                                    svc,
                                    session_id,
                                    endpoint,
                                    &model,
                                    route_id,
                                    provider.tool.as_str(),
                                    StatusCode::BAD_GATEWAY.as_u16() as i64,
                                    Usage::default(),
                                    duration_ms,
                                    Some(err_str.clone()),
                                );
                                probe_guard.disarm();
                                svc.record_failure(&cb_key);
                                failover_trajectory.push(serde_json::json!({
                                    "provider": route_id,
                                    "status": 502,
                                    "error": &err_str,
                                }));
                                last_err = Some((
                                    StatusCode::BAD_GATEWAY,
                                    format!("{{\"error\":\"{err_str}\"}}"),
                                    None,
                                ));
                                continue 'routes;
                            }
                        };

                    // We reached Commit Point!
                    // Success will be recorded when the stream completes cleanly without interruption.
                    failover_trajectory.push(serde_json::json!({
                        "provider": route_id,
                        "status": status.as_u16(),
                    }));
                    let failover_path_json = if failover_trajectory.len() > 1 {
                        serde_json::to_string(&failover_trajectory).ok()
                    } else {
                        None
                    };

                    let req_id = headers
                        .get("x-request-id")
                        .and_then(|v| v.to_str().ok())
                        .map(|s| s.to_string())
                        .unwrap_or_else(|| format!("req_{:016x}", rand::random::<u64>()));

                    let effective_model = entry.model_override.clone().or_else(|| model.clone());
                    hold_guard.armed = false;
                    if let Some(hk) = hold_key {
                        svc.context_hold
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .record(
                                hk.clone(),
                                route_id.to_string(),
                                entry.model_override.clone().unwrap_or_default(),
                                hold_gen,
                                hold_window,
                            );
                    }
                    return handle_success_streaming_committed(
                        svc,
                        session_id,
                        route_id,
                        provider.tool.as_str(),
                        status,
                        &resp_headers,
                        buffered_chunks,
                        raw_stream,
                        has_tool_call,
                        endpoint,
                        effective_model,
                        start,
                        inbound_proto,
                        provider.protocol,
                        req_model.to_string(),
                        failover_path_json.as_deref(),
                        req_id,
                        log_meta,
                    );
                }
            }
            let retry_after = resp.headers().get(axum::http::header::RETRY_AFTER).cloned();
            let (err_resp, should_continue) = handle_upstream_error(
                svc,
                session_id,
                route_id,
                provider.tool.as_str(),
                resp,
                endpoint,
                &model,
                start,
                failover_4xx,
            )
            .await;
            // `handle_upstream_error` records the failure (and releases the probe)
            // on the continue path; the non-qualifying 4xx branch below releases it
            // too. Either way the guard must not release again on drop.
            probe_guard.disarm();
            if should_continue {
                if status == StatusCode::FORBIDDEN {
                    svc.circuit_breaker.release_probe(&cb_key);
                }
                failover_trajectory.push(serde_json::json!({
                    "provider": route_id,
                    "status": status.as_u16(),
                }));
                // Preserve the upstream error body (e.g. 429 budget_exceeded)
                // transcoded to client inbound protocol so the client understands the error.
                let raw_bytes = match axum::body::to_bytes(err_resp.into_body(), 1024 * 1024).await
                {
                    Ok(b) => b,
                    Err(_) => Bytes::new(),
                };
                let transcoded = crate::proxy::convert::transcode_error_body(
                    &raw_bytes,
                    provider.protocol,
                    inbound_proto,
                );
                let text = String::from_utf8_lossy(&transcoded).to_string();
                last_err = Some((status, text, retry_after));
                continue 'routes;
            }
            // Non-qualifying 4xx: passthrough, stop failover.
            // 403 (e.g. invalid model name or permission) is a client/request error and
            // must not trip the circuit breaker; 401 still counts for key rotation.
            if status == StatusCode::UNAUTHORIZED {
                svc.record_failure(&cb_key);
            } else {
                svc.circuit_breaker.release_probe(&cb_key);
            }
            if inbound_proto != provider.protocol {
                let (parts, body) = err_resp.into_parts();
                let raw_bytes = axum::body::to_bytes(body, 1024 * 1024)
                    .await
                    .unwrap_or_default();
                let transcoded = crate::proxy::convert::transcode_error_body(
                    &raw_bytes,
                    provider.protocol,
                    inbound_proto,
                );
                let mut builder = Response::builder().status(parts.status);
                if let Some(ct) = parts.headers.get(axum::http::header::CONTENT_TYPE) {
                    builder = builder.header(axum::http::header::CONTENT_TYPE, ct);
                } else {
                    builder = builder.header(axum::http::header::CONTENT_TYPE, "application/json");
                }
                return builder.body(Body::from(transcoded)).unwrap();
            }
            return err_resp;
        } // 'attempt
    } // 'routes

    session_failed(svc, session_id);

    match last_err {
        Some((status, text, retry_after)) => {
            let mut builder = Response::builder().status(status);
            if let Some(v) = retry_after {
                builder = builder.header(axum::http::header::RETRY_AFTER, v);
            }
            if text.starts_with('{') {
                builder = builder.header(axum::http::header::CONTENT_TYPE, "application/json");
            }
            builder.body(text.into()).unwrap()
        }
        None => {
            let cb_keys: Vec<String> = entries
                .iter()
                .map(|e| crate::proxy::circuit_key(e.tool, &e.route_id))
                .collect();
            build_unavailable_503_response(
                svc,
                session_id,
                endpoint,
                &model,
                client_tool,
                &cb_keys,
                start,
                Some(log_meta),
            )
        }
    }
}

// ── Main forward entry point ───────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
pub(super) async fn forward_with_failover(
    svc: &ProxyService,
    method: &str,
    endpoint: &str,
    headers: &HeaderMap,
    body: &[u8],
    parsed: Option<&serde_json::Value>,
    mut model: Option<String>,
    session_id: Option<&str>,
    client_tool: Option<ToolKind>,
    profile_override: Option<&str>,
    profile_from_combo: bool,
) -> Response {
    let start = Instant::now();

    // Stage 1: resolve routes and providers from cached RoutingState, applying
    // any request- or token-scoped profile overlay without mutating the cache.
    let base_state = svc.routing_state();
    let state = match profile_override {
        Some(prof_name) => match base_state.with_profile_override(prof_name) {
            Some(overlaid) => {
                if profile_from_combo && model.is_none() {
                    match base_state.default_model_for_profile(prof_name, client_tool) {
                        Some(default_m) => model = Some(default_m),
                        None => {
                            let body_json = serde_json::json!({
                                "error": {
                                    "code": "empty_profile",
                                    "message": format!("profile '{prof_name}' has no rules; pass combo/{prof_name}:<model> or save mappings first"),
                                }
                            });
                            return Response::builder()
                                .status(StatusCode::BAD_REQUEST)
                                .header(axum::http::header::CONTENT_TYPE, "application/json")
                                .body(Body::from(body_json.to_string()))
                                .unwrap();
                        }
                    }
                }
                Arc::new(overlaid)
            }
            None => {
                let (status, code) = if profile_from_combo {
                    (StatusCode::BAD_REQUEST, "unknown_profile")
                } else {
                    (StatusCode::NOT_FOUND, "profile_not_found")
                };
                let body_json = serde_json::json!({
                    "error": {
                        "code": code,
                        "message": format!("model map profile '{prof_name}' not found"),
                    }
                });
                return Response::builder()
                    .status(status)
                    .header(axum::http::header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body_json.to_string()))
                    .unwrap();
            }
        },
        None => base_state,
    };
    let ResolvedRoutes {
        routes,
        model_override,
        target_protocol,
        provider_map,
        route_models,
        failover_4xx,
    } = match resolve_routes(&state, client_tool) {
        Ok(r) => r,
        Err(resp) => {
            session_failed(svc, session_id);
            return *resp;
        }
    };

    // When `combo/<profile>[:<model>]` was stripped, rewrite the JSON body's
    // `model` field only if it was already present (native Gemini bodies carry
    // the model in the URL and reject an extra `model` field in JSON).
    let rewritten_body: Option<Vec<u8>> = if profile_from_combo {
        model.as_deref().and_then(|effective| {
            let mut val = parsed?.clone();
            let obj = val.as_object_mut()?;
            if !obj.contains_key("model") {
                return None;
            }
            if obj.get("model").and_then(|v| v.as_str()) == Some(effective) {
                return None;
            }
            obj.insert("model".to_string(), serde_json::json!(effective));
            serde_json::to_vec(&val).ok()
        })
    } else {
        None
    };
    let effective_body = rewritten_body.as_deref().unwrap_or(body);

    // Stage 2: unified ExecutionPlan (Legacy router.plan + v2 matrix/override resolution).
    let router = svc.active_router(state.smart_enabled);
    let prompt_text = if router.is_smart() {
        parsed.map_or(String::new(), |v| extract_prompt_text(v, endpoint))
    } else {
        String::new()
    };
    let is_circuit_open_fn =
        |p: &crate::models::Provider| svc.circuit_open(&crate::proxy::circuit_key(p.tool, &p.id));
    let health_fn = |id: &str| svc.health_signal(id);
    let open_circuits_for_resolver: std::collections::HashSet<String> = state
        .providers
        .iter()
        .filter(|p| {
            client_tool.is_none_or(|ct| p.tool == ct)
                && svc.circuit_open(&crate::proxy::circuit_key(p.tool, &p.id))
        })
        .map(|p| p.id.clone())
        .collect();

    let hold_window = Duration::from_secs(crate::sessions::SESSION_STICKY_WINDOW_SECS as u64);
    let exec_plan = crate::router::execution::build(crate::router::execution::ExecutionInput {
        state: &state,
        client_tool,
        endpoint,
        raw_model: model.as_deref(),
        session_id,
        prompt_text: &prompt_text,
        routes: &routes,
        route_models: &route_models,
        model_override: model_override.as_deref(),
        providers: &state.providers,
        provider_map: &provider_map,
        router,
        is_circuit_open: &is_circuit_open_fn,
        health_signal: &health_fn,
        open_circuits_for_resolver: Some(open_circuits_for_resolver),
        context_hold: Some(&svc.context_hold),
        context_hold_window: hold_window,
    });

    let log_meta = RouteLogMeta {
        route_match_status: Some(exec_plan.log_meta.route_match_status),
        matched_tier: exec_plan.log_meta.matched_tier.clone(),
        match_layer: exec_plan.log_meta.match_layer.clone(),
    };

    if exec_plan.entries.is_empty() {
        session_failed(svc, session_id);
        let cb_keys = exec_plan.unavailable_cb_keys.unwrap_or_default();
        return build_unavailable_503_response(
            svc,
            session_id,
            endpoint,
            &model,
            client_tool,
            &cb_keys,
            start,
            Some(&log_meta),
        );
    }

    let req_model = model.clone().unwrap_or_default();
    let is_stream = endpoint == "gemini_stream"
        || parsed
            .and_then(|v| v.get("stream").and_then(|s| s.as_bool()))
            .unwrap_or(false);

    // Stage 3: execute failover loop across the planned entries.
    failover_loop(ForwardCtx {
        svc,
        session_id,
        method,
        entries: &exec_plan.entries,
        provider_map: &provider_map,
        endpoint,
        target_protocol: &target_protocol,
        model,
        headers,
        original_body: effective_body,
        is_stream,
        req_model: &req_model,
        start,
        failover_4xx,
        client_tool,
        log_meta: &log_meta,
        hold_key: exec_plan.hold_key.as_ref(),
        hold_gen: exec_plan.generation,
        hold_window,
    })
    .await
}

// ── Streaming body helpers ─────────────────────────────────────────────────
