//! Protocol conversion between the client-facing protocols (OpenAI chat,
//! Anthropic messages, OpenAI responses, Gemini).
//!
//! - [`anthropic`]: Anthropic messages <-> chat completions (requests,
//!   responses, and the streaming state machines in both directions).
//! - [`responses`]: OpenAI responses <-> chat completions, for clients such as
//!   Codex talking to chat-only upstreams (and the reverse).
//! - Gemini conversions live in `convert_gemini` and are re-exported here.
//!
//! Shared SSE parsing and error-body transcoding stay in this file. Streaming
//! converters read their upstream through `sse_frame::reframe_sse`, so they
//! always parse whole lines/events.

pub use super::convert_gemini::{
    request_chat_to_gemini, request_gemini_to_chat, response_chat_to_gemini,
    response_gemini_to_chat, stream_chat_to_gemini, stream_gemini_to_chat,
};
use crate::error::{CoreError, Result};
use crate::models::ProviderProtocol;
use axum::body::Bytes;
use futures::Stream;
use serde_json::{json, Map, Value};

mod anthropic;
mod responses;
#[cfg(test)]
mod tests;

pub use anthropic::*;
pub use responses::*;

/// Build an Anthropic SSE event frame: `event: <type>\ndata: <json>\n\n`.
fn sse_event(event_type: &str, data: &Value) -> Bytes {
    let data_str = serde_json::to_string(data).unwrap_or_else(|_| "{}".to_string());
    let frame = format!("event: {event_type}\ndata: {data_str}\n\n");
    Bytes::from(frame)
}

/// Parse one or more `data: <json>\n\n` frames from a chunk into JSON values.
/// Ignores `data: [DONE]` and malformed lines.
fn parse_openai_sse_frames(text: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("data:") {
            let rest = rest.trim();
            if rest == "[DONE]" || rest.is_empty() {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(rest) {
                out.push(v);
            }
        }
    }
    out
}

#[derive(Debug, Clone)]
struct SseEvent {
    event: Option<String>,
    data: String,
}

/// Resolve the logical SSE event name for a parsed event frame.
///
/// Prefers an explicit, non-generic SSE `event:` header (ignoring empty values
/// and the default `"message"` event name) and falls back to the JSON payload's
/// `"type"` field when `event:` is absent or generic.
fn resolve_sse_event_name<'a>(ev: &'a SseEvent, data: &'a Value) -> &'a str {
    ev.event
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "message")
        .or_else(|| data.get("type").and_then(|v| v.as_str()))
        .unwrap_or("")
}

fn parse_sse_events(text: &str) -> Vec<SseEvent> {
    let mut events = Vec::new();
    let mut current_event: Option<String> = None;
    let mut current_data = Vec::new();

    for line in text.lines() {
        let line = line.trim_end();
        if line.is_empty() {
            if !current_data.is_empty() || current_event.is_some() {
                events.push(SseEvent {
                    event: current_event.take(),
                    data: current_data.join("\n"),
                });
                current_data.clear();
            }
        } else if let Some(ev) = line.strip_prefix("event:") {
            current_event = Some(ev.trim().to_string());
        } else if let Some(d) = line.strip_prefix("data:") {
            current_data.push(d.trim().to_string());
        }
    }
    if !current_data.is_empty() || current_event.is_some() {
        events.push(SseEvent {
            event: current_event,
            data: current_data.join("\n"),
        });
    }
    events
}

fn sse_chat_chunk(
    id: &str,
    model: &str,
    delta: Value,
    finish_reason: Option<&str>,
    usage: Option<Value>,
) -> Bytes {
    let mut payload = json!({
        "id": id,
        "object": "chat.completion.chunk",
        "created": 1700000000,
        "model": model,
        "choices": [{
            "index": 0,
            "delta": delta,
            "finish_reason": finish_reason
        }]
    });
    if let Some(u) = usage {
        payload["usage"] = u;
    }
    Bytes::from(format!(
        "data: {}\n\n",
        serde_json::to_string(&payload).unwrap()
    ))
}

fn sse_chat_delta(id: &str, model: &str, delta: Value, finish_reason: Option<&str>) -> Bytes {
    sse_chat_chunk(id, model, delta, finish_reason, None)
}

pub(super) fn extract_sse_error_fields<'a>(
    data: &'a Value,
    default_msg: &'a str,
) -> (&'a str, &'a str, Value) {
    let err_obj = data
        .pointer("/response/error")
        .or_else(|| data.get("error"))
        .unwrap_or(data);
    let message = err_obj
        .get("message")
        .and_then(|v| v.as_str())
        .or_else(|| data.get("message").and_then(|v| v.as_str()))
        .unwrap_or(default_msg);
    let err_type = err_obj
        .get("type")
        .or_else(|| err_obj.get("status"))
        .and_then(|v| v.as_str())
        .unwrap_or("upstream_error");
    let code = err_obj.get("code").cloned().unwrap_or(Value::Null);
    (message, err_type, code)
}

pub(super) fn sse_chat_error_frames(data: &Value, default_msg: &str) -> [Bytes; 2] {
    let (message, err_type, code) = extract_sse_error_fields(data, default_msg);
    let payload = json!({
        "error": {
            "message": message,
            "type": err_type,
            "code": code,
        }
    });
    [
        Bytes::from(format!(
            "data: {}\n\n",
            serde_json::to_string(&payload).unwrap()
        )),
        Bytes::from_static(b"data: [DONE]\n\n"),
    ]
}

/// Transcode raw upstream error JSON bytes into the client's expected protocol error format.
pub fn transcode_error_body(
    raw_bytes: &[u8],
    from: ProviderProtocol,
    to: ProviderProtocol,
) -> Vec<u8> {
    if from == to {
        return raw_bytes.to_vec();
    }
    let val: Value = serde_json::from_slice(raw_bytes).unwrap_or_else(|_| {
        let msg = String::from_utf8_lossy(raw_bytes);
        json!({"error": {"message": msg, "type": "api_error"}})
    });

    let message = val
        .pointer("/error/message")
        .or_else(|| val.pointer("/error/msg"))
        .or_else(|| val.pointer("/message"))
        .and_then(|v| v.as_str())
        .unwrap_or("Upstream error");

    let err_type = val
        .pointer("/error/type")
        .or_else(|| val.pointer("/type"))
        .and_then(|v| v.as_str())
        .unwrap_or("api_error");

    match to {
        ProviderProtocol::Messages => serde_json::to_vec(&json!({
            "type": "error",
            "error": {
                "type": err_type,
                "message": message,
            }
        }))
        .unwrap_or_else(|_| raw_bytes.to_vec()),
        ProviderProtocol::Chat => serde_json::to_vec(&json!({
            "error": {
                "message": message,
                "type": err_type,
                "code": Value::Null,
            }
        }))
        .unwrap_or_else(|_| raw_bytes.to_vec()),
        ProviderProtocol::Responses => serde_json::to_vec(&json!({
            "error": {
                "message": message,
                "type": err_type,
            }
        }))
        .unwrap_or_else(|_| raw_bytes.to_vec()),
        ProviderProtocol::Gemini => serde_json::to_vec(&json!({
            "error": {
                "code": 500,
                "message": message,
                "status": "INTERNAL",
            }
        }))
        .unwrap_or_else(|_| raw_bytes.to_vec()),
    }
}
