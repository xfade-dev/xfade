use super::*;

pub(super) fn endpoint_path(endpoint: &str) -> &'static str {
    match endpoint {
        "chat" => "/chat/completions",
        "responses" => "/responses",
        "messages" => "/messages",
        "models" => "/models",
        _ => "/chat/completions",
    }
}

pub(super) fn endpoint_from_path(path: &str) -> &'static str {
    match path {
        "/v1/chat/completions" => "chat",
        "/v1/responses" => "responses",
        "/v1/messages" => "messages",
        "/v1/models" | "/v1beta/models" => "models",
        _ if path.starts_with("/v1beta/models/") && path.contains(":streamGenerateContent") => {
            "gemini_stream"
        }
        _ if path.starts_with("/v1beta/models/") => "gemini",
        _ => "chat",
    }
}

pub(super) fn now_rfc3339() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

/// If this is a chat completion request that asked for streaming but did not
/// already specify `stream_options`, inject `{"stream_options":{"include_usage":true}}`
/// and return the rewritten body. Otherwise return `None` (use the original body).
pub(super) fn maybe_inject_stream_options(endpoint: &str, body: &[u8]) -> Option<Vec<u8>> {
    if endpoint != "chat" {
        return None;
    }
    let mut v: serde_json::Value = serde_json::from_slice(body).ok()?;
    let is_stream = v.get("stream").and_then(|s| s.as_bool()).unwrap_or(false);
    if !is_stream {
        return None;
    }
    if v.get("stream_options").is_some() {
        return None;
    }
    v["stream_options"] = serde_json::json!({"include_usage": true});
    serde_json::to_vec(&v).ok()
}

/// Transform a passthrough body in a single parse: inject
/// `stream_options` for streaming chat requests (usage extraction) and
/// rewrite the top-level `model` field when the route carries a model
/// override. Returns `None` when the body needs no change, so the original
/// bytes are forwarded untouched.
///
/// The model rewrite is what makes model overrides work on the
/// chat→chat passthrough path (local MLX/Ollama runtimes) — the convert
/// path applies overrides during protocol conversion, passthrough needs
/// this shallow rewrite.
pub(super) fn transform_passthrough_body(
    endpoint: &str,
    body: &[u8],
    model_override: Option<&str>,
) -> Option<Vec<u8>> {
    if endpoint != "chat" && model_override.is_none() {
        return None;
    }
    let mut v: serde_json::Value = serde_json::from_slice(body).ok()?;
    let mut changed = false;

    if endpoint == "chat" {
        let is_stream = v.get("stream").and_then(|s| s.as_bool()).unwrap_or(false);
        if is_stream && v.get("stream_options").is_none() {
            v["stream_options"] = serde_json::json!({"include_usage": true});
            changed = true;
        }
    }

    if let Some(m) = model_override {
        // Only rewrite when the body already carries a model field: a
        // model-less body (unusual for chat APIs) is forwarded as-is.
        if v.get("model").is_some() && v.get("model").and_then(|x| x.as_str()) != Some(m) {
            v["model"] = serde_json::Value::String(m.to_string());
            changed = true;
        }
    }

    if !changed {
        return None;
    }
    serde_json::to_vec(&v).ok()
}

/// Build the outgoing reqwest request (without sending) for a given upstream.
pub(super) fn build_upstream_request(
    client: &reqwest::Client,
    method: &str,
    base_url: &str,
    endpoint: &str,
    headers: &HeaderMap,
    body: &[u8],
    auth_key: Option<&str>,
) -> reqwest::RequestBuilder {
    let is_gemini_target = endpoint.starts_with("/v1beta/");
    let url = if is_gemini_target {
        let base = base_url.trim_end_matches('/');
        let base = base.strip_suffix("/v1").unwrap_or(base);
        format!("{base}{endpoint}")
    } else {
        let base = crate::adapters::with_v1_if_bare_host(base_url);
        format!("{}{}", base, endpoint_path(endpoint))
    };

    let mut req = match method {
        "GET" => client.get(&url),
        _ => client.post(&url),
    };

    let is_anthropic_target = endpoint == "messages" || endpoint == "/v1/messages";
    for (name, value) in headers.iter() {
        let name_str = name.as_str().to_lowercase();
        if !STRIP_HEADERS.contains(&name_str.as_str())
            || (is_anthropic_target && name_str == "anthropic-beta")
        {
            if let Ok(v) = value.to_str() {
                req = req.header(name.as_str(), v);
            }
        }
    }

    if let Some(key) = auth_key {
        if is_gemini_target {
            req = req.header("x-goog-api-key", key);
        } else {
            req = req.header("Authorization", format!("Bearer {key}"));
            if endpoint == "messages" || endpoint == "/v1/messages" {
                req = req.header("x-api-key", key);
                req = req.header("anthropic-version", "2023-06-01");
            }
        }
    }

    if method != "GET" {
        req = req.body(body.to_vec());
    }

    req
}

/// Send the upstream request and return the raw reqwest response so the caller
/// can decide whether to consume the body as bytes (non-stream) or stream it.
pub(super) async fn try_forward(
    client: &reqwest::Client,
    method: &str,
    base_url: &str,
    endpoint: &str,
    headers: &HeaderMap,
    body: &[u8],
    auth_key: Option<&str>,
) -> std::result::Result<reqwest::Response, String> {
    let req = build_upstream_request(client, method, base_url, endpoint, headers, body, auth_key);
    req.send().await.map_err(|e| e.to_string())
}

/// Whether the upstream response is a streaming SSE response, based on its
/// content-type header containing `text/event-stream`.
pub(super) fn is_stream_response(resp: &reqwest::Response) -> bool {
    resp.headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|ct| ct.contains("text/event-stream"))
        .unwrap_or(false)
}

/// Text of the last user message, for intent classification.
///
/// chat/messages take the last `role=="user"` entry of `messages`;
/// responses takes the last user item of `input`. Content may be a plain
/// string or an array of typed blocks. Huge prompts are truncated to keep
/// classification cheap.
pub(super) fn extract_prompt_text(body: &serde_json::Value, endpoint: &str) -> String {
    let messages = match endpoint {
        "responses" => body.get("input").and_then(|i| i.as_array()),
        // chat + messages share the `messages[].content` shape.
        _ => body.get("messages").and_then(|m| m.as_array()),
    };
    let last_user = messages
        .and_then(|msgs| {
            msgs.iter()
                .rev()
                .find(|m| m.get("role").and_then(|r| r.as_str()) == Some("user"))
        })
        .and_then(|m| m.get("content"));
    match last_user {
        Some(c) => {
            let text = crate::sessions::content_text(c);
            // Cap at 4KB: keyword classification only needs the ask itself,
            // and multi-MB contexts (agentic transcripts) must not pay for it.
            text.chars().take(4096).collect()
        }
        None => String::new(),
    }
}

/// Extract the domain/host from a URL string.
pub(super) fn extract_domain(url_str: &str) -> String {
    if let Ok(url) = reqwest::Url::parse(url_str) {
        url.host_str().unwrap_or("unknown").to_string()
    } else {
        url_str
            .split("://")
            .nth(1)
            .unwrap_or(url_str)
            .split('/')
            .next()
            .unwrap_or("unknown")
            .split(':')
            .next()
            .unwrap_or("unknown")
            .to_string()
    }
}

/// Compute a privacy-safe key fingerprint for audit logging (never logs raw secret).
pub(super) fn key_fingerprint(provider: &crate::models::Provider, key_opt: Option<&str>) -> String {
    match key_opt {
        Some(k) if !k.is_empty() => {
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(k.as_bytes());
            let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
            format!("ref:{}#sha256:{}", provider.id, hex)
        }
        _ => format!("ref:{}#none", provider.id),
    }
}

#[cfg(test)]
/// Prepared request bodies for both paths (result of `prepare_bodies`).
pub(super) struct PreparedBodies {
    pub(super) converted_body: Option<Vec<u8>>,
    pub(super) passthrough_body: Option<Vec<u8>>,
    pub(super) convert_path: bool,
}

#[cfg(test)]
/// Prepare the request body for conversion or passthrough paths.
/// Returns a `PreparedBodies` on success, or an error response.
/// The returned `Vec<u8>` values are owned to avoid lifetime issues with temporary buffers.
pub(super) fn prepare_bodies(
    endpoint: &str,
    target_protocol: &str,
    body: &[u8],
    model_override: Option<&str>,
) -> Result<PreparedBodies, Box<Response>> {
    let convert_path =
        (endpoint == "messages" || endpoint == "responses") && target_protocol == "chat";

    // Build converted request body (Anthropic/Responses → OpenAI chat).
    let converted_body: Option<Vec<u8>> = if convert_path {
        let converted = match endpoint {
            "responses" => crate::proxy::convert::request_responses_to_chat(body, model_override),
            _ => crate::proxy::convert::request_anthropic_to_openai(body, model_override),
        };
        match converted {
            Ok(b) => {
                // Inject stream_options if needed.
                let injected = maybe_inject_stream_options("chat", &b);
                Some(injected.unwrap_or_else(|| b.to_vec()))
            }
            Err(e) => {
                return Err(Box::new(
                    Response::builder()
                        .status(StatusCode::BAD_REQUEST)
                        .body(format!("convert request: {e}").into())
                        .unwrap(),
                ));
            }
        }
    } else {
        None
    };

    // Passthrough body: stream_options injection + shallow model rewrite
    // (single parse). Skipped on the convert path, where only the
    // converted body is ever sent.
    let passthrough_body: Option<Vec<u8>> = if convert_path {
        None
    } else {
        transform_passthrough_body(endpoint, body, model_override)
    };

    Ok(PreparedBodies {
        converted_body,
        passthrough_body,
        convert_path,
    })
}

/// Map client inbound endpoint string to its corresponding ProviderProtocol.
pub fn endpoint_to_inbound_protocol(endpoint: &str) -> ProviderProtocol {
    match endpoint {
        "messages" | "/v1/messages" => ProviderProtocol::Messages,
        "responses" | "/v1/responses" => ProviderProtocol::Responses,
        "gemini" | "gemini_stream" => ProviderProtocol::Gemini,
        _ => ProviderProtocol::Chat,
    }
}

/// Prepare the request body and determine target endpoint for a specific provider.
/// Resolves differences between client inbound protocol and provider outbound protocol.
pub fn prepare_body_for_provider(
    endpoint: &str,
    provider: &Provider,
    original_body: &[u8],
    model_override: Option<&str>,
) -> Result<(&'static str, Vec<u8>), Box<Response>> {
    if endpoint == "models" {
        return Ok(("models", original_body.to_vec()));
    }

    let inbound_proto = endpoint_to_inbound_protocol(endpoint);
    let outbound_proto = provider.protocol;
    let inbound_stream = endpoint == "gemini_stream"
        || serde_json::from_slice::<serde_json::Value>(original_body)
            .ok()
            .and_then(|v| v.get("stream").and_then(|s| s.as_bool()))
            .unwrap_or(false);

    let target_endpoint = match outbound_proto {
        ProviderProtocol::Chat => "chat",
        ProviderProtocol::Messages => "messages",
        ProviderProtocol::Responses => "responses",
        ProviderProtocol::Gemini => "gemini",
    };

    if inbound_proto == outbound_proto {
        let transformed = transform_passthrough_body(endpoint, original_body, model_override)
            .unwrap_or_else(|| original_body.to_vec());
        return Ok((target_endpoint, transformed));
    }

    // Heterogeneous transcoding: Canonical Chat IR hub-and-spoke
    let converted: crate::error::Result<Vec<u8>> = match (inbound_proto, outbound_proto) {
        (ProviderProtocol::Messages, ProviderProtocol::Chat) => {
            crate::proxy::convert::request_anthropic_to_openai(original_body, model_override)
                .map(|b| maybe_inject_stream_options("chat", &b).unwrap_or_else(|| b.to_vec()))
        }
        (ProviderProtocol::Messages, ProviderProtocol::Responses) => {
            crate::proxy::convert::request_anthropic_to_openai(original_body, None)
                .and_then(|chat_bytes| {
                    crate::proxy::convert::request_chat_to_responses(&chat_bytes, model_override)
                })
                .map(|b| b.to_vec())
        }
        (ProviderProtocol::Messages, ProviderProtocol::Gemini) => {
            crate::proxy::convert::request_anthropic_to_openai(original_body, None)
                .and_then(|chat_bytes| {
                    crate::proxy::convert::request_chat_to_gemini(&chat_bytes, model_override)
                })
                .map(|b| b.to_vec())
        }
        (ProviderProtocol::Responses, ProviderProtocol::Chat) => {
            crate::proxy::convert::request_responses_to_chat(original_body, model_override)
                .map(|b| maybe_inject_stream_options("chat", &b).unwrap_or_else(|| b.to_vec()))
        }
        (ProviderProtocol::Responses, ProviderProtocol::Messages) => {
            crate::proxy::convert::request_responses_to_chat(original_body, None)
                .and_then(|chat_bytes| {
                    crate::proxy::convert::request_chat_to_anthropic(&chat_bytes, model_override)
                })
                .map(|b| b.to_vec())
        }
        (ProviderProtocol::Responses, ProviderProtocol::Gemini) => {
            crate::proxy::convert::request_responses_to_chat(original_body, None)
                .and_then(|chat_bytes| {
                    crate::proxy::convert::request_chat_to_gemini(&chat_bytes, model_override)
                })
                .map(|b| b.to_vec())
        }
        (ProviderProtocol::Chat, ProviderProtocol::Messages) => {
            crate::proxy::convert::request_chat_to_anthropic(original_body, model_override)
                .map(|b| b.to_vec())
        }
        (ProviderProtocol::Chat, ProviderProtocol::Responses) => {
            crate::proxy::convert::request_chat_to_responses(original_body, model_override)
                .map(|b| b.to_vec())
        }
        (ProviderProtocol::Chat, ProviderProtocol::Gemini) => {
            crate::proxy::convert::request_chat_to_gemini(original_body, model_override)
                .map(|b| b.to_vec())
        }
        (ProviderProtocol::Gemini, ProviderProtocol::Chat) => {
            crate::proxy::convert::request_gemini_to_chat(
                original_body,
                model_override,
                inbound_stream,
            )
            .map(|b| maybe_inject_stream_options("chat", &b).unwrap_or_else(|| b.to_vec()))
        }
        (ProviderProtocol::Gemini, ProviderProtocol::Messages) => {
            crate::proxy::convert::request_gemini_to_chat(original_body, None, inbound_stream)
                .and_then(|chat_bytes| {
                    crate::proxy::convert::request_chat_to_anthropic(&chat_bytes, model_override)
                })
                .map(|b| b.to_vec())
        }
        (ProviderProtocol::Gemini, ProviderProtocol::Responses) => {
            crate::proxy::convert::request_gemini_to_chat(original_body, None, inbound_stream)
                .and_then(|chat_bytes| {
                    crate::proxy::convert::request_chat_to_responses(&chat_bytes, model_override)
                })
                .map(|b| b.to_vec())
        }
        _ => unreachable!(),
    };

    match converted {
        Ok(body) => Ok((target_endpoint, body)),
        Err(e) => Err(Box::new(
            Response::builder()
                .status(StatusCode::BAD_REQUEST)
                .body(format!("convert request: {e}").into())
                .unwrap(),
        )),
    }
}
