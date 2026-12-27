use super::*;

use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};

/// Tracks raw upstream byte arrival separately from post-conversion output so
/// upstream keepalives or dropped frames do not falsely trigger `idle_timeout`,
/// while genuine upstream silence still times out even when downstream keepalive
/// frames are injected outside `make_robust_stream`.
pub(super) struct StreamActivity {
    origin: Instant,
    last_raw_ms: AtomicU64,
    last_out_ms: AtomicU64,
    interrupted_kind: AtomicU8,
}

impl StreamActivity {
    const KIND_IDLE_TIMEOUT: u8 = 1;
    const KIND_READ_ERROR: u8 = 2;

    pub(super) fn new() -> Self {
        Self {
            origin: Instant::now(),
            last_raw_ms: AtomicU64::new(0),
            last_out_ms: AtomicU64::new(0),
            interrupted_kind: AtomicU8::new(0),
        }
    }

    pub(super) fn touch_raw(&self) {
        self.last_raw_ms
            .store(self.origin.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    pub(super) fn touch_out(&self) {
        self.last_out_ms
            .store(self.origin.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    pub(super) fn raw_idle(&self) -> Duration {
        let now = self.origin.elapsed().as_millis() as u64;
        Duration::from_millis(now.saturating_sub(self.last_raw_ms.load(Ordering::Relaxed)))
    }

    pub(super) fn out_idle(&self) -> Duration {
        let now = self.origin.elapsed().as_millis() as u64;
        Duration::from_millis(now.saturating_sub(self.last_out_ms.load(Ordering::Relaxed)))
    }

    fn set_interrupted_kind(&self, kind: u8) {
        let _ = self
            .interrupted_kind
            .compare_exchange(0, kind, Ordering::SeqCst, Ordering::SeqCst);
    }

    fn interrupted_error_message(&self) -> String {
        match self.interrupted_kind.load(Ordering::SeqCst) {
            Self::KIND_IDLE_TIMEOUT => "upstream stream interrupted (idle_timeout)".to_string(),
            Self::KIND_READ_ERROR => "upstream stream interrupted (read_error)".to_string(),
            _ => "upstream stream interrupted".to_string(),
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn make_robust_stream<S>(
    stream: S,
    idle_timeout: Duration,
    inbound_proto: ProviderProtocol,
    req_id: String,
    has_tool_call: bool,
    provider_id: String,
    circuit_breaker: Arc<crate::proxy::CircuitBreaker>,
    db: crate::store::db::Database,
    interrupted_flag: Arc<std::sync::atomic::AtomicBool>,
    activity: Option<Arc<StreamActivity>>,
) -> impl futures::Stream<Item = std::io::Result<Bytes>> + Send + 'static
where
    S: futures::Stream<Item = std::io::Result<Bytes>> + Send + 'static,
{
    struct State {
        stream: std::pin::Pin<Box<dyn futures::Stream<Item = std::io::Result<Bytes>> + Send>>,
        idle_timeout: Duration,
        inbound_proto: ProviderProtocol,
        req_id: String,
        has_tool_call: bool,
        provider_id: String,
        circuit_breaker: Arc<crate::proxy::CircuitBreaker>,
        db: crate::store::db::Database,
        interrupted_flag: Arc<std::sync::atomic::AtomicBool>,
        activity: Option<Arc<StreamActivity>>,
        emitted_interrupted: bool,
    }

    let init = State {
        stream: Box::pin(stream),
        idle_timeout,
        inbound_proto,
        req_id,
        has_tool_call,
        provider_id,
        circuit_breaker,
        db,
        interrupted_flag,
        activity,
        emitted_interrupted: false,
    };

    futures::stream::unfold(init, |mut st| async move {
        if st.emitted_interrupted {
            return None;
        }

        loop {
            let wait_for = match &st.activity {
                Some(act) => st.idle_timeout.saturating_sub(act.raw_idle()),
                None => st.idle_timeout,
            };
            // Even at an elapsed deadline, poll queued upstream data before declaring silence.
            match tokio::time::timeout(wait_for, st.stream.next()).await {
                Ok(Some(Ok(chunk))) => {
                    if let Some(act) = &st.activity {
                        act.touch_out();
                    }
                    let text = String::from_utf8_lossy(&chunk);
                    if !st.has_tool_call
                        && (text.contains("tool_calls")
                            || text.contains("tool_use")
                            || text.contains("function_call"))
                    {
                        st.has_tool_call = true;
                    }
                    return Some((Ok(chunk), st));
                }
                Ok(Some(Err(err))) => {
                    if let Some(act) = &st.activity {
                        act.set_interrupted_kind(StreamActivity::KIND_READ_ERROR);
                    }
                    eprintln!(
                        "[xfade::proxy] req_id={} provider={} upstream stream read error: {}",
                        st.req_id, st.provider_id, err
                    );
                    break;
                }
                Ok(None) => return None,
                Err(_timeout_elapsed) => {
                    if let Some(act) = &st.activity {
                        let raw_idle = act.raw_idle();
                        if raw_idle < st.idle_timeout {
                            continue;
                        }
                        act.set_interrupted_kind(StreamActivity::KIND_IDLE_TIMEOUT);
                        eprintln!(
                            "[xfade::proxy] req_id={} provider={} upstream stream idle timeout after {}ms (raw_idle_ms={}, converted_idle_ms={})",
                            st.req_id,
                            st.provider_id,
                            st.idle_timeout.as_millis(),
                            raw_idle.as_millis(),
                            act.out_idle().as_millis(),
                        );
                    } else {
                        eprintln!(
                            "[xfade::proxy] req_id={} provider={} upstream stream idle timeout after {}ms",
                            st.req_id,
                            st.provider_id,
                            st.idle_timeout.as_millis()
                        );
                    }
                    break;
                }
            }
        }

        st.emitted_interrupted = true;
        st.interrupted_flag
            .store(true, std::sync::atomic::Ordering::SeqCst);
        ProxyService::record_failure_static(&st.circuit_breaker, &st.db, &st.provider_id);
        let interrupted = robustness::synthesize_stream_interrupted(
            st.inbound_proto,
            &st.req_id,
            st.has_tool_call,
        );
        Some((Ok(interrupted), st))
    })
}

pub(super) const SSE_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);

pub(super) fn sse_keepalive_frame(proto: ProviderProtocol) -> Bytes {
    match proto {
        ProviderProtocol::Messages => {
            Bytes::from_static(b"event: ping\ndata: {\"type\":\"ping\"}\n\n")
        }
        ProviderProtocol::Chat | ProviderProtocol::Responses | ProviderProtocol::Gemini => {
            Bytes::from_static(b": keepalive\n\n")
        }
    }
}

/// Emit protocol-compatible SSE keepalive frames when the upstream stream is silent
/// for `interval`, preventing downstream clients from timing out while waiting on
/// long thinking pauses. Wrapped outside `make_robust_stream` so it does not reset
/// the upstream `idle_timeout` detector.
pub(super) fn make_keepalive_stream<S>(
    stream: S,
    inbound_proto: ProviderProtocol,
    interval: Duration,
) -> impl futures::Stream<Item = std::io::Result<Bytes>> + Send + 'static
where
    S: futures::Stream<Item = std::io::Result<Bytes>> + Send + 'static,
{
    struct State {
        stream: std::pin::Pin<Box<dyn futures::Stream<Item = std::io::Result<Bytes>> + Send>>,
        inbound_proto: ProviderProtocol,
        interval: Duration,
    }

    let init = State {
        stream: Box::pin(stream),
        inbound_proto,
        interval,
    };

    futures::stream::unfold(init, |mut st| async move {
        tokio::select! {
            biased;
            item = st.stream.next() => item.map(|res| (res, st)),
            _ = tokio::time::sleep(st.interval) => {
                Some((Ok(sse_keepalive_frame(st.inbound_proto)), st))
            }
        }
    })
}

/// Handle committed streaming response with buffering flusher and post-commit idle/interruption wrapper.
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_success_streaming_committed<S>(
    svc: &ProxyService,
    session_id: Option<&str>,
    route_id: &str,
    tool: &str,
    status: StatusCode,
    resp_headers: &reqwest::header::HeaderMap,
    buffered_chunks: Vec<Bytes>,
    raw_stream: S,
    has_tool_call: bool,
    endpoint: &str,
    model: Option<String>,
    start: Instant,
    inbound_proto: ProviderProtocol,
    outbound_proto: ProviderProtocol,
    req_model: String,
    failover_path: Option<&str>,
    req_id: String,
    log_meta: &RouteLogMeta,
) -> Response
where
    S: futures::Stream<Item = Result<Bytes, reqwest::Error>> + Send + 'static,
{
    let is_convert = inbound_proto != outbound_proto;
    let content_type = if is_convert {
        "text/event-stream".to_string()
    } else {
        resp_headers
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("text/event-stream")
            .to_string()
    };

    let provider_id_owned = route_id.to_string();
    let tool_owned = tool.to_string();
    let endpoint_owned = endpoint.to_string();
    let model_owned = model.clone();
    let session_owned = session_id.map(|s| s.to_string());
    let db = svc.core.db().clone();
    let cb = svc.circuit_breaker.clone();

    let (upstream_domain, key_ref) = if let Some(p) = tool
        .parse::<ToolKind>()
        .ok()
        .and_then(|t| svc.core.db().get(t, route_id).ok().flatten())
    {
        let domain = extract_domain(p.base_url.as_deref().unwrap_or(""));
        let key_opt = svc.resolve_secret(&p.key_ref);
        (domain, key_fingerprint(&p, key_opt.as_deref()))
    } else {
        ("unknown".to_string(), format!("ref:{route_id}#unknown"))
    };
    let failover_path_owned = failover_path.map(|s| s.to_string());

    let head: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::with_capacity(SSE_HEAD_CAP)));
    let tail: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::with_capacity(SSE_TAIL_CAP)));
    let head_for_stream = head.clone();
    let tail_for_stream = tail.clone();

    let raw_chained = futures::stream::iter(buffered_chunks.into_iter().map(Ok))
        .chain(raw_stream.map(|r| r.map_err(|e| std::io::Error::other(e.to_string()))));

    let activity = Arc::new(StreamActivity::new());
    let activity_for_upstream = activity.clone();
    let upstream = raw_chained.then(move |chunk_result| {
        let head = head_for_stream.clone();
        let tail = tail_for_stream.clone();
        let activity = activity_for_upstream.clone();
        async move {
            if let Ok(chunk) = &chunk_result {
                activity.touch_raw();
                push_head_and_tail(&head, &tail, chunk);
            }
            chunk_result
        }
    });

    let proto_stream: std::pin::Pin<
        Box<dyn futures::Stream<Item = std::io::Result<Bytes>> + Send>,
    > = if is_convert {
        // Step 1: Outbound -> Canonical Chat IR stream
        let chat_stream: std::pin::Pin<
            Box<dyn futures::Stream<Item = std::io::Result<Bytes>> + Send>,
        > = match outbound_proto {
            ProviderProtocol::Chat => Box::pin(upstream),
            ProviderProtocol::Messages => Box::pin(
                crate::proxy::convert::stream_anthropic_to_chat(upstream, req_model.clone()),
            ),
            ProviderProtocol::Responses => Box::pin(
                crate::proxy::convert::stream_responses_to_chat(upstream, req_model.clone()),
            ),
            ProviderProtocol::Gemini => Box::pin(crate::proxy::convert::stream_gemini_to_chat(
                upstream,
                req_model.clone(),
            )),
        };

        // Step 2: Canonical Chat IR stream -> Inbound stream
        match inbound_proto {
            ProviderProtocol::Chat => Box::pin(chat_stream),
            ProviderProtocol::Messages => Box::pin(
                crate::proxy::convert::stream_openai_to_anthropic(chat_stream, req_model),
            ),
            ProviderProtocol::Responses => Box::pin(
                crate::proxy::convert::stream_chat_to_responses(chat_stream, req_model),
            ),
            ProviderProtocol::Gemini => Box::pin(crate::proxy::convert::stream_chat_to_gemini(
                chat_stream,
                req_model,
            )),
        }
    } else {
        Box::pin(filter_empty_choices(upstream))
    };

    let interrupted_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));

    let cb_key = format!("{tool}/{route_id}");
    let robust = make_robust_stream(
        proto_stream,
        svc.timeouts.idle_timeout,
        inbound_proto,
        req_id,
        has_tool_call,
        cb_key.clone(),
        cb.clone(),
        db.clone(),
        interrupted_flag.clone(),
        Some(activity.clone()),
    );
    let keepalive = make_keepalive_stream(robust, inbound_proto, SSE_KEEPALIVE_INTERVAL);

    let body = make_tapped_streaming_body_with_flag(
        keepalive,
        head,
        tail,
        db,
        endpoint_owned,
        model_owned,
        provider_id_owned,
        cb_key,
        tool_owned,
        session_owned,
        status,
        start,
        key_ref,
        upstream_domain,
        failover_path_owned,
        interrupted_flag,
        Some(activity),
        cb,
        log_meta.clone(),
    );

    let mut resp_builder = Response::builder().status(status);
    if let Some(hv) = resp_builder.headers_mut() {
        let ct_val = axum::http::HeaderValue::from_str(&content_type)
            .unwrap_or_else(|_| axum::http::HeaderValue::from_static("text/event-stream"));
        hv.insert(axum::http::header::CONTENT_TYPE, ct_val);
        if let Some(header_val) = failover_path.and_then(super::failover_header_value) {
            hv.insert(
                axum::http::header::HeaderName::from_static("x-xfade-failover-path"),
                header_val,
            );
        }
    }
    resp_builder.body(body).unwrap()
}

/// Whether the body plausibly is JSON (first non-whitespace byte is `{` or `[`).
pub(super) fn body_looks_like_json(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| *b == b'{' || *b == b'[')
}

/// Returns true if `line` is an OpenAI SSE `data:` frame whose JSON payload has
/// an empty `choices` array (the new-api trailing usage-only frame).
pub(super) fn is_empty_choices_line(line: &[u8]) -> bool {
    let text = std::str::from_utf8(line).unwrap_or("");
    let text = text.trim();
    let Some(payload) = text.strip_prefix("data:") else {
        return false;
    };
    let payload = payload.trim();
    if payload.is_empty() || payload == "[DONE]" {
        return false;
    }
    let Ok(v) = serde_json::from_str::<serde_json::Value>(payload) else {
        return false;
    };
    matches!(v.get("choices"), Some(serde_json::Value::Array(a)) if a.is_empty())
}

/// Filter empty-`choices` frames out of an OpenAI SSE byte stream.
/// new-api gateways (e.g. BM TokenHub) append a trailing `data: {"choices":[],...}`
/// frame that breaks streaming clients (litellm "Empty response", Pi "finish_reason").
/// Non-OpenAI SSE (Anthropic events) passes through untouched, since its `data:`
/// payloads never carry an empty `choices` array.
pub(super) fn filter_empty_choices<S>(
    upstream: S,
) -> impl futures::Stream<Item = std::io::Result<Bytes>>
where
    S: futures::Stream<Item = std::io::Result<Bytes>> + Send + 'static,
{
    use std::collections::VecDeque;

    struct State {
        upstream: std::pin::Pin<Box<dyn futures::Stream<Item = std::io::Result<Bytes>> + Send>>,
        pending: Vec<u8>,
        out: VecDeque<Bytes>,
        finished: bool,
    }

    let init = State {
        upstream: Box::pin(upstream),
        pending: Vec::new(),
        out: VecDeque::new(),
        finished: false,
    };

    futures::stream::unfold(init, move |mut st| async move {
        loop {
            if let Some(b) = st.out.pop_front() {
                return Some((Ok(b), st));
            }
            if st.finished {
                return None;
            }
            match st.upstream.as_mut().next().await {
                Some(Ok(chunk)) => {
                    st.pending.extend_from_slice(&chunk);
                    let mut filtered = Vec::new();
                    while let Some(pos) = st.pending.iter().position(|&b| b == b'\n') {
                        let line: Vec<u8> = st.pending.drain(..=pos).collect();
                        if !is_empty_choices_line(&line) {
                            filtered.extend_from_slice(&line);
                        }
                    }
                    if !filtered.is_empty() {
                        st.out.push_back(Bytes::from(filtered));
                    }
                }
                Some(Err(e)) => {
                    st.finished = true;
                    return Some((Err(e), st));
                }
                None => {
                    st.finished = true;
                    if !st.pending.is_empty() {
                        let rest = std::mem::take(&mut st.pending);
                        if !is_empty_choices_line(&rest) {
                            return Some((Ok(Bytes::from(rest)), st));
                        }
                    }
                    return None;
                }
            }
        }
    })
}

/// Append `chunk` to both head buffer (first ~8KB) and tail ring buffer (last ~8KB).
pub(super) fn push_head_and_tail(head: &Mutex<Vec<u8>>, tail: &Mutex<Vec<u8>>, chunk: &[u8]) {
    {
        let mut h = head.lock().unwrap_or_else(|e| e.into_inner());
        if h.len() < SSE_HEAD_CAP {
            let space = SSE_HEAD_CAP - h.len();
            let take = chunk.len().min(space);
            h.extend_from_slice(&chunk[..take]);
        }
    }
    {
        let mut t = tail.lock().unwrap_or_else(|e| e.into_inner());
        t.extend_from_slice(chunk);
        if t.len() > SSE_TAIL_CAP {
            let excess = t.len() - SSE_TAIL_CAP;
            t.drain(..excess);
        }
    }
}

/// Build a streaming axum `Body` from the upstream chunk stream that:
///   - forwards each chunk to the client unchanged, and
///   - maintains head and tail buffers of the stream, and once the stream ends,
///     extracts usage from those buffers and writes a request log row.
///
/// The logging happens as a side effect of the stream being driven to
/// completion by axum/the client.
#[allow(clippy::too_many_arguments)]
pub(super) fn make_tapped_streaming_body_with_flag<S>(
    stream: S,
    head: Arc<Mutex<Vec<u8>>>,
    tail: Arc<Mutex<Vec<u8>>>,
    db: crate::store::db::Database,
    endpoint: String,
    model: Option<String>,
    provider_id: String,
    circuit_key: String,
    tool: String,
    session_id: Option<String>,
    status: StatusCode,
    start: Instant,
    key_ref: String,
    upstream_domain: String,
    failover_path: Option<String>,
    interrupted_flag: Arc<std::sync::atomic::AtomicBool>,
    activity: Option<Arc<StreamActivity>>,
    circuit_breaker: Arc<crate::proxy::CircuitBreaker>,
    log_meta: RouteLogMeta,
) -> Body
where
    S: futures::Stream<Item = std::io::Result<Bytes>> + Send + 'static,
{
    Body::from_stream(TailLogStream {
        inner: Box::pin(stream),
        head,
        tail,
        endpoint,
        model,
        provider_id,
        circuit_key,
        tool,
        session_id,
        db,
        status,
        start,
        done_logged: false,
        key_ref,
        upstream_domain,
        failover_path,
        interrupted_flag,
        activity,
        circuit_breaker,
        log_meta,
    })
}

// ── Stream wrapper ─────────────────────────────────────────────────────────

/// Forwards an inner SSE stream unchanged; on stream end (or the first error
/// item) writes exactly one request-log row with usage extracted from head and tail.
pub(super) struct TailLogStream {
    inner: std::pin::Pin<Box<dyn futures::Stream<Item = std::io::Result<Bytes>> + Send>>,
    head: Arc<Mutex<Vec<u8>>>,
    tail: Arc<Mutex<Vec<u8>>>,
    endpoint: String,
    model: Option<String>,
    provider_id: String,
    circuit_key: String,
    tool: String,
    session_id: Option<String>,
    db: crate::store::db::Database,
    status: StatusCode,
    start: Instant,
    done_logged: bool,
    key_ref: String,
    upstream_domain: String,
    failover_path: Option<String>,
    interrupted_flag: Arc<std::sync::atomic::AtomicBool>,
    activity: Option<Arc<StreamActivity>>,
    circuit_breaker: Arc<crate::proxy::CircuitBreaker>,
    log_meta: RouteLogMeta,
}

impl TailLogStream {
    fn log(&self, error: Option<String>) {
        let head_bytes = self.head.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let tail_bytes = self.tail.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let usage = Usage::from_sse_buffers(&head_bytes, &tail_bytes);
        let duration_ms = self.start.elapsed().as_millis() as i64;
        let status_ok = error.is_none();
        let cost_usd_micros = crate::proxy::pricing::estimate_cost_with_db(
            Some(&self.db),
            self.model.as_deref(),
            usage.prompt_tokens,
            usage.completion_tokens,
            usage.cached_prompt_tokens,
            usage.cache_write_tokens,
        );
        let _ = self.db.insert_request_log(&RequestLog {
            ts: now_rfc3339(),
            endpoint: self.endpoint.clone(),
            model: self.model.clone(),
            provider_id: self.provider_id.clone(),
            tool: self.tool.clone(),
            status: self.status.as_u16() as i64,
            prompt_tokens: usage.prompt_tokens,
            completion_tokens: usage.completion_tokens,
            cached_prompt_tokens: usage.cached_prompt_tokens,
            cache_write_tokens: usage.cache_write_tokens,
            duration_ms,
            error,
            session_id: self.session_id.clone(),
            cost_usd_micros,
            route_match_status: self.log_meta.route_match_status.map(str::to_string),
            matched_tier: self.log_meta.matched_tier.clone(),
            match_layer: self.log_meta.match_layer.clone(),
        });
        crate::sessions::record_outcome(
            &self.db,
            self.session_id.as_deref(),
            &self.tool,
            &self.provider_id,
            self.model.as_deref(),
            usage.prompt_tokens,
            usage.completion_tokens,
            usage.cached_prompt_tokens,
            usage.cache_write_tokens,
            status_ok,
        );

        let now_ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let _ = self.db.insert_audit_log(&crate::store::db::AuditLog {
            id: 0,
            ts: now_ts,
            client_tool: self.tool.clone(),
            client_token_id: format!("token:{}", self.tool),
            provider_id: self.provider_id.clone(),
            upstream_domain: self.upstream_domain.clone(),
            upstream_model: self.model.clone().unwrap_or_default(),
            key_ref: self.key_ref.clone(),
            status_code: self.status.as_u16(),
            duration_ms: duration_ms as u64,
            prompt_tokens: usage.prompt_tokens as u64,
            completion_tokens: usage.completion_tokens as u64,
            failover_path: self.failover_path.clone(),
        });
    }
}

impl Drop for TailLogStream {
    fn drop(&mut self) {
        // The client disconnected (or the response was dropped) before the
        // stream completed: record the request and close the session so the
        // outcome isn't silently lost. The circuit breaker is intentionally
        // left untouched — the upstream already committed at the pre-commit
        // gate, so a client-side abort must not penalize it.
        if !self.done_logged {
            self.done_logged = true;
            self.log(Some("stream dropped before completion".to_string()));
        }
    }
}

impl futures::Stream for TailLogStream {
    type Item = std::io::Result<Bytes>;

    fn poll_next(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        let this = self.get_mut();
        match this.inner.as_mut().poll_next(cx) {
            std::task::Poll::Ready(Some(item)) => {
                if item.is_err() && !this.done_logged {
                    this.done_logged = true;
                    this.log(Some("upstream stream interrupted".to_string()));
                }
                std::task::Poll::Ready(Some(item))
            }
            std::task::Poll::Ready(None) => {
                if !this.done_logged {
                    this.done_logged = true;
                    let is_interrupted = this
                        .interrupted_flag
                        .load(std::sync::atomic::Ordering::SeqCst);
                    let err = if is_interrupted {
                        Some(
                            this.activity
                                .as_ref()
                                .map(|a| a.interrupted_error_message())
                                .unwrap_or_else(|| "upstream stream interrupted".to_string()),
                        )
                    } else {
                        this.circuit_breaker
                            .record_success_streamed(&this.circuit_key);
                        None
                    };
                    this.log(err);
                }
                std::task::Poll::Ready(None)
            }
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;
    use std::task::Poll;

    fn expired_activity() -> Arc<StreamActivity> {
        Arc::new(StreamActivity {
            origin: Instant::now() - Duration::from_secs(10),
            ..StreamActivity::new()
        })
    }

    #[tokio::test]
    async fn expired_idle_polls_raw_keepalive_before_interrupting() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::store::db::Database::open(&dir.path().join("db.sqlite")).unwrap();
        let cb = Arc::new(crate::proxy::CircuitBreaker::new(Default::default()));
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let activity = expired_activity();
        let upstream_activity = activity.clone();
        let mut step = 0;
        let raw_stream = futures::stream::poll_fn(move |cx| {
            let current = step;
            step += 1;
            match current {
                0 => {
                    upstream_activity.touch_raw();
                    Poll::Ready(Some(Ok(Bytes::from_static(b": keepalive\n\n"))))
                }
                1 => {
                    cx.waker().wake_by_ref();
                    Poll::Pending
                }
                2 => {
                    upstream_activity.touch_raw();
                    Poll::Ready(Some(Ok(Bytes::from_static(
                        b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"B\"}\n\ndata: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n",
                    ))))
                }
                _ => Poll::Ready(None),
            }
        });
        let converted = crate::proxy::convert::stream_responses_to_chat(raw_stream, "model".into());
        let robust = make_robust_stream(
            converted,
            Duration::from_secs(1),
            ProviderProtocol::Chat,
            "req-keepalive".into(),
            false,
            "pi/devops".into(),
            cb.clone(),
            db,
            flag.clone(),
            Some(activity.clone()),
        );
        let chunks: Vec<_> = robust.map(|chunk| chunk.unwrap()).collect().await;
        let body = String::from_utf8(chunks.concat()).unwrap();
        assert!(body.contains(r#""content":"B""#), "{body}");
        assert!(!body.contains("xfade_stream_interrupted"), "{body}");
        assert!(!flag.load(Ordering::SeqCst));
        assert_eq!(activity.interrupted_kind.load(Ordering::SeqCst), 0);
        assert_eq!(cb.failure_count("pi/devops"), 0);
    }

    #[tokio::test]
    async fn expired_idle_still_interrupts_a_pending_silent_stream() {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::store::db::Database::open(&dir.path().join("db.sqlite")).unwrap();
        let cb = Arc::new(crate::proxy::CircuitBreaker::new(Default::default()));
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let activity = expired_activity();
        let robust = make_robust_stream(
            futures::stream::pending(),
            Duration::from_secs(1),
            ProviderProtocol::Chat,
            "req-silence".into(),
            false,
            "pi/devops".into(),
            cb.clone(),
            db,
            flag.clone(),
            Some(activity.clone()),
        );
        let chunks: Vec<_> = robust.map(|chunk| chunk.unwrap()).collect().await;
        assert_eq!(chunks.len(), 1);
        assert!(String::from_utf8_lossy(&chunks[0]).contains("xfade_stream_interrupted"));
        assert!(flag.load(Ordering::SeqCst));
        assert_eq!(
            activity.interrupted_kind.load(Ordering::SeqCst),
            StreamActivity::KIND_IDLE_TIMEOUT
        );
        assert_eq!(cb.failure_count("pi/devops"), 1);
    }

    #[tokio::test]
    async fn expired_idle_preserves_ready_eof_and_read_error() {
        for read_error in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let db = crate::store::db::Database::open(&dir.path().join("db.sqlite")).unwrap();
            let cb = Arc::new(crate::proxy::CircuitBreaker::new(Default::default()));
            let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let activity = expired_activity();
            let items = if read_error {
                vec![Err(std::io::Error::other("read failed"))]
            } else {
                Vec::new()
            };
            let robust = make_robust_stream(
                futures::stream::iter(items),
                Duration::from_secs(1),
                ProviderProtocol::Chat,
                "req-ready".into(),
                false,
                "pi/devops".into(),
                cb.clone(),
                db,
                flag.clone(),
                Some(activity.clone()),
            );
            let chunks: Vec<_> = robust.map(|chunk| chunk.unwrap()).collect().await;
            assert_eq!(chunks.len(), usize::from(read_error));
            assert_eq!(flag.load(Ordering::SeqCst), read_error);
            assert_eq!(
                activity.interrupted_kind.load(Ordering::SeqCst),
                if read_error {
                    StreamActivity::KIND_READ_ERROR
                } else {
                    0
                }
            );
            assert_eq!(cb.failure_count("pi/devops"), u32::from(read_error));
        }
    }
}

// ── Axum handlers ──────────────────────────────────────────────────────────
