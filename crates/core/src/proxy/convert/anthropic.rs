//! Anthropic `/v1/messages` <-> OpenAI chat/completions conversion (requests,
//! responses and the streaming state machines in both directions).

use super::*;

/// Convert an Anthropic `/v1/messages` request body into an OpenAI
/// `/v1/chat/completions` request body.
///
/// Behavior (see spec §3 request side):
/// - `system` (string or content-block array) → first `{role:"system", content:<joined text>}` message
/// - `messages[].content` blocks:
///   - text → content string (single block) or array part (multi block)
///   - image → `{type:"image_url", image_url:{url:<data URI>}}` part (passthrough)
///   - tool_use (assistant) → `tool_calls:[{id, type:"function", function:{name, arguments:<JSON string>}}]`
///   - tool_result (user) → split into `{role:"tool", tool_call_id, content}` message
/// - `tools[]` (input_schema) → `tools[]` (`{type:"function", function:{name, description, parameters}}`)
/// - `tool_choice`: `{type:"auto"}`→`"auto"`; `{type:"any"}`→`"required"`; `{type:"tool", name}`→`{type:"function", function:{name}}`
/// - `max_tokens`/`temperature`/`top_p`/`stream` passthrough
/// - `model`: override if provided, else passthrough
/// - thinking blocks are dropped
pub fn request_anthropic_to_openai(body: &[u8], model_override: Option<&str>) -> Result<Bytes> {
    let input: Value = serde_json::from_slice(body)?;
    let obj = input
        .as_object()
        .ok_or_else(|| CoreError::Proxy("anthropic request body is not a JSON object".into()))?;

    let mut out = Map::new();

    // model: override or passthrough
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

    // passthrough fields
    for key in ["max_tokens", "temperature", "top_p", "stream"] {
        if let Some(v) = obj.get(key) {
            out.insert(key.into(), v.clone());
        }
    }

    // messages: build output messages array, prepending system if present
    let mut out_messages: Vec<Value> = Vec::new();

    if let Some(system) = obj.get("system") {
        let system_text = system_to_text(system);
        if !system_text.is_empty() {
            out_messages.push(json!({"role": "system", "content": system_text}));
        }
    }

    let in_messages = obj
        .get("messages")
        .and_then(|v| v.as_array())
        .ok_or_else(|| CoreError::Proxy("anthropic request missing messages array".into()))?;

    for msg in in_messages {
        let role = msg
            .get("role")
            .and_then(|v| v.as_str())
            .ok_or_else(|| CoreError::Proxy("message missing role".into()))?;
        let content = msg.get("content");
        match role {
            "assistant" => {
                out_messages.push(convert_assistant_message(role, content)?);
            }
            "user" => {
                convert_user_message(content, &mut out_messages)?;
            }
            _ => {
                // other roles: passthrough content as-is if string, else best-effort
                let content_val = content.cloned().unwrap_or(Value::Null);
                out_messages.push(json!({"role": role, "content": content_val}));
            }
        }
    }

    out.insert("messages".into(), Value::Array(out_messages));

    // tools
    if let Some(tools) = obj.get("tools").and_then(|v| v.as_array()) {
        let out_tools: Vec<Value> = tools.iter().map(convert_tool_def).collect();
        out.insert("tools".into(), Value::Array(out_tools));
    }

    // tool_choice
    if let Some(tc) = obj.get("tool_choice") {
        if let Some(converted) = convert_tool_choice(tc) {
            out.insert("tool_choice".into(), converted);
        }
    }

    let bytes = serde_json::to_vec(&Value::Object(out))?;
    Ok(Bytes::from(bytes))
}

/// Join an Anthropic `system` field (string or array of content blocks) into a
/// single text string for the OpenAI system message.
fn system_to_text(system: &Value) -> String {
    match system {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => {
            let mut parts: Vec<String> = Vec::new();
            for b in blocks {
                if let Some(t) = b.get("text").and_then(|v| v.as_str()) {
                    parts.push(t.to_string());
                }
            }
            parts.join("\n")
        }
        _ => String::new(),
    }
}

/// Convert an Anthropic assistant message's content into an OpenAI assistant
/// message. Text blocks become `content` (string or array); `tool_use` blocks
/// become `tool_calls`; `thinking` blocks are dropped.
fn convert_assistant_message(role: &str, content: Option<&Value>) -> Result<Value> {
    let Some(content) = content else {
        return Ok(json!({"role": role, "content": ""}));
    };

    // String content → passthrough.
    if let Some(s) = content.as_str() {
        return Ok(json!({"role": role, "content": s}));
    }

    let blocks = content
        .as_array()
        .ok_or_else(|| CoreError::Proxy("assistant content must be string or array".into()))?;

    let mut text_parts: Vec<String> = Vec::new();
    let mut tool_calls: Vec<Value> = Vec::new();

    for b in blocks {
        let btype = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match btype {
            "text" => {
                if let Some(t) = b.get("text").and_then(|v| v.as_str()) {
                    text_parts.push(t.to_string());
                }
            }
            "tool_use" => {
                let id = b
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let name = b
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let input = b
                    .get("input")
                    .cloned()
                    .unwrap_or(Value::Object(Default::default()));
                let arguments = serde_json::to_string(&input).unwrap_or_else(|_| "{}".to_string());
                tool_calls.push(json!({
                    "id": id,
                    "type": "function",
                    "function": {"name": name, "arguments": arguments}
                }));
            }
            "thinking" => {
                // drop
            }
            _ => {
                // unknown block: drop
            }
        }
    }

    let mut msg = Map::new();
    msg.insert("role".into(), Value::String(role.to_string()));

    if tool_calls.is_empty() {
        // text-only: use string content when single part, else array of parts
        if text_parts.len() == 1 {
            msg.insert(
                "content".into(),
                Value::String(text_parts.into_iter().next().unwrap()),
            );
        } else if text_parts.is_empty() {
            msg.insert("content".into(), Value::String(String::new()));
        } else {
            let parts: Vec<Value> = text_parts
                .into_iter()
                .map(|t| json!({"type": "text", "text": t}))
                .collect();
            msg.insert("content".into(), Value::Array(parts));
        }
    } else {
        // With tool_calls, OpenAI expects content to be null or a string.
        if text_parts.is_empty() {
            msg.insert("content".into(), Value::Null);
        } else {
            msg.insert("content".into(), Value::String(text_parts.join("\n")));
        }
        msg.insert("tool_calls".into(), Value::Array(tool_calls));
    }

    Ok(Value::Object(msg))
}

/// Convert an Anthropic user message's content. A user message may contain
/// text/image blocks (kept as a user message with array content) and
/// `tool_result` blocks (each split into its own `{role:"tool", ...}` message).
fn convert_user_message(content: Option<&Value>, out_messages: &mut Vec<Value>) -> Result<()> {
    let Some(content) = content else {
        out_messages.push(json!({"role": "user", "content": ""}));
        return Ok(());
    };

    // String content → user message with string content.
    if let Some(s) = content.as_str() {
        out_messages.push(json!({"role": "user", "content": s}));
        return Ok(());
    }

    let blocks = content
        .as_array()
        .ok_or_else(|| CoreError::Proxy("user content must be string or array".into()))?;

    let mut parts: Vec<Value> = Vec::new();
    let mut had_tool_result = false;

    for b in blocks {
        let btype = b.get("type").and_then(|v| v.as_str()).unwrap_or("");
        match btype {
            "text" => {
                if let Some(t) = b.get("text").and_then(|v| v.as_str()) {
                    parts.push(json!({"type": "text", "text": t}));
                }
            }
            "image" => {
                // Anthropic image block: {source: {type:"base64", media_type, data}}
                let url = anthropic_image_to_data_uri(b);
                parts.push(json!({"type": "image_url", "image_url": {"url": url}}));
            }
            "tool_result" => {
                had_tool_result = true;
                let tool_call_id = b
                    .get("tool_use_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let content_text = tool_result_content_to_text(b.get("content"));
                out_messages.push(json!({
                    "role": "tool",
                    "tool_call_id": tool_call_id,
                    "content": content_text,
                }));
            }
            "thinking" => {
                // drop
            }
            _ => {
                // unknown: drop
            }
        }
    }

    // Emit a user message for any non-tool_result parts collected.
    if !parts.is_empty() {
        // If only one text part and no tool_result, simplify to string content.
        if parts.len() == 1 && !had_tool_result {
            if let Some(t) = parts[0]
                .get("text")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
            {
                out_messages.push(json!({"role": "user", "content": t}));
                return Ok(());
            }
        }
        out_messages.push(json!({"role": "user", "content": Value::Array(parts)}));
    } else if !had_tool_result {
        // No parts and no tool_result: emit empty user message to preserve message.
        out_messages.push(json!({"role": "user", "content": ""}));
    }

    Ok(())
}

/// Build a data URI from an Anthropic image block's `source` field.
/// Supports `type:"base64"` sources (most common); falls back to empty string.
fn anthropic_image_to_data_uri(block: &Value) -> String {
    let source = match block.get("source") {
        Some(s) => s,
        None => return String::new(),
    };
    let stype = source.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if stype == "base64" {
        let media_type = source
            .get("media_type")
            .and_then(|v| v.as_str())
            .unwrap_or("image/png");
        let data = source.get("data").and_then(|v| v.as_str()).unwrap_or("");
        format!("data:{media_type};base64,{data}")
    } else if stype == "url" {
        source
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    } else {
        String::new()
    }
}

/// Flatten an Anthropic `tool_result.content` field (string or array of
/// content blocks) into a single text string for the OpenAI tool message.
fn tool_result_content_to_text(content: Option<&Value>) -> String {
    let Some(content) = content else {
        return String::new();
    };
    if let Some(s) = content.as_str() {
        return s.to_string();
    }
    if let Some(arr) = content.as_array() {
        let mut parts: Vec<String> = Vec::new();
        for b in arr {
            if let Some(t) = b.get("text").and_then(|v| v.as_str()) {
                parts.push(t.to_string());
            }
        }
        return parts.join("\n");
    }
    String::new()
}

/// Convert an Anthropic tool definition to the OpenAI function-tool shape.
fn convert_tool_def(tool: &Value) -> Value {
    let name = tool
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let description = tool
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let parameters = tool
        .get("input_schema")
        .cloned()
        .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
    json!({
        "type": "function",
        "function": {
            "name": name,
            "description": description,
            "parameters": parameters,
        }
    })
}

/// Convert an Anthropic `tool_choice` to the OpenAI `tool_choice` value.
/// Returns `None` to omit the field (e.g. unsupported shape).
fn convert_tool_choice(tc: &Value) -> Option<Value> {
    if let Some(s) = tc.as_str() {
        // Some clients send plain strings; pass through.
        return Some(Value::String(s.to_string()));
    }
    let ttype = tc.get("type").and_then(|v| v.as_str())?;
    match ttype {
        "auto" => Some(Value::String("auto".into())),
        "any" => Some(Value::String("required".into())),
        "tool" => {
            let name = tc.get("name").and_then(|v| v.as_str()).unwrap_or("");
            Some(json!({"type": "function", "function": {"name": name}}))
        }
        _ => None,
    }
}

// ===================== Response side (OpenAI → Anthropic) =====================

/// Convert an OpenAI non-streaming chat completion response body into an
/// Anthropic `/v1/messages` non-streaming response body.
///
/// Behavior (see spec §3 response side, non-streaming):
/// - `choices[0].message.content` → `content[0]` text block (when non-null)
/// - `choices[0].message.tool_calls[]` → `content[]` tool_use blocks
///   (input = arguments JSON parsed; on parse failure use `{}`)
/// - `finish_reason`: stop→`end_turn`, length→`max_tokens`, tool_calls→`tool_use`
/// - `usage`: prompt_tokens→input_tokens, completion_tokens→output_tokens
/// - top-level `id` passthrough; `model` set to `req_model`; `role:"assistant"`,
///   `type:"message"`
pub fn response_openai_to_anthropic(body: &[u8], req_model: &str) -> Result<Bytes> {
    let input: Value = serde_json::from_slice(body)?;
    let obj = input
        .as_object()
        .ok_or_else(|| CoreError::Proxy("openai response body is not a JSON object".into()))?;

    let id = obj
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let choice = obj
        .get("choices")
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.first())
        .ok_or_else(|| CoreError::Proxy("openai response missing choices[0]".into()))?;

    let message = choice
        .get("message")
        .ok_or_else(|| CoreError::Proxy("openai response missing choices[0].message".into()))?;

    let finish_reason = choice
        .get("finish_reason")
        .and_then(|v| v.as_str())
        .unwrap_or("stop");
    let stop_reason = match finish_reason {
        "stop" => "end_turn",
        "length" => "max_tokens",
        "tool_calls" => "tool_use",
        other => other, // passthrough unknown reasons verbatim
    };

    // Build content blocks.
    let mut content: Vec<Value> = Vec::new();

    // Text content (skip if null/empty).
    if let Some(text) = message.get("content").and_then(|v| v.as_str()) {
        if !text.is_empty() {
            content.push(json!({"type": "text", "text": text}));
        }
    }

    // tool_calls → tool_use blocks.
    if let Some(tool_calls) = message.get("tool_calls").and_then(|v| v.as_array()) {
        for tc in tool_calls {
            let id = tc
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let function = tc.get("function").cloned().unwrap_or(Value::Null);
            let name = function
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let arguments_str = function
                .get("arguments")
                .and_then(|v| v.as_str())
                .unwrap_or("{}");
            // Parse arguments JSON; fall back to {} on failure.
            let input: Value = serde_json::from_str(arguments_str).unwrap_or(json!({}));
            content.push(json!({
                "type": "tool_use",
                "id": id,
                "name": name,
                "input": input,
            }));
        }
    }

    // usage
    let usage = obj.get("usage").cloned().unwrap_or(Value::Null);
    let input_tokens = usage
        .get("prompt_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let output_tokens = usage
        .get("completion_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);

    let out = json!({
        "id": id,
        "type": "message",
        "role": "assistant",
        "model": req_model,
        "content": content,
        "stop_reason": stop_reason,
        "stop_sequence": Value::Null,
        "usage": {
            "input_tokens": input_tokens,
            "output_tokens": output_tokens,
        }
    });

    let bytes = serde_json::to_vec(&out)?;
    Ok(Bytes::from(bytes))
}

/// Streaming state for the OpenAI→Anthropic SSE conversion state machine.
#[derive(Debug)]
struct StreamState {
    phase: Phase,
    /// Whether `message_start` has already been emitted. Kept separate from
    /// `phase`: the first chunk may carry only `delta.role` (or empty
    /// `delta.content`), which leaves the phase at `Initial` but must not
    /// cause a second `message_start` on the next chunk.
    started: bool,
    /// Next Anthropic content-block index. Text and tool_use blocks share one
    /// sequential counter — the Anthropic protocol requires unique, increasing
    /// indexes across the whole message (the OpenAI tool-call index is only a
    /// matching key and collides with the text block's index 0).
    next_block: usize,
}

#[derive(Debug)]
enum Phase {
    /// No `message_start` emitted yet.
    Initial,
    /// A text content block is currently open at Anthropic index `block`.
    InTextBlock { block: usize },
    /// A tool_use content block is currently open; `index` is the OpenAI
    /// tool-call index (matching key for argument fragments), `block` the
    /// Anthropic content-block index, `buffer` holds the aggregated
    /// arguments JSON string fragments.
    InToolBlock {
        index: usize,
        block: usize,
        buffer: String,
    },
    /// Terminal: `message_stop` emitted.
    Done,
}

/// A spec-compliant `content_block_stop` frame (requires `type` + `index`).
fn block_stop_event(block: usize) -> Bytes {
    sse_event(
        "content_block_stop",
        &json!({"type": "content_block_stop", "index": block}),
    )
}

/// Convert a stream of OpenAI chat completion SSE chunks (each `Bytes` is one
/// `data: <json>\n\n` frame) into a stream of Anthropic messages-API SSE event
/// frames.
///
/// Implements the state machine described in spec §3 response side, streaming:
/// - first chunk with `delta.role` → `message_start` + open text block
/// - `delta.content` → `content_block_delta(text_delta)`
/// - `delta.tool_calls[i]` → close text block if open; open tool_use block;
///   aggregate arguments by index; on completion emit `input_json_delta` then
///   `content_block_stop`
/// - `finish_reason` → close any open block; `message_delta(stop_reason, usage)`;
///   `message_stop`
///
/// An upstream error (mid-stream transport failure) is surfaced as an
/// Anthropic `error` event instead of a graceful `message_stop`, so strict
/// clients fail the turn instead of accepting a truncated message.
///
/// Uses `futures::stream::unfold` for true streaming semantics. The upstream
/// stream is carried in the unfold state so it persists across poll cycles.
pub fn stream_openai_to_anthropic<S>(
    upstream: S,
    req_model: String,
) -> impl Stream<Item = std::io::Result<Bytes>> + Send + 'static
where
    S: Stream<Item = std::io::Result<Bytes>> + Send + 'static,
{
    /// unfold state: (upstream stream, conversion state, pending output queue).
    /// The pending queue holds frames already produced but not yet emitted
    /// (so a single upstream chunk can yield multiple Anthropic frames across
    /// multiple unfold steps without re-polling upstream). The upstream stream
    /// is boxed+pin so it is `Unpin` and can be polled inside the async block.
    struct UnfoldState {
        upstream: std::pin::Pin<Box<dyn Stream<Item = std::io::Result<Bytes>> + Send>>,
        conv: StreamState,
        pending: std::collections::VecDeque<std::io::Result<Bytes>>,
        finished: bool,
    }

    let init = UnfoldState {
        upstream: Box::pin(crate::proxy::sse_frame::reframe_sse(
            upstream,
            crate::proxy::sse_frame::SseFraming::Line,
        )),
        conv: StreamState {
            phase: Phase::Initial,
            started: false,
            next_block: 0,
        },
        pending: std::collections::VecDeque::new(),
        finished: false,
    };

    futures::stream::unfold(init, move |mut st| {
        let req_model = req_model.clone();
        async move {
            loop {
                // If we have pending frames, emit the front one.
                if let Some(frame) = st.pending.pop_front() {
                    return Some((frame, st));
                }
                if st.finished {
                    return None;
                }
                // Need more input from upstream.
                use futures::StreamExt;
                match st.upstream.as_mut().next().await {
                    None => {
                        // Upstream ended: close out gracefully.
                        match &st.conv.phase {
                            Phase::Done => {
                                st.finished = true;
                                continue;
                            }
                            Phase::InTextBlock { block } | Phase::InToolBlock { block, .. } => {
                                st.pending.push_back(Ok(block_stop_event(*block)));
                            }
                            _ => {}
                        }
                        st.pending.push_back(Ok(sse_event(
                            "message_delta",
                            &json!({
                                "delta": {"stop_reason": Value::Null, "stop_sequence": Value::Null},
                                "usage": {"output_tokens": Value::Null}
                            }),
                        )));
                        st.pending
                            .push_back(Ok(sse_event("message_stop", &json!({}))));
                        st.conv.phase = Phase::Done;
                        st.finished = true;
                        continue;
                    }
                    Some(Err(e)) => {
                        // Forward upstream error to caller so robust stream wrapper can handle it
                        st.finished = true;
                        return Some((Err(e), st));
                    }
                    Some(Ok(chunk)) => {
                        let text = String::from_utf8_lossy(&chunk);
                        let parsed = parse_openai_sse_frames(&text);
                        let (new_conv, out_frames) = process_frames(st.conv, &parsed, &req_model);
                        st.conv = new_conv;
                        for f in out_frames {
                            st.pending.push_back(Ok(f));
                        }
                        // If we produced nothing (e.g. empty chunk), loop to
                        // pull more upstream.
                        continue;
                    }
                }
            }
        }
    })
}

/// Process a batch of parsed OpenAI chunk JSON values against the current
/// state, returning the new state and any Anthropic SSE frames to emit.
fn process_frames(
    mut state: StreamState,
    frames: &[Value],
    req_model: &str,
) -> (StreamState, Vec<Bytes>) {
    let mut out: Vec<Bytes> = Vec::new();
    let mut message_id: Option<String> = None;
    let mut output_tokens: Option<u64> = None;

    for frame in frames {
        // Ignore anything after the terminal event (some gateways send
        // trailing frames past finish_reason).
        if matches!(state.phase, Phase::Done) {
            break;
        }
        // Capture id at top level for message_start.
        if message_id.is_none() {
            if let Some(id) = frame.get("id").and_then(|v| v.as_str()) {
                message_id = Some(id.to_string());
            }
        }
        // Capture usage output_tokens.
        if let Some(usage) = frame.get("usage") {
            if let Some(ot) = usage.get("completion_tokens").and_then(|v| v.as_u64()) {
                output_tokens = Some(ot);
            }
        }

        if frame.get("error").is_some() {
            let (message, err_type, _code) =
                extract_sse_error_fields(frame, "upstream stream failed");
            out.push(sse_event(
                "error",
                &json!({
                    "type": "error",
                    "error": {
                        "type": err_type,
                        "message": message,
                    }
                }),
            ));
            state.phase = Phase::Done;
            break;
        }

        let choice = match frame
            .get("choices")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
        {
            Some(c) => c,
            None => continue,
        };
        let delta = choice.get("delta").cloned().unwrap_or(Value::Null);
        let finish_reason = choice.get("finish_reason").and_then(|v| v.as_str());

        // message_start is emitted exactly once, guarded by `started` rather
        // than `phase == Initial`: an empty first chunk (role-only or empty
        // content) leaves the phase at Initial, and previously caused a
        // second message_start on the next chunk. Text and tool blocks are
        // still opened lazily (on first non-empty content / first tool_call),
        // so an empty text block is never emitted ahead of a tool_use block.
        if !state.started {
            let id = message_id.clone().unwrap_or_default();
            out.push(sse_event(
                "message_start",
                &json!({
                    "type": "message_start",
                    "message": {
                        "id": id,
                        "type": "message",
                        "role": "assistant",
                        "model": req_model,
                        "content": [],
                        "stop_reason": Value::Null,
                        "stop_sequence": Value::Null,
                        "usage": {"input_tokens": 0, "output_tokens": 0}
                    }
                }),
            ));
            state.started = true;
        }

        // delta.content text → text_delta.
        if let Some(text) = delta.get("content").and_then(|v| v.as_str()) {
            if !text.is_empty() {
                if matches!(state.phase, Phase::Initial) {
                    // Open a text block now.
                    let block = state.next_block;
                    state.next_block += 1;
                    state.phase = Phase::InTextBlock { block };
                    out.push(sse_event(
                        "content_block_start",
                        &json!({
                            "type": "content_block_start",
                            "index": block,
                            "content_block": {"type": "text", "text": ""}
                        }),
                    ));
                }
                if let Phase::InTextBlock { block } = &state.phase {
                    out.push(sse_event(
                        "content_block_delta",
                        &json!({
                            "type": "content_block_delta",
                            "index": block,
                            "delta": {"type": "text_delta", "text": text}
                        }),
                    ));
                }
            }
        }

        // delta.tool_calls → tool_use blocks.
        if let Some(tool_calls) = delta.get("tool_calls").and_then(|v| v.as_array()) {
            for tc in tool_calls {
                let index = tc.get("index").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                let id = tc
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let function = tc.get("function").cloned().unwrap_or(Value::Null);
                let name = function
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let arguments_frag = function
                    .get("arguments")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");

                // If a text block is open, close it.
                if let Phase::InTextBlock { block } = &state.phase {
                    out.push(block_stop_event(*block));
                }
                // If a different tool block is open, finalize it.
                if let Phase::InToolBlock {
                    index: cur,
                    block: cur_block,
                    buffer,
                } = &state.phase
                {
                    if *cur != index {
                        // Finalize previous tool block: emit aggregated JSON.
                        out.push(sse_event(
                            "content_block_delta",
                            &json!({
                                "type": "content_block_delta",
                                "index": cur_block,
                                "delta": {"type": "input_json_delta", "partial_json": buffer}
                            }),
                        ));
                        out.push(block_stop_event(*cur_block));
                    }
                }

                // If this is a new tool block (not continuing), open it.
                let is_new_block = match &state.phase {
                    Phase::InToolBlock {
                        index: cur, buffer, ..
                    } => *cur != index || (!id.is_empty() && buffer.is_empty()),
                    _ => true,
                };
                if is_new_block {
                    let block = state.next_block;
                    state.next_block += 1;
                    out.push(sse_event(
                        "content_block_start",
                        &json!({
                            "type": "content_block_start",
                            "index": block,
                            "content_block": {
                                "type": "tool_use",
                                "id": id,
                                "name": name,
                                "input": {}
                            }
                        }),
                    ));
                    state.phase = Phase::InToolBlock {
                        index,
                        block,
                        buffer: String::new(),
                    };
                }

                // Append arguments fragment to the buffer.
                if let Phase::InToolBlock { buffer, .. } = &mut state.phase {
                    buffer.push_str(arguments_frag);
                }
            }
        }

        // finish_reason → close any open block + message_delta + message_stop.
        if let Some(fr) = finish_reason {
            let stop_reason = match fr {
                "stop" => "end_turn",
                "length" => "max_tokens",
                "tool_calls" => "tool_use",
                other => other,
            };
            // Finalize the currently-open block.
            match &state.phase {
                Phase::InTextBlock { block } => {
                    out.push(block_stop_event(*block));
                }
                Phase::InToolBlock { block, buffer, .. } => {
                    // Emit the aggregated JSON as a single input_json_delta.
                    out.push(sse_event(
                        "content_block_delta",
                        &json!({
                            "type": "content_block_delta",
                            "index": block,
                            "delta": {"type": "input_json_delta", "partial_json": buffer}
                        }),
                    ));
                    out.push(block_stop_event(*block));
                }
                _ => {}
            }
            let ot = output_tokens.map(Value::from).unwrap_or(Value::Null);
            out.push(sse_event(
                "message_delta",
                &json!({
                    "type": "message_delta",
                    "delta": {"stop_reason": stop_reason, "stop_sequence": Value::Null},
                    "usage": {"output_tokens": ot}
                }),
            ));
            out.push(sse_event("message_stop", &json!({"type": "message_stop"})));
            state.phase = Phase::Done;
        }
    }

    (state, out)
}

/// Convert an OpenAI Chat request body into an Anthropic `/v1/messages` request body.
pub fn request_chat_to_anthropic(body: &[u8], model_override: Option<&str>) -> Result<Bytes> {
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

    let max_tokens = obj
        .get("max_tokens")
        .or_else(|| obj.get("max_completion_tokens"))
        .and_then(|v| v.as_i64())
        .unwrap_or(4096);
    out.insert("max_tokens".into(), json!(max_tokens));

    for key in ["temperature", "top_p", "stream"] {
        if let Some(v) = obj.get(key) {
            out.insert(key.into(), v.clone());
        }
    }

    let mut system_parts = Vec::new();
    let mut anthropic_messages: Vec<Value> = Vec::new();

    if let Some(messages) = obj.get("messages").and_then(|v| v.as_array()) {
        for msg in messages {
            let role = msg.get("role").and_then(|v| v.as_str()).unwrap_or("user");
            if role == "system" {
                if let Some(c) = msg.get("content") {
                    if let Some(s) = c.as_str() {
                        if !s.is_empty() {
                            system_parts.push(s.to_string());
                        }
                    }
                }
                continue;
            }

            if role == "tool" {
                // OpenAI tool role -> Anthropic user message with tool_result block
                let call_id = msg
                    .get("tool_call_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let content_str = match msg.get("content") {
                    Some(Value::String(s)) => s.clone(),
                    _ => String::new(),
                };
                let tool_result_block = json!({
                    "type": "tool_result",
                    "tool_use_id": call_id,
                    "content": content_str,
                });

                if let Some(last) = anthropic_messages.last_mut() {
                    if last.get("role").and_then(|r| r.as_str()) == Some("user") {
                        if let Some(arr) = last.get_mut("content").and_then(|c| c.as_array_mut()) {
                            arr.push(tool_result_block);
                            continue;
                        } else if let Some(last_str) = last
                            .get("content")
                            .and_then(|c| c.as_str())
                            .map(|s| s.to_string())
                        {
                            let mut blocks = Vec::new();
                            if !last_str.is_empty() {
                                blocks.push(json!({"type": "text", "text": last_str}));
                            }
                            blocks.push(tool_result_block);
                            last["content"] = Value::Array(blocks);
                            continue;
                        }
                    }
                }

                anthropic_messages.push(json!({
                    "role": "user",
                    "content": [tool_result_block],
                }));
                continue;
            }

            let anthropic_role = if role == "assistant" {
                "assistant"
            } else {
                "user"
            };

            let mut blocks = Vec::new();

            if let Some(content) = msg.get("content") {
                match content {
                    Value::String(s) if !s.is_empty() => {
                        blocks.push(json!({"type": "text", "text": s}));
                    }
                    Value::Array(arr) => {
                        for p in arr {
                            if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                                if !t.is_empty() {
                                    blocks.push(json!({"type": "text", "text": t}));
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }

            if anthropic_role == "assistant" {
                if let Some(tool_calls) = msg.get("tool_calls").and_then(|v| v.as_array()) {
                    for tc in tool_calls {
                        let id = tc.get("id").and_then(|v| v.as_str()).unwrap_or("");
                        let func = tc.get("function");
                        let name = func
                            .and_then(|f| f.get("name"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let args_val = func
                            .and_then(|f| f.get("arguments"))
                            .and_then(|v| v.as_str())
                            .and_then(|s| serde_json::from_str::<Value>(s).ok())
                            .unwrap_or(json!({}));
                        blocks.push(json!({
                            "type": "tool_use",
                            "id": id,
                            "name": name,
                            "input": args_val,
                        }));
                    }
                }
            }

            if blocks.is_empty() {
                blocks.push(json!({"type": "text", "text": ""}));
            }

            if let Some(last) = anthropic_messages.last_mut() {
                if last.get("role").and_then(|r| r.as_str()) == Some(anthropic_role) {
                    if let Some(arr) = last.get_mut("content").and_then(|c| c.as_array_mut()) {
                        arr.extend(blocks);
                        continue;
                    } else if let Some(last_str) = last
                        .get("content")
                        .and_then(|c| c.as_str())
                        .map(|s| s.to_string())
                    {
                        let mut prev_blocks = Vec::new();
                        if !last_str.is_empty() {
                            prev_blocks.push(json!({"type": "text", "text": last_str}));
                        }
                        prev_blocks.extend(blocks);
                        last["content"] = Value::Array(prev_blocks);
                        continue;
                    }
                }
            }

            anthropic_messages.push(json!({
                "role": anthropic_role,
                "content": blocks,
            }));
        }
    }

    if let Some(first) = anthropic_messages.first() {
        if first.get("role").and_then(|r| r.as_str()) == Some("assistant") {
            anthropic_messages.insert(
                0,
                json!({
                    "role": "user",
                    "content": "Hello",
                }),
            );
        }
    }

    // Simplify content: if a message only contains text blocks and no tool blocks,
    // serialize content as a plain string for clean representation and compatibility.
    for msg in &mut anthropic_messages {
        if let Some(arr) = msg.get("content").and_then(|c| c.as_array()) {
            if arr
                .iter()
                .all(|b| b.get("type").and_then(|t| t.as_str()) == Some("text"))
            {
                let joined = arr
                    .iter()
                    .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                    .collect::<Vec<_>>()
                    .join("\n");
                msg["content"] = Value::String(joined);
            }
        }
    }

    if !system_parts.is_empty() {
        out.insert("system".into(), Value::String(system_parts.join("\n\n")));
    }
    out.insert("messages".into(), Value::Array(anthropic_messages));

    if let Some(tools) = obj.get("tools").and_then(|v| v.as_array()) {
        let mut anthropic_tools = Vec::new();
        for t in tools {
            if let Some(f) = t.get("function") {
                let name = f.get("name").unwrap_or(&Value::Null);
                let desc = f.get("description").unwrap_or(&Value::Null);
                let default_schema = json!({"type": "object"});
                let schema = f.get("parameters").unwrap_or(&default_schema);
                anthropic_tools.push(json!({
                    "name": name,
                    "description": desc,
                    "input_schema": schema,
                }));
            }
        }
        if !anthropic_tools.is_empty() {
            out.insert("tools".into(), Value::Array(anthropic_tools));
        }
    }

    Ok(Bytes::from(serde_json::to_vec(&Value::Object(out))?))
}

/// Convert an Anthropic `/v1/messages` JSON response into an OpenAI Chat Completions JSON response.
pub fn response_anthropic_to_chat(body: &[u8], req_model: &str) -> Result<Bytes> {
    let v: Value = serde_json::from_slice(body)?;
    let id = v
        .get("id")
        .and_then(|x| x.as_str())
        .unwrap_or("chatcmpl-xfade");
    let model = v.get("model").and_then(|x| x.as_str()).unwrap_or(req_model);

    let mut content_parts = Vec::new();
    let mut tool_calls = Vec::new();

    if let Some(content_blocks) = v.get("content").and_then(|c| c.as_array()) {
        for block in content_blocks {
            let b_type = block.get("type").and_then(|t| t.as_str()).unwrap_or("");
            match b_type {
                "text" => {
                    if let Some(t) = block.get("text").and_then(|s| s.as_str()) {
                        content_parts.push(t.to_string());
                    }
                }
                "tool_use" => {
                    let tc_id = block.get("id").and_then(|s| s.as_str()).unwrap_or("");
                    let name = block.get("name").and_then(|s| s.as_str()).unwrap_or("");
                    let default_input = json!({});
                    let input_val = block.get("input").unwrap_or(&default_input);
                    let args =
                        serde_json::to_string(input_val).unwrap_or_else(|_| "{}".to_string());
                    tool_calls.push(json!({
                        "id": tc_id,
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

    let finish_reason = match v.get("stop_reason").and_then(|s| s.as_str()) {
        Some("tool_use") => "tool_calls",
        Some("max_tokens") => "length",
        _ => {
            if !tool_calls.is_empty() {
                "tool_calls"
            } else {
                "stop"
            }
        }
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
            let inp = u.get("input_tokens").and_then(|t| t.as_i64()).unwrap_or(0);
            let out = u.get("output_tokens").and_then(|t| t.as_i64()).unwrap_or(0);
            json!({
                "prompt_tokens": inp,
                "completion_tokens": out,
                "total_tokens": inp + out,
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
struct AnthropicToChatStreamState {
    resp_id: String,
    model: String,
    tool_indices: std::collections::HashMap<String, usize>,
    /// Anthropic content-block index → Chat tool-call index.
    block_tool_indices: std::collections::HashMap<u64, usize>,
    next_tool_index: usize,
    input_tokens: i64,
    cache_read_tokens: i64,
    cache_write_tokens: i64,
    output_tokens: i64,
    has_usage: bool,
    sent_finish: bool,
    finished: bool,
}

fn anthropic_chat_usage(st: &AnthropicToChatStreamState) -> Option<Value> {
    if !st.has_usage {
        return None;
    }
    let prompt = st.input_tokens + st.cache_read_tokens + st.cache_write_tokens;
    let completion = st.output_tokens;
    let mut u = json!({
        "prompt_tokens": prompt,
        "completion_tokens": completion,
        "total_tokens": prompt + completion,
    });
    if st.cache_read_tokens > 0 {
        u["prompt_tokens_details"] = json!({ "cached_tokens": st.cache_read_tokens });
    }
    Some(u)
}

pub fn stream_anthropic_to_chat<S>(
    upstream: S,
    req_model: String,
) -> impl Stream<Item = std::io::Result<Bytes>> + Send + 'static
where
    S: Stream<Item = std::io::Result<Bytes>> + Send + 'static,
{
    struct UnfoldState {
        upstream: std::pin::Pin<Box<dyn Stream<Item = std::io::Result<Bytes>> + Send>>,
        st: AnthropicToChatStreamState,
        pending: std::collections::VecDeque<std::io::Result<Bytes>>,
    }

    let init = UnfoldState {
        upstream: Box::pin(crate::proxy::sse_frame::reframe_sse(
            upstream,
            crate::proxy::sse_frame::SseFraming::Event,
        )),
        st: AnthropicToChatStreamState {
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
                        process_anthropic_sse_event(&mut st.st, &ev, &mut st.pending);
                    }
                    continue;
                }
            }
        }
    })
}

fn process_anthropic_sse_event(
    st: &mut AnthropicToChatStreamState,
    ev: &SseEvent,
    pending: &mut std::collections::VecDeque<std::io::Result<Bytes>>,
) {
    let Ok(data) = serde_json::from_str::<Value>(&ev.data) else {
        return;
    };

    let event_name = resolve_sse_event_name(ev, &data);
    match event_name {
        "message_start" => {
            if let Some(msg) = data.get("message") {
                if let Some(id) = msg.get("id").and_then(|v| v.as_str()) {
                    st.resp_id = id.to_string();
                }
                if let Some(usage) = msg.get("usage") {
                    st.has_usage = true;
                    if let Some(v) = usage.get("input_tokens").and_then(|v| v.as_i64()) {
                        st.input_tokens = v;
                    }
                    if let Some(v) = usage
                        .get("cache_read_input_tokens")
                        .and_then(|v| v.as_i64())
                    {
                        st.cache_read_tokens = v;
                    }
                    if let Some(v) = usage
                        .get("cache_creation_input_tokens")
                        .and_then(|v| v.as_i64())
                    {
                        st.cache_write_tokens = v;
                    }
                    if let Some(v) = usage.get("output_tokens").and_then(|v| v.as_i64()) {
                        st.output_tokens = v;
                    }
                }
            }
        }
        "content_block_start" => {
            if let Some(block) = data.get("content_block") {
                if block.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                    let id = block
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let name = block.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let idx = st.next_tool_index;
                    st.next_tool_index += 1;
                    st.tool_indices.insert(id.clone(), idx);
                    if let Some(block_idx) = data.get("index").and_then(|v| v.as_u64()) {
                        st.block_tool_indices.insert(block_idx, idx);
                    }
                    pending.push_back(Ok(sse_chat_delta(
                        &st.resp_id,
                        &st.model,
                        json!({
                            "tool_calls": [{
                                "index": idx,
                                "id": id,
                                "type": "function",
                                "function": { "name": name, "arguments": "" }
                            }]
                        }),
                        None,
                    )));
                }
            }
        }
        "content_block_delta" => {
            if let Some(delta) = data.get("delta") {
                let d_type = delta.get("type").and_then(|t| t.as_str()).unwrap_or("");
                if d_type == "text_delta" {
                    if let Some(t) = delta.get("text").and_then(|s| s.as_str()) {
                        pending.push_back(Ok(sse_chat_delta(
                            &st.resp_id,
                            &st.model,
                            json!({ "content": t }),
                            None,
                        )));
                    }
                } else if d_type == "thinking_delta" {
                    if let Some(t) = delta.get("thinking").and_then(|s| s.as_str()) {
                        if !t.is_empty() {
                            pending.push_back(Ok(sse_chat_delta(
                                &st.resp_id,
                                &st.model,
                                json!({ "reasoning_content": t }),
                                None,
                            )));
                        }
                    }
                } else if d_type == "input_json_delta" {
                    if let Some(p) = delta.get("partial_json").and_then(|s| s.as_str()) {
                        let idx = data
                            .get("index")
                            .and_then(|v| v.as_u64())
                            .and_then(|b| st.block_tool_indices.get(&b).copied())
                            .unwrap_or_else(|| st.next_tool_index.saturating_sub(1));
                        pending.push_back(Ok(sse_chat_delta(
                            &st.resp_id,
                            &st.model,
                            json!({
                                "tool_calls": [{
                                    "index": idx,
                                    "function": { "arguments": p }
                                }]
                            }),
                            None,
                        )));
                    }
                }
            }
        }
        "message_delta" => {
            if let Some(usage) = data.get("usage") {
                st.has_usage = true;
                if let Some(v) = usage.get("output_tokens").and_then(|v| v.as_i64()) {
                    st.output_tokens = v;
                }
            }
            if let Some(delta) = data.get("delta") {
                if let Some(reason) = delta.get("stop_reason").and_then(|s| s.as_str()) {
                    let finish = match reason {
                        "tool_use" => "tool_calls",
                        "max_tokens" => "length",
                        _ => "stop",
                    };
                    st.sent_finish = true;
                    pending.push_back(Ok(sse_chat_chunk(
                        &st.resp_id,
                        &st.model,
                        json!({}),
                        Some(finish),
                        anthropic_chat_usage(st),
                    )));
                }
            }
        }
        "message_stop" => {
            if !st.sent_finish {
                let finish = if st.next_tool_index > 0 {
                    "tool_calls"
                } else {
                    "stop"
                };
                st.sent_finish = true;
                pending.push_back(Ok(sse_chat_chunk(
                    &st.resp_id,
                    &st.model,
                    json!({}),
                    Some(finish),
                    anthropic_chat_usage(st),
                )));
            }
            pending.push_back(Ok(Bytes::from("data: [DONE]\n\n")));
            st.finished = true;
        }
        "error" => {
            for frame in sse_chat_error_frames(&data, "upstream anthropic stream failed") {
                pending.push_back(Ok(frame));
            }
            st.finished = true;
        }
        _ => {}
    }
}
