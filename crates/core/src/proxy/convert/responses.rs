//! OpenAI `/v1/responses` <-> chat/completions conversion.

use super::*;

// ── OpenAI Responses ↔ Chat Completions conversion ─────────────────────────
//
// Codex speaks the Responses API (`POST /v1/responses`) exclusively (its
// `wire_api = "chat"` mode was removed in 0.155). These functions let a
// Responses client talk to a chat-completions-only upstream through xfade:
//   - `request_responses_to_chat`: Responses request → Chat request.
//   - `response_chat_to_responses` / `stream_chat_to_responses`: Chat
//     response (JSON or SSE) → Responses response (JSON or SSE events).
//
// The event contract matches what Codex consumes
// (codex-api/src/sse/responses.rs): `response.created`,
// `response.output_text.delta`, `response.output_item.done` (message /
// function_call items) and `response.completed` (with `response.usage`).

/// Convert an OpenAI `/v1/responses` request body into a
/// `/v1/chat/completions` request body.
pub fn request_responses_to_chat(body: &[u8], model_override: Option<&str>) -> Result<Bytes> {
    let input: Value = serde_json::from_slice(body)?;
    let obj = input
        .as_object()
        .ok_or_else(|| CoreError::Proxy("responses request body is not a JSON object".into()))?;
    let mut out = Map::new();

    let model = model_override
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| {
            obj.get("model")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        });
    if let Some(m) = model {
        out.insert("model".into(), Value::String(m));
    }

    for key in ["stream", "temperature", "top_p", "parallel_tool_calls"] {
        if let Some(v) = obj.get(key) {
            out.insert(key.into(), v.clone());
        }
    }
    if let Some(v) = obj.get("max_output_tokens") {
        out.insert("max_tokens".into(), v.clone());
    }
    if let Some(v) = obj.get("tool_choice") {
        if v.is_string() || v.is_object() {
            out.insert("tool_choice".into(), v.clone());
        }
    }

    let mut messages: Vec<Value> = Vec::new();
    if let Some(instructions) = obj.get("instructions").and_then(|v| v.as_str()) {
        if !instructions.is_empty() {
            messages.push(json!({"role": "system", "content": instructions}));
        }
    }

    match obj.get("input").cloned().unwrap_or(Value::Null) {
        Value::String(s) => messages.push(json!({"role": "user", "content": s})),
        Value::Array(items) => {
            for item in &items {
                responses_item_to_chat(item, &mut messages);
            }
        }
        Value::Null => {}
        _ => {
            return Err(CoreError::Proxy(
                "responses request 'input' must be a string or array".into(),
            ))
        }
    }
    out.insert("messages".into(), Value::Array(messages));

    if let Some(tools) = obj.get("tools").and_then(|v| v.as_array()) {
        let chat_tools: Vec<Value> = tools
            .iter()
            .filter_map(|t| {
                let name = t.get("name")?.as_str()?;
                let mut f = Map::new();
                f.insert("name".into(), json!(name));
                if let Some(d) = t.get("description") {
                    f.insert("description".into(), d.clone());
                }
                if let Some(p) = t.get("parameters") {
                    f.insert("parameters".into(), p.clone());
                }
                Some(json!({"type": "function", "function": Value::Object(f)}))
            })
            .collect();
        if !chat_tools.is_empty() {
            out.insert("tools".into(), Value::Array(chat_tools));
        }
    }

    Ok(Bytes::from(serde_json::to_vec(&Value::Object(out))?))
}

/// Map one Responses `input` item into chat messages.
/// `reasoning` items (and unknown types) are dropped — they have no
/// chat-completions equivalent.
fn responses_item_to_chat(item: &Value, messages: &mut Vec<Value>) {
    let ty = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
    match ty {
        "message" => {
            let role = item.get("role").and_then(|v| v.as_str()).unwrap_or("user");
            let role = match role {
                "developer" | "system" => "system",
                r => r,
            };
            let text: String = item
                .get("content")
                .and_then(|c| c.as_array())
                .map(|parts| {
                    parts
                        .iter()
                        .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
                        .collect::<Vec<_>>()
                        .join("")
                })
                .unwrap_or_default();
            messages.push(json!({"role": role, "content": text}));
        }
        "function_call" => {
            let call = json!({
                "id": item.get("call_id").and_then(|v| v.as_str()).unwrap_or_default(),
                "type": "function",
                "function": {
                    "name": item.get("name").and_then(|v| v.as_str()).unwrap_or_default(),
                    "arguments": item.get("arguments").and_then(|v| v.as_str()).unwrap_or("{}"),
                }
            });
            // Consecutive function_call items merge into one assistant message.
            match messages.last_mut() {
                Some(Value::Object(m))
                    if m.get("role").and_then(|r| r.as_str()) == Some("assistant")
                        && m.get("tool_calls").is_some() =>
                {
                    if let Some(a) = m.get_mut("tool_calls").and_then(|t| t.as_array_mut()) {
                        a.push(call);
                    }
                }
                _ => messages
                    .push(json!({"role": "assistant", "content": null, "tool_calls": [call]})),
            }
        }
        "function_call_output" => {
            messages.push(json!({
                "role": "tool",
                "tool_call_id": item.get("call_id").and_then(|v| v.as_str()).unwrap_or_default(),
                "content": function_call_output_text(item.get("output")),
            }));
        }
        _ => {}
    }
}

/// Responses `function_call_output.output` is either a plain string or an
/// array of `{type:"output_text"|"input_text", text}` content items.
fn function_call_output_text(output: Option<&Value>) -> String {
    match output {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| p.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join(""),
        Some(Value::Object(o)) => o
            .get("content")
            .and_then(|c| c.as_str())
            .unwrap_or_default()
            .to_string(),
        _ => String::new(),
    }
}

/// Build a Responses `response.completed`-style usage block from a chat
/// usage block (prompt/completion → input/output).
fn responses_usage(usage: &Value) -> Value {
    json!({
        "input_tokens": usage.get("prompt_tokens").and_then(|t| t.as_i64()).unwrap_or(0),
        "output_tokens": usage.get("completion_tokens").and_then(|t| t.as_i64()).unwrap_or(0),
        "total_tokens": usage.get("total_tokens").and_then(|t| t.as_i64()).unwrap_or(0),
    })
}

/// Convert a Chat Completions JSON response body into a Responses API
/// response object.
pub fn response_chat_to_responses(body: &[u8], req_model: &str) -> Result<Bytes> {
    let v: Value = serde_json::from_slice(body)?;
    let id = v
        .get("id")
        .and_then(|x| x.as_str())
        .unwrap_or("resp-xfade")
        .to_string();
    let output = chat_message_to_response_items(&v);
    let resp = json!({
        "id": id,
        "object": "response",
        "status": "completed",
        "model": req_model,
        "output": output,
        "usage": responses_usage(v.get("usage").unwrap_or(&Value::Null)),
    });
    Ok(Bytes::from(serde_json::to_vec(&resp)?))
}

/// Extract the Responses output items (message / function_call) from a chat
/// completion response object (`choices[0].message`).
fn chat_message_to_response_items(v: &Value) -> Vec<Value> {
    let mut output: Vec<Value> = Vec::new();
    let Some(choice) = v
        .get("choices")
        .and_then(|c| c.as_array())
        .and_then(|a| a.first())
    else {
        return output;
    };
    let msg = choice.get("message").cloned().unwrap_or(Value::Null);
    if let Some(t) = msg.get("content").and_then(|c| c.as_str()) {
        if !t.is_empty() {
            output.push(json!({
                "type": "message",
                "id": "msg-xfade-0",
                "role": "assistant",
                "content": [{"type": "output_text", "text": t}],
            }));
        }
    }
    if let Some(tcs) = msg.get("tool_calls").and_then(|t| t.as_array()) {
        for (i, tc) in tcs.iter().enumerate() {
            output.push(json!({
                "type": "function_call",
                "id": format!("fc-xfade-{i}"),
                "call_id": tc.get("id").and_then(|x| x.as_str()).unwrap_or_default(),
                "name": tc.get("function").and_then(|f| f.get("name")).and_then(|n| n.as_str()).unwrap_or_default(),
                "arguments": tc.get("function").and_then(|f| f.get("arguments")).and_then(|a| a.as_str()).unwrap_or("{}"),
            }));
        }
    }
    output
}

/// Streaming state for the Chat → Responses SSE conversion state machine.
#[derive(Debug, Default)]
struct ResponsesStreamState {
    created: bool,
    /// Whether `response.output_item.added` for the assistant message was
    /// emitted (Codex requires it before consuming `output_text.delta`).
    msg_added: bool,
    resp_id: String,
    model: String,
    text: String,
    /// Aggregated tool calls keyed by the OpenAI tool-call index:
    /// (call_id, name, arguments buffer).
    tools: Vec<(usize, String, String, String)>,
    usage: Option<Value>,
    finished: bool,
}

/// Convert a stream of OpenAI chat completion SSE chunks into a stream of
/// Responses API SSE events, mirroring `stream_openai_to_anthropic`.
///
/// An upstream error (mid-stream transport failure) is surfaced as a
/// `response.failed` event so Responses clients (Codex) treat the turn as
/// failed and retry, instead of accepting a truncated message.
pub fn stream_chat_to_responses<S>(
    upstream: S,
    req_model: String,
) -> impl Stream<Item = std::io::Result<Bytes>> + Send + 'static
where
    S: Stream<Item = std::io::Result<Bytes>> + Send + 'static,
{
    struct UnfoldState {
        upstream: std::pin::Pin<Box<dyn Stream<Item = std::io::Result<Bytes>> + Send>>,
        st: ResponsesStreamState,
        pending: std::collections::VecDeque<std::io::Result<Bytes>>,
    }

    let init = UnfoldState {
        upstream: Box::pin(crate::proxy::sse_frame::reframe_sse(
            upstream,
            crate::proxy::sse_frame::SseFraming::Line,
        )),
        st: ResponsesStreamState {
            model: req_model,
            ..Default::default()
        },
        pending: std::collections::VecDeque::new(),
    };

    futures::stream::unfold(init, move |mut st| async move {
        loop {
            if let Some(frame) = st.pending.pop_front() {
                return Some((frame, st));
            }
            use futures::StreamExt;
            match st.upstream.as_mut().next().await {
                None => {
                    if st.st.finished {
                        return None;
                    }
                    for f in chat_to_responses_finish(&mut st.st) {
                        st.pending.push_back(Ok(f));
                    }
                    st.st.finished = true;
                    continue;
                }
                Some(Err(e)) => {
                    // Forward upstream error to caller so robust stream wrapper can handle it
                    st.st.finished = true;
                    return Some((Err(e), st));
                }
                Some(Ok(chunk)) => {
                    let text = String::from_utf8_lossy(&chunk);
                    let frames = parse_openai_sse_frames(&text);
                    let out = process_chat_chunk_responses(&mut st.st, &frames);
                    for f in out {
                        st.pending.push_back(Ok(f));
                    }
                    continue;
                }
            }
        }
    })
}

/// Process one batch of parsed chat chunk JSON values, returning SSE frames.
fn process_chat_chunk_responses(st: &mut ResponsesStreamState, frames: &[Value]) -> Vec<Bytes> {
    let mut out = Vec::new();
    for frame in frames {
        // Ignore anything after the terminal chunk (some gateways send
        // trailing frames past finish_reason).
        if st.finished {
            break;
        }
        if st.resp_id.is_empty() {
            if let Some(id) = frame.get("id").and_then(|v| v.as_str()) {
                st.resp_id = id.to_string();
            }
        }
        if let Some(usage) = frame.get("usage") {
            if usage.is_object() && !usage.as_object().unwrap().is_empty() {
                st.usage = Some(usage.clone());
            }
        }
        let Some(choice) = frame
            .get("choices")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
        else {
            continue;
        };
        let delta = choice.get("delta").cloned().unwrap_or(Value::Null);

        if !st.created {
            st.created = true;
            out.push(sse_event(
                "response.created",
                &json!({"type": "response.created", "response": {"id": st.resp_id}}),
            ));
        }

        // Text deltas.
        if let Some(text) = delta.get("content").and_then(|v| v.as_str()) {
            if !text.is_empty() {
                if !st.msg_added {
                    st.msg_added = true;
                    out.push(sse_event(
                        "response.output_item.added",
                        &json!({
                            "type": "response.output_item.added",
                            "output_index": 0,
                            "item": {"type": "message", "id": "msg-xfade-0", "role": "assistant", "content": [{"type": "output_text", "text": ""}]}
                        }),
                    ));
                }
                st.text.push_str(text);
                out.push(sse_event(
                    "response.output_text.delta",
                    &json!({"type": "response.output_text.delta", "item_id": "msg-xfade-0", "output_index": 0, "content_index": 0, "delta": text}),
                ));
            }
        }

        // Tool call argument fragments (keyed by the OpenAI tool index).
        if let Some(tcs) = delta.get("tool_calls").and_then(|v| v.as_array()) {
            for tc in tcs {
                let index = tc.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let entry = match st.tools.iter_mut().find(|(i, _, _, _)| *i == index) {
                    Some(e) => e,
                    None => {
                        st.tools
                            .push((index, String::new(), String::new(), String::new()));
                        st.tools.last_mut().unwrap()
                    }
                };
                if let Some(id) = tc.get("id").and_then(|v| v.as_str()) {
                    if !id.is_empty() {
                        entry.1 = id.to_string();
                    }
                }
                if let Some(name) = tc
                    .get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(|n| n.as_str())
                {
                    if !name.is_empty() {
                        entry.2 = name.to_string();
                    }
                }
                if let Some(args) = tc
                    .get("function")
                    .and_then(|f| f.get("arguments"))
                    .and_then(|a| a.as_str())
                {
                    entry.3.push_str(args);
                }
            }
        }

        // Terminal chunk.
        if choice
            .get("finish_reason")
            .and_then(|v| v.as_str())
            .is_some()
        {
            out.extend(chat_to_responses_finish(st));
            st.finished = true;
        }
    }
    out
}

/// Emit the terminal Responses events (message/function_call items +
/// `response.completed`). Returns the frames; safe to call once.
fn chat_to_responses_finish(st: &mut ResponsesStreamState) -> Vec<Bytes> {
    let mut out = Vec::new();
    if !st.created {
        st.created = true;
        out.push(sse_event(
            "response.created",
            &json!({"type": "response.created", "response": {"id": st.resp_id}}),
        ));
    }
    if st.finished {
        return out;
    }

    let mut items: Vec<Value> = Vec::new();
    if !st.text.is_empty() {
        items.push(json!({
            "type": "message",
            "id": "msg-xfade-0",
            "role": "assistant",
            "content": [{"type": "output_text", "text": st.text}],
        }));
    }
    for (_, call_id, name, args) in &st.tools {
        items.push(json!({
            "type": "function_call",
            "id": format!("fc-xfade-{}", items.len()),
            "call_id": call_id,
            "name": name,
            "arguments": if args.is_empty() { "{}".to_string() } else { args.clone() },
        }));
    }
    if items.is_empty() {
        // Keep at least one assistant message item so the turn is not empty.
        items.push(json!({
            "type": "message",
            "id": "msg-xfade-0",
            "role": "assistant",
            "content": [{"type": "output_text", "text": ""}],
        }));
    }
    for (output_index, item) in items.iter().enumerate() {
        out.push(sse_event(
            "response.output_item.done",
            &json!({"type": "response.output_item.done", "output_index": output_index, "item": item}),
        ));
    }
    let usage = st
        .usage
        .as_ref()
        .map(responses_usage)
        .unwrap_or_else(|| json!({"input_tokens": 0, "output_tokens": 0, "total_tokens": 0}));
    out.push(sse_event(
        "response.completed",
        &json!({
            "type": "response.completed",
            "response": {
                "id": st.resp_id,
                "model": st.model,
                "status": "completed",
                "output": items,
                "usage": usage,
            }
        }),
    ));
    out
}

/// Convert an OpenAI Chat request body into an OpenAI `/v1/responses` request body.
pub fn request_chat_to_responses(body: &[u8], model_override: Option<&str>) -> Result<Bytes> {
    let input: Value = serde_json::from_slice(body)?;
    let obj = input
        .as_object()
        .ok_or_else(|| CoreError::Proxy("chat request body is not a JSON object".into()))?;

    let mut out = Map::new();

    let model = model_override
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .or_else(|| {
            obj.get("model")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        });
    if let Some(m) = model {
        out.insert("model".into(), Value::String(m));
    }

    for key in ["stream", "temperature", "top_p", "parallel_tool_calls"] {
        if let Some(v) = obj.get(key) {
            out.insert(key.into(), v.clone());
        }
    }
    if let Some(v) = obj
        .get("max_tokens")
        .or_else(|| obj.get("max_output_tokens"))
    {
        out.insert("max_output_tokens".into(), v.clone());
    }
    if let Some(v) = obj.get("tool_choice") {
        out.insert("tool_choice".into(), v.clone());
    }

    let mut responses_input = Vec::new();
    if let Some(messages) = obj.get("messages").and_then(|v| v.as_array()) {
        for msg in messages {
            let role = msg.get("role").and_then(|v| v.as_str()).unwrap_or("user");
            let content = msg.get("content").cloned().unwrap_or(Value::Null);
            match role {
                "system" => {
                    responses_input.push(json!({
                        "role": "system",
                        "content": content,
                    }));
                }
                "assistant" => {
                    if !content.is_null() && content != "" {
                        responses_input.push(json!({
                            "role": "assistant",
                            "content": content,
                        }));
                    }
                    if let Some(tcs) = msg.get("tool_calls").and_then(|v| v.as_array()) {
                        for tc in tcs {
                            let id = tc.get("id").and_then(|v| v.as_str()).unwrap_or("");
                            let name = tc
                                .pointer("/function/name")
                                .and_then(|v| v.as_str())
                                .unwrap_or("");
                            let args = tc
                                .pointer("/function/arguments")
                                .and_then(|v| v.as_str())
                                .unwrap_or("{}");
                            responses_input.push(json!({
                                "type": "function_call",
                                "call_id": id,
                                "name": name,
                                "arguments": args,
                            }));
                        }
                    }
                }
                "tool" => {
                    let call_id = msg
                        .get("tool_call_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    responses_input.push(json!({
                        "type": "function_call_output",
                        "call_id": call_id,
                        "output": content,
                    }));
                }
                _ => {
                    responses_input.push(json!({
                        "role": "user",
                        "content": content,
                    }));
                }
            }
        }
    }
    out.insert("input".into(), Value::Array(responses_input));

    if let Some(tools) = obj.get("tools").and_then(|v| v.as_array()) {
        let mapped_tools: Vec<Value> = tools
            .iter()
            .map(|t| {
                if let Some(f) = t.get("function") {
                    let mut m = Map::new();
                    m.insert("type".into(), Value::String("function".into()));
                    if let Some(name) = f.get("name") {
                        m.insert("name".into(), name.clone());
                    }
                    if let Some(desc) = f.get("description") {
                        m.insert("description".into(), desc.clone());
                    }
                    if let Some(params) = f.get("parameters") {
                        m.insert("parameters".into(), params.clone());
                    }
                    Value::Object(m)
                } else {
                    t.clone()
                }
            })
            .collect();
        out.insert("tools".into(), Value::Array(mapped_tools));
    }

    Ok(Bytes::from(serde_json::to_vec(&Value::Object(out))?))
}

/// Convert an OpenAI Responses JSON response body into a Chat Completions response object.
pub fn response_responses_to_chat(body: &[u8], req_model: &str) -> Result<Bytes> {
    let v: Value = serde_json::from_slice(body)?;
    let id = v
        .get("id")
        .and_then(|x| x.as_str())
        .unwrap_or("chatcmpl-xfade")
        .to_string();
    let model = v
        .get("model")
        .and_then(|x| x.as_str())
        .unwrap_or(req_model)
        .to_string();

    let mut content_parts: Vec<String> = Vec::new();
    let mut tool_calls: Vec<Value> = Vec::new();

    if let Some(output) = v.get("output").and_then(|o| o.as_array()) {
        for item in output {
            let item_type = item.get("type").and_then(|t| t.as_str()).unwrap_or("");
            match item_type {
                "message" => {
                    if let Some(content) = item.get("content") {
                        if let Some(text) = content.as_str() {
                            content_parts.push(text.to_string());
                        } else if let Some(arr) = content.as_array() {
                            for part in arr {
                                if let Some(text) = part.get("text").and_then(|t| t.as_str()) {
                                    content_parts.push(text.to_string());
                                }
                            }
                        }
                    }
                }
                "function_call" => {
                    let call_id = item
                        .get("call_id")
                        .or_else(|| item.get("id"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("");
                    let name = item.get("name").and_then(|s| s.as_str()).unwrap_or("");
                    let args = item
                        .get("arguments")
                        .and_then(|s| s.as_str())
                        .unwrap_or("{}");
                    tool_calls.push(json!({
                        "id": call_id,
                        "type": "function",
                        "function": {
                            "name": name,
                            "arguments": args,
                        }
                    }));
                }
                _ => {}
            }
        }
    }

    let finish_reason = if !tool_calls.is_empty() {
        "tool_calls"
    } else {
        "stop"
    };

    let content_val = if content_parts.is_empty() && !tool_calls.is_empty() {
        Value::Null
    } else {
        Value::String(content_parts.join(""))
    };

    let mut message = Map::new();
    message.insert("role".into(), Value::String("assistant".into()));
    message.insert("content".into(), content_val);
    if !tool_calls.is_empty() {
        message.insert("tool_calls".into(), Value::Array(tool_calls));
    }

    let usage = v
        .get("usage")
        .map(|u| {
            json!({
                "prompt_tokens": u.get("input_tokens").unwrap_or(&json!(0)),
                "completion_tokens": u.get("output_tokens").unwrap_or(&json!(0)),
                "total_tokens": u.get("total_tokens").unwrap_or(&json!(0)),
            })
        })
        .unwrap_or_else(|| {
            json!({
                "prompt_tokens": 0,
                "completion_tokens": 0,
                "total_tokens": 0,
            })
        });

    let resp = json!({
        "id": id,
        "object": "chat.completion",
        "created": 1700000000,
        "model": model,
        "choices": [{
            "index": 0,
            "message": Value::Object(message),
            "finish_reason": finish_reason,
        }],
        "usage": usage,
    });

    Ok(Bytes::from(serde_json::to_vec(&resp)?))
}

#[derive(Debug, Default)]
struct ResponsesToChatStreamState {
    resp_id: String,
    model: String,
    tool_indices: std::collections::HashMap<String, usize>,
    next_tool_index: usize,
    finished: bool,
}

pub fn stream_responses_to_chat<S>(
    upstream: S,
    req_model: String,
) -> impl Stream<Item = std::io::Result<Bytes>> + Send + 'static
where
    S: Stream<Item = std::io::Result<Bytes>> + Send + 'static,
{
    struct UnfoldState {
        upstream: std::pin::Pin<Box<dyn Stream<Item = std::io::Result<Bytes>> + Send>>,
        st: ResponsesToChatStreamState,
        pending: std::collections::VecDeque<std::io::Result<Bytes>>,
    }

    let init = UnfoldState {
        upstream: Box::pin(crate::proxy::sse_frame::reframe_sse(
            upstream,
            crate::proxy::sse_frame::SseFraming::Event,
        )),
        st: ResponsesToChatStreamState {
            resp_id: "chatcmpl-xfade".into(),
            model: req_model,
            ..Default::default()
        },
        pending: std::collections::VecDeque::new(),
    };

    futures::stream::unfold(init, |mut st| async move {
        loop {
            if let Some(chunk) = st.pending.pop_front() {
                return Some((chunk, st));
            }
            if st.st.finished {
                return None;
            }
            use futures::StreamExt;
            match st.upstream.next().await {
                None => {
                    if !st.st.finished {
                        let finish = if st.st.next_tool_index > 0 {
                            "tool_calls"
                        } else {
                            "stop"
                        };
                        st.pending.push_back(Ok(sse_chat_delta(
                            &st.st.resp_id,
                            &st.st.model,
                            json!({}),
                            Some(finish),
                        )));
                        st.pending.push_back(Ok(Bytes::from("data: [DONE]\n\n")));
                        st.st.finished = true;
                    }
                    continue;
                }
                Some(Err(e)) => {
                    st.st.finished = true;
                    return Some((Err(e), st));
                }
                Some(Ok(chunk)) => {
                    let text = String::from_utf8_lossy(&chunk);
                    let events = parse_sse_events(&text);
                    for ev in events {
                        if st.st.finished {
                            break;
                        }
                        process_responses_sse_event(&mut st.st, &ev, &mut st.pending);
                    }
                    continue;
                }
            }
        }
    })
}

fn process_responses_sse_event(
    st: &mut ResponsesToChatStreamState,
    ev: &SseEvent,
    pending: &mut std::collections::VecDeque<std::io::Result<Bytes>>,
) {
    if ev.data == "[DONE]" {
        let finish = if st.next_tool_index > 0 {
            "tool_calls"
        } else {
            "stop"
        };
        pending.push_back(Ok(sse_chat_delta(
            &st.resp_id,
            &st.model,
            json!({}),
            Some(finish),
        )));
        pending.push_back(Ok(Bytes::from("data: [DONE]\n\n")));
        st.finished = true;
        return;
    }

    let Ok(data) = serde_json::from_str::<Value>(&ev.data) else {
        return;
    };

    if let Some(id) = data.get("id").and_then(|v| v.as_str()) {
        st.resp_id = id.to_string();
    } else if let Some(id) = data.pointer("/response/id").and_then(|v| v.as_str()) {
        st.resp_id = id.to_string();
    }

    let event_name = ev.event.as_deref().unwrap_or("");
    match event_name {
        "response.output_item.added" => {
            if let Some(item) = data.get("item").or_else(|| data.get("output_item")) {
                if item.get("type").and_then(|t| t.as_str()) == Some("function_call") {
                    let item_id = item
                        .get("id")
                        .or_else(|| item.get("call_id"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let idx = st.next_tool_index;
                    st.next_tool_index += 1;
                    st.tool_indices.insert(item_id.clone(), idx);
                    pending.push_back(Ok(sse_chat_delta(
                        &st.resp_id,
                        &st.model,
                        json!({
                            "tool_calls": [{
                                "index": idx,
                                "id": item_id,
                                "type": "function",
                                "function": {
                                    "name": name,
                                    "arguments": ""
                                }
                            }]
                        }),
                        None,
                    )));
                }
            }
        }
        "response.function_call_arguments.delta" => {
            let item_id = data.get("item_id").and_then(|v| v.as_str()).unwrap_or("");
            let delta = data.get("delta").and_then(|v| v.as_str()).unwrap_or("");
            let idx = st.tool_indices.get(item_id).copied().unwrap_or(0);
            pending.push_back(Ok(sse_chat_delta(
                &st.resp_id,
                &st.model,
                json!({
                    "tool_calls": [{
                        "index": idx,
                        "function": {
                            "arguments": delta
                        }
                    }]
                }),
                None,
            )));
        }
        "response.output_item.done" => {
            if let Some(item) = data.get("item").or_else(|| data.get("output_item")) {
                if item.get("type").and_then(|t| t.as_str()) == Some("function_call") {
                    let item_id = item
                        .get("id")
                        .or_else(|| item.get("call_id"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    if !st.tool_indices.contains_key(item_id) {
                        let idx = st.next_tool_index;
                        st.next_tool_index += 1;
                        st.tool_indices.insert(item_id.to_string(), idx);
                        let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("");
                        let args = item
                            .get("arguments")
                            .and_then(|v| v.as_str())
                            .unwrap_or("{}");
                        pending.push_back(Ok(sse_chat_delta(
                            &st.resp_id,
                            &st.model,
                            json!({
                                "tool_calls": [{
                                    "index": idx,
                                    "id": item_id,
                                    "type": "function",
                                    "function": {
                                        "name": name,
                                        "arguments": args
                                    }
                                }]
                            }),
                            None,
                        )));
                    }
                }
            }
        }
        "response.content_part.delta" | "response.output_text.delta" => {
            let text = data
                .get("delta")
                .and_then(|v| v.as_str())
                .or_else(|| data.pointer("/delta/text").and_then(|v| v.as_str()))
                .unwrap_or_default();
            if !text.is_empty() {
                pending.push_back(Ok(sse_chat_delta(
                    &st.resp_id,
                    &st.model,
                    json!({
                        "content": text
                    }),
                    None,
                )));
            }
        }
        "response.done" | "response.completed" => {
            let finish = if st.next_tool_index > 0 {
                "tool_calls"
            } else {
                "stop"
            };
            pending.push_back(Ok(sse_chat_delta(
                &st.resp_id,
                &st.model,
                json!({}),
                Some(finish),
            )));
            pending.push_back(Ok(Bytes::from("data: [DONE]\n\n")));
            st.finished = true;
        }
        _ => {}
    }
}
