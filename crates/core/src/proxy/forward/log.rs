use super::*;

/// Log a request to the database and fold its outcome into the session
/// (token accumulation + handover attribution). Best-effort: errors are
/// swallowed (the proxy must not fail a successful forward because logging
/// failed).
#[allow(clippy::too_many_arguments)]
pub(super) fn log_request(
    svc: &ProxyService,
    session_id: Option<&str>,
    endpoint: &str,
    model: &Option<String>,
    provider_id: &str,
    tool: &str,
    status: i64,
    usage: Usage,
    duration_ms: i64,
    error: Option<String>,
) {
    log_request_full(
        svc,
        session_id,
        endpoint,
        model,
        provider_id,
        tool,
        status,
        usage,
        duration_ms,
        error,
        None,
        None,
        None,
    );
}

#[derive(Clone, Default)]
pub(super) struct RouteLogMeta {
    pub(super) route_match_status: Option<&'static str>,
    pub(super) matched_tier: Option<String>,
    pub(super) match_layer: Option<String>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn log_request_full(
    svc: &ProxyService,
    session_id: Option<&str>,
    endpoint: &str,
    model: &Option<String>,
    provider_id: &str,
    tool: &str,
    status: i64,
    usage: Usage,
    duration_ms: i64,
    error: Option<String>,
    explicit_domain: Option<&str>,
    failover_path: Option<&str>,
    log_meta: Option<&RouteLogMeta>,
) {
    let cost_usd_micros = crate::proxy::pricing::estimate_cost_with_db(
        Some(svc.core.db()),
        model.as_deref(),
        usage.prompt_tokens,
        usage.completion_tokens,
        usage.cached_prompt_tokens,
        usage.cache_write_tokens,
    );
    let request_log = RequestLog {
        ts: now_rfc3339(),
        endpoint: endpoint.to_string(),
        model: model.clone(),
        provider_id: provider_id.to_string(),
        tool: tool.to_string(),
        status,
        prompt_tokens: usage.prompt_tokens,
        completion_tokens: usage.completion_tokens,
        cached_prompt_tokens: usage.cached_prompt_tokens,
        cache_write_tokens: usage.cache_write_tokens,
        duration_ms,
        error: error.clone(),
        session_id: session_id.map(|s| s.to_string()),
        cost_usd_micros,
        route_match_status: log_meta
            .and_then(|m| m.route_match_status)
            .map(str::to_string),
        matched_tier: log_meta.and_then(|m| m.matched_tier.clone()),
        match_layer: log_meta.and_then(|m| m.match_layer.clone()),
    };

    let now_ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let (upstream_domain, key_ref) = if let Some(p) = tool
        .parse::<ToolKind>()
        .ok()
        .and_then(|t| svc.core.db().get(t, provider_id).ok().flatten())
    {
        let domain = explicit_domain
            .map(|d| d.to_string())
            .unwrap_or_else(|| extract_domain(p.base_url.as_deref().unwrap_or("")));
        let key_opt = svc.core.secrets().get(&p.key_ref).ok();
        (domain, key_fingerprint(&p, key_opt.as_deref()))
    } else {
        let domain = explicit_domain.map(|d| d.to_string()).unwrap_or_else(|| {
            if let Some(err) = &error {
                if let Some(rest) = err.strip_prefix("outbound domain '") {
                    rest.split('\'').next().unwrap_or("unknown").to_string()
                } else {
                    "unknown".to_string()
                }
            } else {
                "unknown".to_string()
            }
        });
        (domain, format!("ref:{provider_id}#unknown"))
    };

    let audit_log = crate::store::db::AuditLog {
        id: 0,
        ts: now_ts,
        client_tool: tool.to_string(),
        client_token_id: format!("token:{tool}"),
        provider_id: provider_id.to_string(),
        upstream_domain,
        upstream_model: model.clone().unwrap_or_default(),
        key_ref,
        status_code: status as u16,
        duration_ms: duration_ms as u64,
        prompt_tokens: usage.prompt_tokens as u64,
        completion_tokens: usage.completion_tokens as u64,
        failover_path: failover_path.map(|s| s.to_string()),
    };

    // Best-effort bookkeeping runs off the request path (see `Database::write_behind`).
    let session_id = session_id.map(str::to_string);
    let tool = tool.to_string();
    let provider_id = provider_id.to_string();
    let model = model.clone();
    let status_ok = status != 0 && status < 400;
    svc.core.db().write_behind(move |db| {
        let _ = db.insert_request_log(&request_log);
        crate::sessions::record_outcome(
            db,
            session_id.as_deref(),
            &tool,
            &provider_id,
            model.as_deref(),
            usage.prompt_tokens,
            usage.completion_tokens,
            usage.cached_prompt_tokens,
            usage.cache_write_tokens,
            status_ok,
        );
        let _ = db.insert_audit_log(&audit_log);
    });
}

// ── Forward pipeline stages ────────────────────────────────────────────────
