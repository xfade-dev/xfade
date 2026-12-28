//! HTTP forward pipeline: routes resolution → body conversion → upstream
//! request → streaming/non-streaming response handling → failover.

use super::auth::{ClientIdentity, ProfileOverride};
use super::circuit_breaker::CircuitBreaker;
use super::robustness;
use super::usage::Usage;
use super::ProxyService;
use crate::models::{Provider, ProviderProtocol, ToolKind};
use crate::store::db::RequestLog;
use axum::{
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, StatusCode, Uri},
    response::Response,
};
use futures::StreamExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

/// Inbound headers never forwarded upstream. Besides hop-by-hop headers this
/// includes every credential-carrying header a client might send: the route's
/// own key is injected afterwards, so a client credential (or a browser
/// cookie) must never reach a provider, least of all one reached via failover.
const STRIP_HEADERS: &[&str] = &[
    "host",
    "content-length",
    "authorization",
    "proxy-authorization",
    "x-api-key",
    "api-key",
    "x-goog-api-key",
    "x-auth-token",
    "cookie",
    "set-cookie",
    "connection",
    "transfer-encoding",
    "anthropic-version",
    "anthropic-beta",
    // Local-only hint for handover context; must not leak a filesystem path.
    "x-xfade-project-root",
    // `reqwest` is built with `default-features = false` (no gzip/brotli/deflate
    // decompression); forwarding client `Accept-Encoding` causes compressed
    // upstream responses that fail pre-commit SSE/JSON parsing.
    "accept-encoding",
];

/// Tail ring buffer size kept while streaming to extract usage at the end (~8KB).
const SSE_TAIL_CAP: usize = 8 * 1024;
const SSE_HEAD_CAP: usize = 8 * 1024;

/// Per-upstream timeout for the aggregated `/v1/models` probe. The shared
/// client has a 120s total timeout, far too long for a model-list poll.
/// 15s: large cold catalogs (e.g. a 500+ model router with a short cache TTL)
/// can take several seconds to answer; 5s silently dropped whole routes.
const MODELS_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Encode a JSON failover trajectory into an ASCII-safe HTTP header value.
/// Non-ASCII characters are `\uXXXX`-escaped (valid JSON + valid HTTP header)
/// so localized upstream error strings never panic `HeaderValue::from_str`.
pub(super) fn failover_header_value(path_json: &str) -> Option<axum::http::HeaderValue> {
    let mut ascii = String::with_capacity(path_json.len());
    for ch in path_json.chars() {
        if ch.is_ascii() && !ch.is_ascii_control() {
            ascii.push(ch);
        } else {
            let mut buf = [0u16; 2];
            for unit in ch.encode_utf16(&mut buf) {
                use std::fmt::Write as _;
                let _ = write!(ascii, "\\u{:04x}", unit);
            }
        }
    }
    axum::http::HeaderValue::from_str(&ascii).ok()
}

mod convert_glue;
mod execute;
mod log;
mod resolve;
mod stream;

use convert_glue::*;
pub use convert_glue::{endpoint_to_inbound_protocol, prepare_body_for_provider};
use execute::*;
use log::*;
use resolve::*;
use stream::*;

/// Resolve the conversation's session and, when enabled, inject a pending
/// handover into the payload. Blocking (SQLite / git); call via `spawn_blocking`.
fn prepare_session(
    svc: &ProxyService,
    endpoint: &'static str,
    headers: &HeaderMap,
    parsed: &mut Option<serde_json::Value>,
    body: &mut Bytes,
) -> (Option<String>, Option<i64>) {
    // Conversation identity: hash the opener (system + first user turn) and
    // reuse the session when the fingerprint matches one started recently.
    let session_id = parsed.as_ref().and_then(|v| {
        let opener = crate::sessions::opener_text(v, endpoint);
        if opener.is_empty() {
            return None;
        }
        let fp = crate::sessions::fingerprint(&opener, endpoint);
        crate::sessions::resolve_session(svc.core.db(), &fp, &opener)
    });

    // Opt-in L3: inject pending handover as user-level data (never system).
    let mut injected_handover: Option<i64> = None;
    let auto_inject = svc
        .core
        .db()
        .handover_auto_inject_enabled()
        .unwrap_or(false);
    if auto_inject {
        let cutoff = crate::sessions::cutoff_rfc3339(crate::sessions::SESSION_STICKY_WINDOW_SECS);
        if let Ok(Some(handover)) = svc
            .core
            .db()
            .find_pending_handover(session_id.as_deref(), &cutoff)
        {
            if let Some(parsed_val) = parsed.as_mut() {
                let header_root = headers
                    .get("x-xfade-project-root")
                    .and_then(|v| v.to_str().ok());
                let root =
                    crate::sessions::handover::resolve_project_root(svc.core.db(), header_root);
                let mut brief = crate::sessions::handover::collect_handover_for(
                    svc.core.db(),
                    &root,
                    crate::sessions::handover::DEFAULT_MAX_DIFF_CHARS,
                    session_id.as_deref(),
                );
                if brief.model.is_none() {
                    brief.model = handover.from_model.clone();
                }
                brief.session_id = session_id.clone();
                let xml = brief
                    .to_injection_xml(handover.from_model.as_deref(), handover.to_model.as_deref());
                if crate::sessions::handover::inject_handover_into_payload(
                    parsed_val, endpoint, &xml,
                ) {
                    if let Ok(new_bytes) = serde_json::to_vec(parsed_val) {
                        *body = Bytes::from(new_bytes);
                    }
                    // Marked only after the upstream accepts the request, so
                    // a failed attempt does not burn the handover.
                    injected_handover = Some(handover.id);
                }
            }
        }
    }
    (session_id, injected_handover)
}

pub async fn handle(
    State(svc): State<Arc<ProxyService>>,
    identity: Option<axum::extract::Extension<ClientIdentity>>,
    profile_ext: Option<axum::extract::Extension<ProfileOverride>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let client_tool = identity.map(|axum::extract::Extension(ClientIdentity(t))| t);
    let token_profile = profile_ext.map(|axum::extract::Extension(ProfileOverride(p))| p);
    let endpoint = endpoint_from_path(uri.path());
    let mut body = body;
    // Parse the body once; model extraction and the session engine share it.
    let mut parsed: Option<serde_json::Value> = serde_json::from_slice(&body).ok();
    let model = parsed
        .as_ref()
        .and_then(|v| v.get("model").and_then(|m| m.as_str()))
        .map(|s| s.to_string())
        .or_else(|| {
            if endpoint == "gemini" || endpoint == "gemini_stream" {
                uri.path()
                    .strip_prefix("/v1beta/models/")
                    .map(|rest| match rest.rsplit_once(':') {
                        Some((m, action)) if !action.is_empty() => m,
                        _ => rest,
                    })
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
            } else {
                None
            }
        });
    // Session resolution and handover injection are synchronous SQLite work
    // (plus git inspection); keep them off the async worker threads.
    let (session_id, injected_handover, parsed, body) = {
        let svc = svc.clone();
        let headers = headers.clone();
        let task = tokio::task::spawn_blocking(move || {
            let (session_id, injected_handover) =
                prepare_session(&svc, endpoint, &headers, &mut parsed, &mut body);
            (session_id, injected_handover, parsed, body)
        });
        match task.await {
            Ok(v) => v,
            Err(e) => {
                eprintln!("[xfade] session preparation task failed: {e}");
                return Response::builder()
                    .status(StatusCode::INTERNAL_SERVER_ERROR)
                    .body(Body::from("internal error"))
                    .unwrap();
            }
        }
    };
    // Precedence: explicit `combo/<profile>[:<model>]` prefix > scoped token
    // (`ProfileOverride`) > global active state. Malformed `combo/...` inputs
    // fail closed locally so they never leak to an upstream provider.
    let (effective_model, profile_override, profile_from_combo) = if model
        .as_deref()
        .is_some_and(|m| m.trim().starts_with("combo/"))
    {
        let raw = model.as_deref().unwrap_or_default();
        match crate::router::profile::parse_combo_model(raw) {
            Some((prof, inner)) => (inner.map(str::to_string), Some(prof.to_string()), true),
            None => {
                let body_json = serde_json::json!({
                    "error": {
                        "code": "invalid_combo_model",
                        "message": format!("invalid combo model '{raw}'; expected combo/<profile> or combo/<profile>:<model>"),
                    }
                });
                return Response::builder()
                    .status(StatusCode::BAD_REQUEST)
                    .header(axum::http::header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body_json.to_string()))
                    .unwrap();
            }
        }
    } else {
        (model, token_profile, false)
    };
    let mut resp = forward_with_failover(
        &svc,
        "POST",
        endpoint,
        &headers,
        &body,
        parsed.as_ref(),
        effective_model,
        session_id.as_deref(),
        client_tool,
        profile_override.as_deref(),
        profile_from_combo,
    )
    .await;
    if let Some(id) = injected_handover {
        if resp.status().is_success() {
            let svc = svc.clone();
            let sid = session_id.clone().unwrap_or_default();
            let _ = tokio::task::spawn_blocking(move || {
                let _ =
                    svc.core
                        .db()
                        .mark_handover_injected(id, &sid, &crate::sessions::now_rfc3339());
            })
            .await;
        }
    }
    // Surface the session id so clients/tools can correlate requests.
    if let Some(sid) = &session_id {
        if let Ok(value) = axum::http::HeaderValue::from_str(sid) {
            resp.headers_mut().insert("x-xfade-session-id", value);
        }
    }
    resp
}

/// One upstream's contribution to the aggregated model catalog.
struct ModelProbe {
    route_id: String,
    models: Vec<serde_json::Value>,
}

/// Fetch and merge `/v1/models` from every configured route. Raw ids are kept
/// when unambiguous; ids exposed by more than one route get a `<route_id>/`
/// prefix so a client-selected id can be mapped back to exactly one provider.
/// Circuit state is deliberately not mutated by these discovery probes.
async fn aggregate_models(
    svc: &ProxyService,
    headers: &HeaderMap,
    client_tool: Option<ToolKind>,
) -> Response {
    let state = svc.routing_state();
    let ResolvedRoutes {
        routes,
        provider_map,
        ..
    } = match resolve_routes(&state, client_tool) {
        Ok(r) => r,
        Err(resp) => return *resp,
    };

    let mut probes = Vec::new();
    for route_id in &routes {
        let Some(provider) =
            resolve_provider(&provider_map, &state.providers, client_tool, route_id)
        else {
            continue;
        };
        if svc.circuit_open(&crate::proxy::circuit_key(provider.tool, &provider.id)) {
            continue;
        }
        let Some(base_url) = provider.base_url.clone() else {
            continue;
        };
        if !matches!(svc.core.is_domain_allowed(&base_url), Ok(true)) {
            continue;
        }
        let auth_key = if provider.is_official() {
            None
        } else {
            svc.resolve_secret(&provider.key_ref)
        };
        let client = svc.client.clone();
        let hdrs = headers.clone();
        let rid = route_id.clone();
        probes.push(async move {
            // Reuse the normal upstream request builder: correct `/v1/models`
            // URL, stripped client auth, injected upstream key, GET no body.
            let outcome = tokio::time::timeout(
                MODELS_PROBE_TIMEOUT,
                try_forward(
                    &client,
                    "GET",
                    &base_url,
                    "models",
                    &hdrs,
                    &[],
                    auth_key.as_deref(),
                ),
            )
            .await;
            let models = match outcome {
                Ok(Ok(resp)) if resp.status().is_success() => {
                    let bytes = resp.bytes().await.unwrap_or_default();
                    serde_json::from_slice::<serde_json::Value>(&bytes)
                        .ok()
                        .and_then(|v| {
                            v["data"].as_array().map(|a| {
                                a.iter()
                                    .filter(|m| m.get("id").and_then(|i| i.as_str()).is_some())
                                    .cloned()
                                    .collect()
                            })
                        })
                        .unwrap_or_default()
                }
                _ => Vec::new(),
            };
            ModelProbe {
                route_id: rid,
                models,
            }
        });
    }

    let results: Vec<ModelProbe> = futures::future::join_all(probes).await;

    // Count how many distinct routes expose each raw id (a route exposing the
    // same id twice still counts once).
    let mut route_counts: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for probe in &results {
        let mut seen = std::collections::HashSet::new();
        for m in &probe.models {
            if let Some(id) = m.get("id").and_then(|i| i.as_str()) {
                if seen.insert(id.to_string()) {
                    *route_counts.entry(id.to_string()).or_insert(0) += 1;
                }
            }
        }
    }

    let mut merged: Vec<serde_json::Value> = Vec::new();
    let mut map = crate::store::db::ModelRoutes::new();
    for probe in &results {
        for m in &probe.models {
            let Some(raw) = m.get("id").and_then(|i| i.as_str()) else {
                continue;
            };
            let ambiguous = route_counts.get(raw).copied().unwrap_or(1) > 1;
            let (exposed, entry) = if ambiguous {
                let exposed = format!("{}/{}", probe.route_id, raw);
                let mut e = m.clone();
                e["id"] = serde_json::Value::String(exposed.clone());
                (exposed, e)
            } else {
                (raw.to_string(), m.clone())
            };
            merged.push(entry);
            map.insert(
                exposed,
                crate::store::db::ModelRoute {
                    route_id: probe.route_id.clone(),
                    upstream_model: raw.to_string(),
                },
            );
        }
    }

    if merged.is_empty() {
        // No usable catalog: degrade to the pre-feature first-success forward
        // and keep the last-known map so existing pinning still works.
        return forward_with_failover(
            svc,
            "GET",
            "models",
            headers,
            &[],
            None,
            None,
            None,
            client_tool,
            None,
            false,
        )
        .await;
    }

    // In models_merge mode: query all configured client model aliases and inject them
    // into the returned catalog list (with owned_by: "xfade").
    // NOTE: Aliases are purposely NOT added to `map` (and stripped from `map` if an upstream
    // happened to advertise a matching model ID), so that client requests using an alias are
    // never locked to a single provider in Stage 2c.
    if let Ok(mappings) = svc.core.db().get_model_mappings() {
        let now_secs = crate::proxy::circuit_breaker::now_secs();
        for alias in mappings.keys() {
            map.remove(alias);
            if let Some(pos) = merged
                .iter()
                .position(|m| m.get("id").and_then(|i| i.as_str()) == Some(alias))
            {
                merged.remove(pos);
            }
            merged.push(serde_json::json!({
                "id": alias,
                "object": "model",
                "created": now_secs,
                "owned_by": "xfade",
                "permission": []
            }));
        }
    }

    let _ = svc.core.db().set_model_routes(&map);

    let body = serde_json::json!({ "object": "list", "data": merged });
    Response::builder()
        .status(StatusCode::OK)
        .header(axum::http::header::CONTENT_TYPE, "application/json")
        .body(Body::from(serde_json::to_vec(&body).unwrap_or_default()))
        .unwrap()
}

pub async fn handle_get(
    State(svc): State<Arc<ProxyService>>,
    identity: Option<axum::extract::Extension<ClientIdentity>>,
    headers: HeaderMap,
) -> Response {
    let client_tool = identity.map(|axum::extract::Extension(ClientIdentity(t))| t);
    // Read from cached RoutingState so `xfade proxy models-merge on/off` takes
    // effect without an extra SQLite lock on every `/v1/models` poll.
    if svc.routing_state().models_merge {
        return aggregate_models(&svc, &headers, client_tool).await;
    }
    forward_with_failover(
        &svc,
        "GET",
        "models",
        &headers,
        &[],
        None,
        None,
        None,
        client_tool,
        None,
        false,
    )
    .await
}

#[cfg(test)]
mod tests;
