use super::*;

#[test]
fn basic_text_request() {
    let inp = br#"{"model":"claude-sonnet-4-6","max_tokens":100,"messages":[{"role":"user","content":"hi"}]}"#;
    let out = request_anthropic_to_openai(inp, Some("gpt-5.6-luna")).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["model"], "gpt-5.6-luna");
    assert_eq!(v["max_tokens"], 100);
    assert_eq!(v["messages"][0]["role"], "user");
    assert_eq!(v["messages"][0]["content"], "hi");
}

#[test]
fn system_string_to_message() {
    let inp = br#"{"model":"m","max_tokens":1,"system":"you are nice","messages":[{"role":"user","content":"x"}]}"#;
    let out = request_anthropic_to_openai(inp, None).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["messages"][0]["role"], "system");
    assert_eq!(v["messages"][0]["content"], "you are nice");
    assert_eq!(v["messages"][1]["content"], "x");
}

#[test]
fn tool_use_and_result_roundtrip() {
    let inp = br#"{"model":"m","max_tokens":1,"messages":[
        {"role":"user","content":"list files"},
        {"role":"assistant","content":[{"type":"tool_use","id":"t1","name":"ls","input":{"path":"/"}}]},
        {"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"file1\nfile2"}]}
    ]}"#;
    let out = request_anthropic_to_openai(inp, None).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    // assistant message should have tool_calls
    let asst = &v["messages"][1];
    assert_eq!(asst["role"], "assistant");
    assert_eq!(asst["tool_calls"][0]["id"], "t1");
    assert_eq!(asst["tool_calls"][0]["function"]["name"], "ls");
    assert_eq!(
        asst["tool_calls"][0]["function"]["arguments"],
        r#"{"path":"/"}"#
    );
    // tool_result → role=tool message
    let tool_msg = &v["messages"][2];
    assert_eq!(tool_msg["role"], "tool");
    assert_eq!(tool_msg["tool_call_id"], "t1");
    assert_eq!(tool_msg["content"], "file1\nfile2");
}

#[test]
fn tools_definition_conversion() {
    let inp = br#"{"model":"m","max_tokens":1,"tools":[{"name":"ls","description":"list","input_schema":{"type":"object","properties":{"path":{"type":"string"}}}}],"messages":[{"role":"user","content":"x"}]}"#;
    let out = request_anthropic_to_openai(inp, None).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["tools"][0]["type"], "function");
    assert_eq!(v["tools"][0]["function"]["name"], "ls");
    assert_eq!(v["tools"][0]["function"]["parameters"]["type"], "object");
}

#[test]
fn tool_choice_mapping() {
    let inp = br#"{"model":"m","max_tokens":1,"tool_choice":{"type":"any"},"messages":[{"role":"user","content":"x"}]}"#;
    let out = request_anthropic_to_openai(inp, None).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["tool_choice"], "required");
}

// ----- C3: response-side conversion tests -----

#[test]
fn non_stream_response_with_tool_use() {
    let inp = br#"{"id":"r1","model":"gpt-x","choices":[{"index":0,"message":{"role":"assistant","content":null,"tool_calls":[{"id":"t1","type":"function","function":{"name":"ls","arguments":"{\"path\":\"/\"}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":5,"completion_tokens":10}}"#;
    let out = response_openai_to_anthropic(inp, "claude-sonnet-4-6").unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["type"], "message");
    assert_eq!(v["role"], "assistant");
    assert_eq!(v["model"], "claude-sonnet-4-6");
    assert_eq!(v["content"][0]["type"], "tool_use");
    assert_eq!(v["content"][0]["id"], "t1");
    assert_eq!(v["content"][0]["name"], "ls");
    assert_eq!(v["content"][0]["input"]["path"], "/");
    assert_eq!(v["stop_reason"], "tool_use");
    assert_eq!(v["usage"]["input_tokens"], 5);
    assert_eq!(v["usage"]["output_tokens"], 10);
}

#[test]
fn non_stream_text_response() {
    let inp = br#"{"id":"r1","model":"gpt-x","choices":[{"index":0,"message":{"role":"assistant","content":"hello"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1}}"#;
    let out = response_openai_to_anthropic(inp, "m").unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["content"][0]["type"], "text");
    assert_eq!(v["content"][0]["text"], "hello");
    assert_eq!(v["stop_reason"], "end_turn");
}

#[tokio::test]
async fn stream_text_passthrough() {
    // OpenAI chunks: role+content "h", content "i", finish stop
    let chunks = vec![
        ok_chunk(br#"{"choices":[{"delta":{"role":"assistant","content":"h"}}]}"#),
        ok_chunk(br#"{"choices":[{"delta":{"content":"i"}}]}"#),
        ok_chunk(br#"{"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":2}}"#),
    ];
    let stream = futures::stream::iter(chunks.into_iter().map(Ok));
    let out_bytes = collect_stream(stream_openai_to_anthropic(stream, "m".into())).await;
    let s = String::from_utf8(out_bytes).unwrap();
    assert!(s.contains("message_start"));
    assert!(s.contains("content_block_start"));
    assert!(s.contains(r#""text":"h","type":"text_delta""#));
    assert!(s.contains(r#""text":"i","type":"text_delta""#));
    assert!(s.contains("content_block_stop"));
    assert!(s.contains("message_delta"));
    assert!(s.contains("message_stop"));
    assert!(s.contains(r#""output_tokens":2"#));
}

#[tokio::test]
async fn stream_emits_message_start_exactly_once() {
    // Regression for the duplicate `message_start` bug: a role-only frame
    // and an empty-content frame (in one chunk), followed by a content
    // chunk, must still emit `message_start` exactly once. Previously the
    // phase stayed `Initial` across these frames and each one re-emitted
    // message_start.
    let first = b"data: {\"id\":\"r1\",\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n\
                 data: {\"choices\":[{\"delta\":{\"content\":\"\"}}]}\n\n";
    let chunks: Vec<std::io::Result<Bytes>> = vec![
        Ok(Bytes::from(first.to_vec())),
        Ok(ok_chunk(br#"{"choices":[{"delta":{"content":"hi"}}]}"#)),
        Ok(ok_chunk(br#"{"choices":[{"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":2}}"#)),
    ];
    let stream = futures::stream::iter(chunks);
    let out_bytes = collect_stream(stream_openai_to_anthropic(stream, "m".into())).await;
    let s = String::from_utf8(out_bytes).unwrap();
    assert_eq!(
        s.matches("event: message_start").count(),
        1,
        "expected exactly one message_start, got:\n{s}"
    );
    assert_eq!(
        s.matches("event: content_block_start").count(),
        1,
        "expected exactly one content_block_start, got:\n{s}"
    );
    assert!(s.contains(r#""text":"hi","type":"text_delta""#));
    assert!(s.contains("event: message_stop"));
}

#[tokio::test]
async fn stream_tool_use_aggregation() {
    // tool_calls arguments fragments: "{\"pa" + `th":"/"}`, joined into `{"path":"/"}`
    let chunks = vec![
        ok_chunk(br#"{"choices":[{"delta":{"role":"assistant","tool_calls":[{"index":0,"id":"t1","type":"function","function":{"name":"ls","arguments":"{\"pa"}}]}}]}"#),
        ok_chunk(br#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"th\":\"/\"}"}}]}}]}"#),
        ok_chunk(br#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":1,"completion_tokens":3}}"#),
    ];
    let stream = futures::stream::iter(chunks.into_iter().map(Ok));
    let out_bytes = collect_stream(stream_openai_to_anthropic(stream, "m".into())).await;
    let s = String::from_utf8(out_bytes).unwrap();
    // should have a content_block_start tool_use
    assert!(s.contains(r#""type":"tool_use""#));
    assert!(s.contains(r#""id":"t1""#));
    assert!(s.contains(r#""name":"ls""#));
    // aggregated full JSON emitted in one shot
    assert!(s.contains(r#""input_json_delta""#));
    assert!(s.contains(r#""partial_json":"{\"path\":\"/\"}""#));
    assert!(s.contains("content_block_stop"));
    assert!(s.contains(r#""stop_reason":"tool_use""#));
}

#[tokio::test]
async fn stream_text_then_tool_assigns_sequential_indexes_and_spec_stop_frames() {
    // Regression: the OpenAI tool index (0) used to collide with the text
    // block's index 0, and content_block_stop carried an empty payload.
    let chunks = vec![
        ok_chunk(br#"{"choices":[{"delta":{"role":"assistant","content":"hi"}}]}"#),
        ok_chunk(br#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"t1","type":"function","function":{"name":"ls","arguments":"{\"path\":\"/\"}"}}]}}]}"#),
        ok_chunk(br#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#),
    ];
    let out_bytes = collect_stream(stream_openai_to_anthropic(
        futures::stream::iter(chunks.into_iter().map(Ok)),
        "m".into(),
    ))
    .await;
    let s = String::from_utf8(out_bytes).unwrap();
    let lines: Vec<&str> = s.lines().collect();

    // text block opens at index 0, tool_use block at index 1 — no collision
    assert!(lines
        .iter()
        .any(|l| l.contains(r#""type":"content_block_start""#)
            && l.contains(r#""type":"text""#)
            && l.contains(r#""index":0"#)));
    assert!(lines
        .iter()
        .any(|l| l.contains(r#""type":"content_block_start""#)
            && l.contains(r#""type":"tool_use""#)
            && l.contains(r#""index":1"#)));

    // every content_block_stop carries type + index (Anthropic spec),
    // one stop for each of the two blocks
    let stops: Vec<&str> = lines
        .iter()
        .filter(|l| l.contains(r#""type":"content_block_stop""#))
        .copied()
        .collect();
    assert_eq!(stops.len(), 2, "expected stops for text + tool blocks");
    assert_eq!(
        stops.iter().filter(|l| l.contains(r#""index":0"#)).count(),
        1
    );
    assert_eq!(
        stops.iter().filter(|l| l.contains(r#""index":1"#)).count(),
        1
    );

    // the aggregated tool arguments stay attached to the tool block
    assert!(lines
        .iter()
        .any(|l| l.contains(r#""input_json_delta""#) && l.contains(r#""index":1"#)));
}

#[test]
fn responses_request_basic() {
    let inp = br#"{"model":"gpt-x","instructions":"be brief","stream":true,
"max_output_tokens":100,
"input":[
  {"type":"message","role":"developer","content":[{"type":"input_text","text":"rules"}]},
  {"type":"message","role":"user","content":[{"type":"input_text","text":"hi"}]},
  {"type":"function_call","name":"ls","arguments":"{\"path\":\"/\"}","call_id":"c1"},
  {"type":"function_call_output","call_id":"c1","output":"file1"},
  {"type":"reasoning","summary":[]}
],
"tools":[{"type":"function","name":"ls","description":"list","parameters":{"type":"object"},"strict":true}],
"tool_choice":"auto","parallel_tool_calls":false,
"reasoning":{"effort":"low"},"store":false}"#;
    let out = request_responses_to_chat(inp, Some("glm-5-2")).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(v["model"], "glm-5-2");
    assert_eq!(v["max_tokens"], 100);
    assert_eq!(v["tool_choice"], "auto");
    assert_eq!(v["parallel_tool_calls"], false);
    assert!(v.get("reasoning").is_none());
    assert!(v.get("store").is_none());
    // instructions → system; developer → system
    assert_eq!(v["messages"][0]["role"], "system");
    assert_eq!(v["messages"][0]["content"], "be brief");
    assert_eq!(v["messages"][1]["role"], "system");
    assert_eq!(v["messages"][1]["content"], "rules");
    assert_eq!(v["messages"][2]["content"], "hi");
    // function_call → assistant tool_calls
    assert_eq!(v["messages"][3]["tool_calls"][0]["id"], "c1");
    assert_eq!(v["messages"][3]["tool_calls"][0]["function"]["name"], "ls");
    // function_call_output → tool message
    assert_eq!(v["messages"][4]["role"], "tool");
    assert_eq!(v["messages"][4]["tool_call_id"], "c1");
    assert_eq!(v["messages"][4]["content"], "file1");
    // tools mapped to chat shape
    assert_eq!(v["tools"][0]["function"]["name"], "ls");
    assert!(v["tools"][0].get("strict").is_none());
}

#[tokio::test]
async fn stream_chat_to_responses_text_and_tool() {
    let chunks = vec![
        ok_chunk(br#"{"id":"chatcmpl-1","choices":[{"delta":{"role":"assistant","content":"He"}}]}"#),
        ok_chunk(br#"{"id":"chatcmpl-1","choices":[{"delta":{"content":"llo"}}]}"#),
        ok_chunk(br#"{"id":"chatcmpl-1","choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","type":"function","function":{"name":"ls","arguments":"{\"pa"}}]}}]}"#),
        ok_chunk(br#"{"id":"chatcmpl-1","choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"th\":\"/\"}"}}]}}]}"#),
        ok_chunk(br#"{"id":"chatcmpl-1","choices":[{"delta":{},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":3,"completion_tokens":5,"total_tokens":8}}"#),
    ];
    let out_bytes = collect_stream(stream_chat_to_responses(
        futures::stream::iter(chunks.into_iter().map(Ok)),
        "m".into(),
    ))
    .await;
    let s = String::from_utf8(out_bytes).unwrap();

    // event sequence: created → text deltas → message item → function_call item → completed
    let created = s.find("response.created").unwrap();
    let delta = s.find("response.output_text.delta").unwrap();
    let msg_done = s.find("response.output_item.done").unwrap();
    let completed = s.find("response.completed").unwrap();
    assert!(created < delta && delta < msg_done && msg_done < completed);

    assert!(s.contains(r#""delta":"He""#));
    assert!(s.contains(r#""delta":"llo""#));
    // message item carries the full text
    assert!(
        s.contains(r#""content":[{"type":"output_text","text":"Hello"}]}"#) || {
            // key order may differ under BTreeMap; check both parts on one item line
            s.lines()
                .any(|l| l.contains(r#""type":"message""#) && l.contains(r#""text":"Hello""#))
        }
    );
    // function_call item carries call_id, name and the full aggregated arguments
    assert!(s.lines().any(|l| l.contains(r#""type":"function_call""#)
        && l.contains(r#""call_id":"c1""#)
        && l.contains(r#""name":"ls""#)
        && l.contains(r#""arguments":"{\"path\":\"/\"}""#)));
    // completed carries the usage block and the real model
    assert!(s.lines().any(|l| l.contains("response.completed")
        && l.contains(r#""input_tokens":3"#)
        && l.contains(r#""output_tokens":5"#)));
    assert!(s
        .lines()
        .any(|l| l.contains("response.completed") && l.contains(r#""model":"m""#)));
}

#[tokio::test]
async fn stream_chat_to_responses_upstream_error_propagates_err() {
    use futures::StreamExt;
    let chunks: Vec<std::io::Result<Bytes>> = vec![
        Ok(ok_chunk(
            br#"{"id":"chatcmpl-1","choices":[{"delta":{"content":"hi"}}]}"#,
        )),
        Err(std::io::Error::other("connection reset")),
    ];
    let mut s = Box::pin(stream_chat_to_responses(
        futures::stream::iter(chunks),
        "m".into(),
    ));
    let mut got_err = false;
    while let Some(item) = s.next().await {
        if item.is_err() {
            got_err = true;
            break;
        }
    }
    assert!(
        got_err,
        "expected upstream error to propagate to robust stream wrapper"
    );
}

#[tokio::test]
async fn stream_chat_to_responses_ignores_frames_after_finish() {
    // Some gateways send trailing frames past finish_reason.
    let chunks = vec![
        ok_chunk(br#"{"id":"c1","choices":[{"delta":{"content":"a"}}]}"#),
        ok_chunk(br#"{"id":"c1","choices":[{"delta":{},"finish_reason":"stop"}]}"#),
        ok_chunk(br#"{"id":"c1","choices":[{"delta":{"content":"LATE"}}]}"#),
    ];
    let out_bytes = collect_stream(stream_chat_to_responses(
        futures::stream::iter(chunks.into_iter().map(Ok)),
        "m".into(),
    ))
    .await;
    let s = String::from_utf8(out_bytes).unwrap();
    let completed = s.find("response.completed").unwrap();
    assert!(!s[completed..].contains("LATE"), "body: {s}");
}

#[tokio::test]
async fn stream_anthropic_upstream_error_propagates_err() {
    use futures::StreamExt;
    let chunks: Vec<std::io::Result<Bytes>> = vec![
        Ok(ok_chunk(br#"{"choices":[{"delta":{"content":"hi"}}]}"#)),
        Err(std::io::Error::other("connection reset")),
    ];
    let mut s = Box::pin(stream_openai_to_anthropic(
        futures::stream::iter(chunks),
        "m".into(),
    ));
    let mut got_err = false;
    while let Some(item) = s.next().await {
        if item.is_err() {
            got_err = true;
            break;
        }
    }
    assert!(
        got_err,
        "expected upstream error to propagate to robust stream wrapper"
    );
}

/// Build a `data: <bytes>\n\n` SSE frame as `Bytes` for testing.
fn ok_chunk(bytes: &[u8]) -> Bytes {
    let mut frame = b"data: ".to_vec();
    frame.extend_from_slice(bytes);
    frame.extend_from_slice(b"\n\n");
    Bytes::from(frame)
}

/// Collect all items from a stream of `Result<Bytes, io::Error>` into a single `Vec<u8>`.
async fn collect_stream<S>(stream: S) -> Vec<u8>
where
    S: futures::Stream<Item = std::io::Result<Bytes>>,
{
    use futures::StreamExt;
    let mut out = Vec::new();
    let mut s = Box::pin(stream);
    while let Some(chunk_res) = s.next().await {
        if let Ok(chunk) = chunk_res {
            out.extend_from_slice(&chunk);
        }
    }
    out
}

#[test]
fn test_request_chat_to_responses_conversion() {
    let chat_req = serde_json::json!({
        "model": "gpt-4o",
        "messages": [
            {"role": "system", "content": "Be concise"},
            {"role": "user", "content": "Hello"}
        ],
        "temperature": 0.7,
        "stream": true
    });
    let bytes = serde_json::to_vec(&chat_req).unwrap();
    let res_bytes = request_chat_to_responses(&bytes, Some("gpt-4o-mini")).unwrap();
    let val: serde_json::Value = serde_json::from_slice(&res_bytes).unwrap();
    assert_eq!(val["model"], "gpt-4o-mini");
    assert!(val.get("input").is_some());
    assert_eq!(val["input"][0]["role"], "system");
    assert_eq!(val["input"][1]["content"], "Hello");
}

#[test]
fn test_response_responses_to_chat_conversion() {
    let resp_json = serde_json::json!({
        "id": "resp-123",
        "model": "gpt-4o",
        "output": [
            {
                "type": "message",
                "content": [{"type": "output_text", "text": "Hello world!"}]
            },
            {
                "type": "function_call",
                "id": "fc-1",
                "call_id": "call_abc",
                "name": "lookup",
                "arguments": "{\"query\":\"test\"}"
            }
        ],
        "usage": {
            "input_tokens": 15,
            "output_tokens": 25,
            "total_tokens": 40
        }
    });
    let bytes = serde_json::to_vec(&resp_json).unwrap();
    let chat_bytes = response_responses_to_chat(&bytes, "gpt-4o").unwrap();
    let val: serde_json::Value = serde_json::from_slice(&chat_bytes).unwrap();
    assert_eq!(val["id"], "resp-123");
    assert_eq!(val["choices"][0]["message"]["role"], "assistant");
    assert_eq!(val["choices"][0]["message"]["content"], "Hello world!");
    assert_eq!(val["choices"][0]["finish_reason"], "tool_calls");
    assert_eq!(
        val["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
        "lookup"
    );
    assert_eq!(val["usage"]["prompt_tokens"], 15);
    assert_eq!(val["usage"]["completion_tokens"], 25);
}

#[tokio::test]
async fn test_stream_responses_to_chat_with_incremental_tool_deltas() {
    use futures::StreamExt;
    let frames = vec![
        "event: response.output_item.added\ndata: {\"item\": {\"id\": \"call_1\", \"type\": \"function_call\", \"name\": \"get_weather\"}}\n\n",
        "event: response.function_call_arguments.delta\ndata: {\"item_id\": \"call_1\", \"delta\": \"{\\\"loc\"}\n\n",
        "event: response.function_call_arguments.delta\ndata: {\"item_id\": \"call_1\", \"delta\": \"\\\": \\\"Tokyo\\\"}\"}\n\n",
        "event: response.output_item.done\ndata: {\"item\": {\"id\": \"call_1\", \"type\": \"function_call\", \"arguments\": \"{\\\"loc\\\": \\\"Tokyo\\\"}\"}}\n\n",
        "event: response.done\ndata: {\"response\": {\"status\": \"completed\"}}\n\n",
    ];
    let stream = futures::stream::iter(frames.into_iter().map(|s| Ok(Bytes::from(s))));
    let out = stream_responses_to_chat(stream, "gpt-4o".into());
    let chunks: Vec<Bytes> = out.map(|r| r.unwrap()).collect().await;
    let all_bytes = chunks.concat();
    let joined = String::from_utf8_lossy(&all_bytes);
    assert!(joined.contains("\"name\":\"get_weather\""));
    assert!(joined.contains("\"arguments\":\"{\\\"loc"));
    assert!(joined.contains("\"arguments\":\"\\\": \\\"Tokyo\\\"}\""));
}

#[tokio::test]
async fn test_stream_responses_to_chat_propagates_io_error() {
    use futures::StreamExt;
    let err_stream = futures::stream::iter(vec![
        Ok(Bytes::from(
            "event: response.content_part.delta\ndata: {\"delta\": \"hi\"}\n\n",
        )),
        Err(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "connection dropped",
        )),
    ]);
    let out = stream_responses_to_chat(err_stream, "gpt-4o".into());
    let results: Vec<std::io::Result<Bytes>> = out.collect().await;
    assert!(results[0].is_ok());
    assert!(results[1].is_err());
}

#[test]
fn test_request_chat_to_anthropic_invariants() {
    let chat_req = serde_json::json!({
        "messages": [
            {"role": "system", "content": "Sys prompt"},
            {"role": "user", "content": "Question 1"},
            {"role": "user", "content": "Question 2 (adjacent)"}
        ]
    });
    let bytes = serde_json::to_vec(&chat_req).unwrap();
    let anthropic_bytes = request_chat_to_anthropic(&bytes, Some("claude-3-7-sonnet")).unwrap();
    let val: serde_json::Value = serde_json::from_slice(&anthropic_bytes).unwrap();

    assert_eq!(val["model"], "claude-3-7-sonnet");
    assert_eq!(val["system"], "Sys prompt");
    assert_eq!(val["max_tokens"], 4096); // Injected default
    let msgs = val["messages"].as_array().unwrap();
    assert_eq!(msgs.len(), 1); // Coalesced adjacent user turns
    assert!(msgs[0]["content"]
        .as_str()
        .unwrap()
        .contains("Question 1\nQuestion 2"));
}

#[test]
fn test_transcode_error_body_chat_to_anthropic() {
    let chat_err = serde_json::json!({
        "error": {
            "message": "Model quota exceeded",
            "type": "insufficient_quota"
        }
    });
    let bytes = serde_json::to_vec(&chat_err).unwrap();
    let out = transcode_error_body(&bytes, ProviderProtocol::Chat, ProviderProtocol::Messages);
    let val: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(val["type"], "error");
    assert_eq!(val["error"]["message"], "Model quota exceeded");
}

#[test]
fn test_response_anthropic_to_chat_conversion() {
    let anthropic_resp = serde_json::json!({
        "id": "msg_123",
        "type": "message",
        "role": "assistant",
        "content": [
            {"type": "text", "text": "Anthropic response"},
            {"type": "tool_use", "id": "tu_1", "name": "search", "input": {"q": "rust"}}
        ],
        "stop_reason": "tool_use",
        "usage": {
            "input_tokens": 10,
            "output_tokens": 20
        }
    });
    let bytes = serde_json::to_vec(&anthropic_resp).unwrap();
    let chat_bytes = response_anthropic_to_chat(&bytes, "claude-3-7-sonnet").unwrap();
    let val: serde_json::Value = serde_json::from_slice(&chat_bytes).unwrap();
    assert_eq!(val["id"], "msg_123");
    assert_eq!(
        val["choices"][0]["message"]["content"],
        "Anthropic response"
    );
    assert_eq!(val["choices"][0]["finish_reason"], "tool_calls");
    assert_eq!(
        val["choices"][0]["message"]["tool_calls"][0]["function"]["name"],
        "search"
    );
    assert_eq!(val["usage"]["prompt_tokens"], 10);
    assert_eq!(val["usage"]["completion_tokens"], 20);
}

#[tokio::test]
async fn test_stream_anthropic_to_chat_conversion() {
    use futures::StreamExt;
    let frames = vec![
        "event: message_start\ndata: {\"type\": \"message_start\", \"message\": {\"id\": \"msg_start_1\"}}\n\n",
        "event: content_block_start\ndata: {\"type\": \"content_block_start\", \"index\": 0, \"content_block\": {\"type\": \"text\", \"text\": \"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\": \"content_block_delta\", \"index\": 0, \"delta\": {\"type\": \"text_delta\", \"text\": \"Hello from \"}}\n\n",
        "event: content_block_delta\ndata: {\"type\": \"content_block_delta\", \"index\": 0, \"delta\": {\"type\": \"text_delta\", \"text\": \"Claude\"}}\n\n",
        "event: message_stop\ndata: {\"type\": \"message_stop\"}\n\n",
    ];
    let stream = futures::stream::iter(frames.into_iter().map(|s| Ok(Bytes::from(s))));
    let out = stream_anthropic_to_chat(stream, "claude-3-7-sonnet".into());
    let chunks: Vec<Bytes> = out.map(|r| r.unwrap()).collect().await;
    let binding = chunks.concat();
    let joined = String::from_utf8_lossy(&binding);
    assert!(joined.contains("Hello from "));
    assert!(joined.contains("Claude"));
    assert!(joined.contains("[DONE]"));
}

#[test]
fn test_request_chat_to_anthropic_tool_calls_and_results() {
    let chat_req = serde_json::json!({
        "model": "gpt-4o",
        "messages": [
            {
                "role": "assistant",
                "content": "Checking weather",
                "tool_calls": [
                    {
                        "id": "call_abc",
                        "type": "function",
                        "function": {
                            "name": "get_weather",
                            "arguments": "{\"city\":\"Berlin\"}"
                        }
                    }
                ]
            },
            {
                "role": "tool",
                "tool_call_id": "call_abc",
                "content": "21C and sunny"
            }
        ],
        "tools": [
            {
                "type": "function",
                "function": {
                    "name": "get_weather",
                    "description": "Get city weather",
                    "parameters": {"type": "object", "properties": {"city": {"type": "string"}}}
                }
            }
        ]
    });

    let anthropic_bytes =
        request_chat_to_anthropic(&serde_json::to_vec(&chat_req).unwrap(), None).unwrap();
    let val: serde_json::Value = serde_json::from_slice(&anthropic_bytes).unwrap();

    // 1. First message must be prepended "Hello" user message because first was assistant
    assert_eq!(val["messages"][0]["role"], "user");

    // 2. Assistant message has tool_use block
    let asst_msg = &val["messages"][1];
    assert_eq!(asst_msg["role"], "assistant");
    let asst_blocks = asst_msg["content"].as_array().unwrap();
    assert_eq!(asst_blocks[0]["type"], "text");
    assert_eq!(asst_blocks[0]["text"], "Checking weather");
    assert_eq!(asst_blocks[1]["type"], "tool_use");
    assert_eq!(asst_blocks[1]["id"], "call_abc");
    assert_eq!(asst_blocks[1]["name"], "get_weather");
    assert_eq!(asst_blocks[1]["input"]["city"], "Berlin");

    // 3. Tool result converted to user turn with tool_result block
    let tool_msg = &val["messages"][2];
    assert_eq!(tool_msg["role"], "user");
    let tool_blocks = tool_msg["content"].as_array().unwrap();
    assert_eq!(tool_blocks[0]["type"], "tool_result");
    assert_eq!(tool_blocks[0]["tool_use_id"], "call_abc");
    assert_eq!(tool_blocks[0]["content"], "21C and sunny");

    // 4. Tools converted to Anthropic schema
    let tools = val["tools"].as_array().unwrap();
    assert_eq!(tools[0]["name"], "get_weather");
    assert_eq!(tools[0]["input_schema"]["type"], "object");
}

#[tokio::test]
async fn stream_anthropic_to_chat_routes_tool_deltas_by_block_index() {
    let payload = concat!(
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t0\",\"name\":\"a\"}}\n\n",
        "event: content_block_start\n",
        "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"b\"}}\n\n",
        "event: content_block_delta\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"x\\\":1}\"}}\n\n",
        "event: message_stop\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    let stream = futures::stream::iter(vec![Ok::<_, std::io::Error>(Bytes::from(payload))]);
    let out = String::from_utf8(collect_stream(stream_anthropic_to_chat(stream, "m".into())).await)
        .unwrap();
    let tool_delta = out
        .lines()
        .filter_map(|l| l.strip_prefix("data: "))
        .filter_map(|d| serde_json::from_str::<serde_json::Value>(d).ok())
        .map(|v| v["choices"][0]["delta"]["tool_calls"][0].clone())
        .find(|tc| tc["function"]["arguments"] == "{\"x\":1}")
        .expect("tool argument delta");
    assert_eq!(tool_delta["index"], 0);
}

#[tokio::test]
async fn stream_responses_to_chat_dispatches_json_type_without_sse_event_line() {
    let frames = vec![
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"deepseek-v4-pro\"}}\n\n",
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"OK\"}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"status\":\"completed\",\"usage\":{\"input_tokens\":84,\"output_tokens\":52,\"total_tokens\":136}}}\n\n",
        "data: [DONE]\n\n",
    ];
    let stream = futures::stream::iter(frames.into_iter().map(|s| Ok(Bytes::from(s))));
    let out = String::from_utf8(
        collect_stream(stream_responses_to_chat(stream, "deepseek-v4-pro".into())).await,
    )
    .unwrap();

    let parsed: Vec<serde_json::Value> = out
        .lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .map(str::trim)
        .filter(|d| !d.is_empty() && *d != "[DONE]")
        .map(|d| serde_json::from_str(d).unwrap())
        .collect();

    let text: String = parsed
        .iter()
        .filter_map(|v| {
            v.pointer("/choices/0/delta/content")
                .and_then(|s| s.as_str())
        })
        .collect();
    assert_eq!(
        text, "OK",
        "expected text delta from JSON type, got:\n{out}"
    );

    let finishes: Vec<&str> = parsed
        .iter()
        .filter_map(|v| {
            v.pointer("/choices/0/finish_reason")
                .and_then(|s| s.as_str())
        })
        .collect();
    assert_eq!(
        finishes,
        vec!["stop"],
        "expected single finish, got:\n{out}"
    );
    assert_eq!(out.matches("data: [DONE]").count(), 1, "got:\n{out}");

    let usage = parsed
        .iter()
        .find_map(|v| v.get("usage"))
        .expect("expected usage in final chunk");
    assert_eq!(usage["prompt_tokens"], 84);
    assert_eq!(usage["completion_tokens"], 52);
    assert_eq!(usage["total_tokens"], 136);
}

#[tokio::test]
async fn stream_responses_to_chat_handles_generic_event_and_crlf_keepalive() {
    let payload = concat!(
        ": keepalive\r\n\r\n",
        "event: message\r\n",
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"r_msg\"}}\r\n\r\n",
        "event: message\r\n",
        "data: {\"type\":\"response.output_text.delta\",\r\n",
        "data: \"delta\":\"你好世界\"}\r\n\r\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"r_msg\",\"status\":\"completed\"}}\r\n\r\n",
    );
    let bytes = payload.as_bytes();
    for pos in 0..=bytes.len() {
        let parts = vec![
            Ok(Bytes::from(bytes[..pos].to_vec())),
            Ok(Bytes::from(bytes[pos..].to_vec())),
        ];
        let out = String::from_utf8(
            collect_stream(stream_responses_to_chat(
                futures::stream::iter(parts),
                "m".into(),
            ))
            .await,
        )
        .unwrap();
        let text: String = out
            .lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|d| serde_json::from_str::<serde_json::Value>(d.trim()).ok())
            .filter_map(|v| {
                v.pointer("/choices/0/delta/content")
                    .and_then(|s| s.as_str())
                    .map(String::from)
            })
            .collect();
        assert_eq!(text, "你好世界", "split at {pos} produced:\n{out}");
    }
}

#[tokio::test]
async fn stream_responses_to_chat_maps_tool_call_id_interleaved_and_done_fallback() {
    let frames = vec![
        "data: {\"type\":\"response.output_item.added\",\"item\":{\"id\":\"fc_1\",\"call_id\":\"call_1\",\"type\":\"function_call\",\"name\":\"tool_a\"}}\n\n",
        "data: {\"type\":\"response.output_item.added\",\"item\":{\"id\":\"fc_2\",\"call_id\":\"call_2\",\"type\":\"function_call\",\"name\":\"tool_b\"}}\n\n",
        "data: {\"type\":\"response.function_call_arguments.delta\",\"item_id\":\"fc_1\",\"delta\":\"{\\\"x\\\":1}\"}\n\n",
        // tool_a already streamed args via delta: done must NOT duplicate them.
        "data: {\"type\":\"response.output_item.done\",\"item\":{\"id\":\"fc_1\",\"call_id\":\"call_1\",\"type\":\"function_call\",\"name\":\"tool_a\",\"arguments\":\"{\\\"x\\\":1}\"}}\n\n",
        // tool_b had no delta: done carries the full arguments.
        "data: {\"type\":\"response.output_item.done\",\"item\":{\"id\":\"fc_2\",\"call_id\":\"call_2\",\"type\":\"function_call\",\"name\":\"tool_b\",\"arguments\":\"{\\\"y\\\":2}\"}}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n",
    ];
    let stream = futures::stream::iter(frames.into_iter().map(|s| Ok(Bytes::from(s))));
    let out = String::from_utf8(collect_stream(stream_responses_to_chat(stream, "m".into())).await)
        .unwrap();

    let deltas: Vec<serde_json::Value> = out
        .lines()
        .filter_map(|l| l.strip_prefix("data:"))
        .filter_map(|d| serde_json::from_str::<serde_json::Value>(d.trim()).ok())
        .collect();

    let mut args_by_idx: std::collections::BTreeMap<u64, String> = Default::default();
    let mut ids_by_idx: std::collections::BTreeMap<u64, String> = Default::default();
    for v in &deltas {
        if let Some(tc) = v.pointer("/choices/0/delta/tool_calls/0") {
            let idx = tc["index"].as_u64().unwrap();
            if let Some(id) = tc.get("id").and_then(|s| s.as_str()) {
                ids_by_idx.insert(idx, id.to_string());
            }
            if let Some(a) = tc.pointer("/function/arguments").and_then(|s| s.as_str()) {
                args_by_idx.entry(idx).or_default().push_str(a);
            }
        }
    }
    assert_eq!(ids_by_idx.get(&0).map(String::as_str), Some("call_1"));
    assert_eq!(ids_by_idx.get(&1).map(String::as_str), Some("call_2"));
    assert_eq!(args_by_idx.get(&0).map(String::as_str), Some("{\"x\":1}"));
    assert_eq!(args_by_idx.get(&1).map(String::as_str), Some("{\"y\":2}"));
}

#[tokio::test]
async fn stream_responses_to_chat_preserves_incomplete_and_failed_status() {
    // 1. response.incomplete -> finish_reason: "length"
    let incomplete = vec![
        "data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n",
        "data: {\"type\":\"response.incomplete\",\"response\":{\"id\":\"r_inc\",\"status\":\"incomplete\",\"incomplete_details\":{\"reason\":\"max_output_tokens\"},\"usage\":{\"input_tokens\":5,\"output_tokens\":16,\"total_tokens\":21}}}\n\n",
    ];
    let out_inc = String::from_utf8(
        collect_stream(stream_responses_to_chat(
            futures::stream::iter(incomplete.into_iter().map(|s| Ok(Bytes::from(s)))),
            "m".into(),
        ))
        .await,
    )
    .unwrap();
    assert!(
        out_inc.contains("\"finish_reason\":\"length\""),
        "got:\n{out_inc}"
    );
    assert!(
        !out_inc.contains("\"finish_reason\":\"stop\""),
        "got:\n{out_inc}"
    );
    assert!(
        out_inc.contains("\"completion_tokens\":16"),
        "got:\n{out_inc}"
    );

    // 2. response.failed -> error frame, NOT finish_reason: "stop"
    let failed = vec![
        "data: {\"type\":\"response.created\",\"response\":{\"id\":\"r_fail\"}}\n\n",
        "data: {\"type\":\"response.failed\",\"response\":{\"id\":\"r_fail\",\"status\":\"failed\",\"error\":{\"code\":\"server_error\",\"message\":\"upstream boom\"}}}\n\n",
    ];
    let out_fail = String::from_utf8(
        collect_stream(stream_responses_to_chat(
            futures::stream::iter(failed.into_iter().map(|s| Ok(Bytes::from(s)))),
            "m".into(),
        ))
        .await,
    )
    .unwrap();
    assert!(out_fail.contains("upstream boom"), "got:\n{out_fail}");
    assert!(out_fail.contains("\"error\""), "got:\n{out_fail}");
    assert!(
        !out_fail.contains("\"finish_reason\":\"stop\""),
        "got:\n{out_fail}"
    );
}

#[tokio::test]
async fn stream_responses_to_chat_forwards_reasoning_and_backfills_only_when_missing() {
    let frames = vec![
        "data: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"step 1\"}\n\n",
        "data: {\"type\":\"response.output_item.done\",\"item\":{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"final answer\"}]}}\n\n",
        "data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\"}}\n\n",
    ];
    let out = String::from_utf8(
        collect_stream(stream_responses_to_chat(
            futures::stream::iter(frames.into_iter().map(|s| Ok(Bytes::from(s)))),
            "m".into(),
        ))
        .await,
    )
    .unwrap();
    assert!(
        out.contains("\"reasoning_content\":\"step 1\""),
        "got:\n{out}"
    );
    assert!(out.contains("\"content\":\"final answer\""), "got:\n{out}");
    assert_eq!(out.matches("final answer").count(), 1, "got:\n{out}");
}

#[tokio::test]
async fn stream_anthropic_to_chat_falls_back_to_json_type() {
    let frames = vec![
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m_1\"}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"hello\"}}\n\n",
        "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"}}\n\n",
        "data: {\"type\":\"message_stop\"}\n\n",
    ];
    let out = String::from_utf8(
        collect_stream(stream_anthropic_to_chat(
            futures::stream::iter(frames.into_iter().map(|s| Ok(Bytes::from(s)))),
            "m".into(),
        ))
        .await,
    )
    .unwrap();
    assert!(out.contains("\"content\":\"hello\""), "got:\n{out}");
    assert!(out.contains("\"finish_reason\":\"stop\""), "got:\n{out}");
}

#[test]
fn request_chat_to_responses_maps_developer_parts_and_max_completion_tokens() {
    let req = serde_json::json!({
        "model": "deepseek-v4-pro",
        "max_completion_tokens": 256,
        "messages": [
            {"role": "developer", "content": "be strict"},
            {"role": "user", "content": [{"type": "text", "text": "hi"}]},
            {"role": "assistant", "content": [{"type": "text", "text": "hello"}]}
        ]
    });
    let bytes = request_chat_to_responses(&serde_json::to_vec(&req).unwrap(), None).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v["max_output_tokens"], 256);
    assert_eq!(v["input"][0]["role"], "developer");
    assert_eq!(v["input"][1]["role"], "user");
    assert_eq!(v["input"][1]["content"][0]["type"], "input_text");
    assert_eq!(v["input"][2]["role"], "assistant");
    assert_eq!(v["input"][2]["content"][0]["type"], "output_text");
}

#[tokio::test]
async fn stream_responses_to_chat_prefers_explicit_non_generic_sse_event_over_json_type() {
    let frames = vec![
        "event: response.output_text.delta\ndata: {\"type\":\"response.other\",\"delta\":\"explicit\"}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.other\",\"response\":{\"status\":\"completed\"}}\n\n",
    ];
    let out = String::from_utf8(
        collect_stream(stream_responses_to_chat(
            futures::stream::iter(frames.into_iter().map(|s| Ok(Bytes::from(s)))),
            "m".into(),
        ))
        .await,
    )
    .unwrap();
    assert!(out.contains("\"content\":\"explicit\""), "got:\n{out}");
    assert!(out.contains("\"finish_reason\":\"stop\""), "got:\n{out}");
}

#[tokio::test]
async fn stream_openai_to_anthropic_forwards_error_frame_without_message_stop() {
    let chunks = vec![
        ok_chunk(br#"{"choices":[{"delta":{"role":"assistant","content":"hi"}}]}"#),
        ok_chunk(br#"{"error":{"message":"upstream failed","type":"upstream_error"}}"#),
    ];
    let out = String::from_utf8(
        collect_stream(stream_openai_to_anthropic(
            futures::stream::iter(chunks.into_iter().map(Ok)),
            "m".into(),
        ))
        .await,
    )
    .unwrap();
    assert!(out.contains("event: error"), "got:\n{out}");
    assert!(out.contains("upstream failed"), "got:\n{out}");
    assert!(!out.contains("event: message_stop"), "got:\n{out}");
}

#[tokio::test]
async fn stream_chat_to_responses_forwards_error_frame_without_completed() {
    let chunks = vec![
        ok_chunk(br#"{"id":"c1","choices":[{"delta":{"content":"hi"}}]}"#),
        ok_chunk(br#"{"error":{"message":"upstream failed","code":"server_error"}}"#),
    ];
    let out = String::from_utf8(
        collect_stream(stream_chat_to_responses(
            futures::stream::iter(chunks.into_iter().map(Ok)),
            "m".into(),
        ))
        .await,
    )
    .unwrap();
    assert!(out.contains("event: response.failed"), "got:\n{out}");
    assert!(out.contains("upstream failed"), "got:\n{out}");
    assert!(!out.contains("response.completed"), "got:\n{out}");
}

#[tokio::test]
async fn stream_anthropic_to_chat_forwards_thinking_usage_and_error() {
    // 1. thinking_delta + usage forwarding
    let frames = vec![
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m_u\",\"usage\":{\"input_tokens\":10,\"cache_read_input_tokens\":5,\"cache_creation_input_tokens\":2}}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"hmm\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":7}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    ];
    let out = String::from_utf8(
        collect_stream(stream_anthropic_to_chat(
            futures::stream::iter(frames.into_iter().map(|s| Ok(Bytes::from(s)))),
            "m".into(),
        ))
        .await,
    )
    .unwrap();
    assert!(out.contains("\"reasoning_content\":\"hmm\""), "got:\n{out}");
    assert!(out.contains("\"content\":\"ok\""), "got:\n{out}");
    assert!(out.contains("\"prompt_tokens\":17"), "got:\n{out}");
    assert!(out.contains("\"completion_tokens\":7"), "got:\n{out}");

    // 2. stream error event -> OpenAI error SSE, NOT finish_reason: "stop"
    let err_frames = vec![
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m_err\"}}\n\n",
        "event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"overloaded\"}}\n\n",
    ];
    let out_err = String::from_utf8(
        collect_stream(stream_anthropic_to_chat(
            futures::stream::iter(err_frames.into_iter().map(|s| Ok(Bytes::from(s)))),
            "m".into(),
        ))
        .await,
    )
    .unwrap();
    assert!(out_err.contains("\"error\""), "got:\n{out_err}");
    assert!(out_err.contains("overloaded"), "got:\n{out_err}");
    assert!(
        !out_err.contains("\"finish_reason\":\"stop\""),
        "got:\n{out_err}"
    );
}
