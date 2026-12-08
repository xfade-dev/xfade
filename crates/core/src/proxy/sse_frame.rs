//! Byte-level SSE re-framing for the streaming protocol converters.
//!
//! Upstream bodies arrive in arbitrary network chunks: a chunk can end in the
//! middle of a JSON line, in the middle of an `event:`/`data:` pair, or even in
//! the middle of a multi-byte UTF-8 sequence. The converters decode and parse
//! each chunk they receive, so feeding them raw chunks silently drops split
//! events and corrupts non-ASCII text. [`reframe_sse`] buffers raw bytes and only
//! releases chunks that end on a safe boundary; decoding is then always done on
//! complete units.

use axum::body::Bytes;
use futures::{Stream, StreamExt};

/// Where a re-framed chunk is allowed to end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SseFraming {
    /// After the last complete line (`\n`). For converters that treat every
    /// `data:` line as a self-contained JSON value.
    Line,
    /// After the last complete event (blank-line terminated). For converters
    /// that pair `event:` with `data:` lines.
    Event,
}

/// Upper bound on bytes held waiting for an event boundary before falling back
/// to line framing (guards against upstreams that never send blank lines).
const MAX_EVENT_BUFFER: usize = 8 * 1024 * 1024;

/// End offset (exclusive) of the last line terminator in `buf[from..]`.
fn last_line_end(buf: &[u8], from: usize) -> Option<usize> {
    buf[from..]
        .iter()
        .rposition(|&b| b == b'\n')
        .map(|p| from + p + 1)
}

/// End offset (exclusive) of the last blank line (`\n\n` or `\n\r\n`) in
/// `buf[from..]`.
fn last_event_end(buf: &[u8], from: usize) -> Option<usize> {
    let mut best = None;
    let mut i = from;
    while i < buf.len() {
        if buf[i] == b'\n' {
            if buf.get(i + 1) == Some(&b'\n') {
                best = Some(i + 2);
                i += 2;
                continue;
            }
            if buf.get(i + 1) == Some(&b'\r') && buf.get(i + 2) == Some(&b'\n') {
                best = Some(i + 3);
                i += 3;
                continue;
            }
        }
        i += 1;
    }
    best
}

/// Re-chunk `upstream` so every emitted chunk ends on a `framing` boundary.
/// Any remainder is flushed when the upstream ends; an upstream error is
/// forwarded immediately.
pub(crate) fn reframe_sse<S>(
    upstream: S,
    framing: SseFraming,
) -> impl Stream<Item = std::io::Result<Bytes>> + Send + 'static
where
    S: Stream<Item = std::io::Result<Bytes>> + Send + 'static,
{
    struct State {
        upstream: std::pin::Pin<Box<dyn Stream<Item = std::io::Result<Bytes>> + Send>>,
        buf: Vec<u8>,
        /// Bytes already scanned and known to hold no boundary.
        scanned: usize,
        finished: bool,
    }

    let init = State {
        upstream: Box::pin(upstream),
        buf: Vec::new(),
        scanned: 0,
        finished: false,
    };

    futures::stream::unfold(init, move |mut st| async move {
        loop {
            if st.finished {
                return None;
            }
            match st.upstream.next().await {
                None => {
                    st.finished = true;
                    if st.buf.is_empty() {
                        return None;
                    }
                    let rest = std::mem::take(&mut st.buf);
                    return Some((Ok(Bytes::from(rest)), st));
                }
                Some(Err(e)) => {
                    st.finished = true;
                    return Some((Err(e), st));
                }
                Some(Ok(chunk)) => {
                    // Re-scan a few bytes back: a `\n\r\n` terminator may
                    // straddle the previous chunk boundary.
                    let from = st.scanned.saturating_sub(2);
                    st.buf.extend_from_slice(&chunk);
                    let mut end = match framing {
                        SseFraming::Line => last_line_end(&st.buf, from),
                        SseFraming::Event => last_event_end(&st.buf, from),
                    };
                    if end.is_none()
                        && framing == SseFraming::Event
                        && st.buf.len() > MAX_EVENT_BUFFER
                    {
                        end = last_line_end(&st.buf, from);
                    }
                    match end {
                        Some(end) => {
                            let rest = st.buf.split_off(end);
                            let out = std::mem::replace(&mut st.buf, rest);
                            st.scanned = 0;
                            return Some((Ok(Bytes::from(out)), st));
                        }
                        None => st.scanned = st.buf.len(),
                    }
                }
            }
        }
    })
    // Callers may poll again after the end; `unfold` panics if they do.
    .fuse()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::convert::{
        stream_anthropic_to_chat, stream_chat_to_responses, stream_openai_to_anthropic,
        stream_responses_to_chat,
    };
    use crate::proxy::convert_gemini::{stream_chat_to_gemini, stream_gemini_to_chat};

    async fn collect(
        s: impl Stream<Item = std::io::Result<Bytes>> + Send + 'static,
    ) -> Vec<Vec<u8>> {
        s.map(|r| r.unwrap().to_vec()).collect().await
    }

    fn chunked(parts: Vec<Vec<u8>>) -> impl Stream<Item = std::io::Result<Bytes>> + Send + 'static {
        futures::stream::iter(parts.into_iter().map(|p| Ok(Bytes::from(p))))
    }

    /// Split `data` into two chunks at `pos`.
    fn two(data: &[u8], pos: usize) -> Vec<Vec<u8>> {
        vec![data[..pos].to_vec(), data[pos..].to_vec()]
    }

    async fn run_to_string(
        s: impl Stream<Item = std::io::Result<Bytes>> + Send + 'static,
    ) -> String {
        let out: Vec<u8> = collect(s).await.into_iter().flatten().collect();
        String::from_utf8(out).unwrap()
    }

    /// Concatenate every string found under `key` in `data:` payloads of an SSE
    /// body (order preserved).
    fn texts(sse: &str, pick: fn(&serde_json::Value) -> Option<String>) -> String {
        sse.lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|d| serde_json::from_str::<serde_json::Value>(d.trim()).ok())
            .filter_map(|v| pick(&v))
            .collect()
    }

    #[tokio::test]
    async fn line_framing_never_splits_a_line_or_utf8() {
        let data = "data: 你好\ndata: 世界\n".as_bytes();
        for pos in 0..=data.len() {
            let out = collect(reframe_sse(chunked(two(data, pos)), SseFraming::Line)).await;
            for chunk in &out {
                assert!(std::str::from_utf8(chunk).is_ok(), "split at {pos}");
                assert!(chunk.ends_with(b"\n"), "split at {pos}");
            }
            assert_eq!(out.concat(), data, "split at {pos}");
        }
    }

    #[tokio::test]
    async fn event_framing_ends_on_blank_line_lf_and_crlf() {
        for sep in ["\n\n", "\r\n\r\n"] {
            let data = format!("event: a{sep}event: b\r\ndata: 你好{sep}event: c\n");
            let data = data.as_bytes();
            for pos in 0..=data.len() {
                let out = collect(reframe_sse(chunked(two(data, pos)), SseFraming::Event)).await;
                assert_eq!(out.concat(), data, "sep {sep:?} split at {pos}");
                // Every chunk except possibly the trailing remainder is a
                // whole number of events.
                for chunk in &out[..out.len().saturating_sub(1)] {
                    let s = std::str::from_utf8(chunk).unwrap();
                    assert!(
                        s.ends_with("\n\n") || s.ends_with("\n\r\n"),
                        "sep {sep:?} split at {pos}: {s:?}"
                    );
                }
            }
        }
    }

    #[tokio::test]
    async fn byte_by_byte_delivery_is_reassembled() {
        let data = "event: x\ndata: {\"t\":\"你好\"}\n\nevent: y\ndata: 1\n\n".as_bytes();
        let parts: Vec<Vec<u8>> = data.iter().map(|b| vec![*b]).collect();
        let out = collect(reframe_sse(chunked(parts), SseFraming::Event)).await;
        assert_eq!(out.len(), 2);
        assert_eq!(out.concat(), data);
    }

    #[tokio::test]
    async fn upstream_error_is_forwarded_and_ends_the_stream() {
        let s = futures::stream::iter(vec![
            Ok(Bytes::from_static(b"data: 1\n")),
            Err(std::io::Error::other("boom")),
            Ok(Bytes::from_static(b"data: 2\n")),
        ]);
        let items: Vec<_> = reframe_sse(s, SseFraming::Line).collect().await;
        assert_eq!(items.len(), 2);
        assert!(items[0].is_ok());
        assert!(items[1].is_err());
    }

    const OPENAI_SSE: &str = concat!(
        "data: {\"id\":\"1\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"你好世界\"}}]}\n\n",
        "data: {\"id\":\"1\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
        "data: [DONE]\n\n",
    );

    #[tokio::test]
    async fn openai_to_anthropic_survives_every_split_point() {
        let data = OPENAI_SSE.as_bytes();
        let pick = |v: &serde_json::Value| {
            v.pointer("/delta/text")
                .and_then(|t| t.as_str())
                .map(String::from)
        };
        for pos in 0..=data.len() {
            let out = run_to_string(stream_openai_to_anthropic(
                chunked(two(data, pos)),
                "m".into(),
            ))
            .await;
            assert_eq!(texts(&out, pick), "你好世界", "split at {pos}");
        }
    }

    #[tokio::test]
    async fn chat_to_responses_survives_every_split_point() {
        let data = OPENAI_SSE.as_bytes();
        let pick = |v: &serde_json::Value| {
            (v.get("type").and_then(|t| t.as_str()) == Some("response.output_text.delta"))
                .then(|| v.get("delta").and_then(|d| d.as_str()).map(String::from))
                .flatten()
        };
        for pos in 0..=data.len() {
            let out = run_to_string(stream_chat_to_responses(
                chunked(two(data, pos)),
                "m".into(),
            ))
            .await;
            assert_eq!(texts(&out, pick), "你好世界", "split at {pos}");
        }
    }

    const ANTHROPIC_SSE: &str = concat!(
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"model\":\"x\",\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
        "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
        "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"你好世界\"}}\n\n",
        "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
        "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":2}}\n\n",
        "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
    );

    #[tokio::test]
    async fn anthropic_to_chat_survives_every_split_point() {
        let data = ANTHROPIC_SSE.as_bytes();
        let pick = |v: &serde_json::Value| {
            v.pointer("/choices/0/delta/content")
                .and_then(|t| t.as_str())
                .map(String::from)
        };
        for pos in 0..=data.len() {
            let out = run_to_string(stream_anthropic_to_chat(
                chunked(two(data, pos)),
                "m".into(),
            ))
            .await;
            assert_eq!(texts(&out, pick), "你好世界", "split at {pos}");
        }
    }

    const RESPONSES_SSE: &str = concat!(
        "event: response.created\ndata: {\"type\":\"response.created\",\"response\":{\"id\":\"r1\",\"model\":\"x\"}}\n\n",
        "event: response.output_text.delta\ndata: {\"type\":\"response.output_text.delta\",\"delta\":\"你好世界\"}\n\n",
        "event: response.completed\ndata: {\"type\":\"response.completed\",\"response\":{\"id\":\"r1\",\"status\":\"completed\",\"usage\":{\"input_tokens\":1,\"output_tokens\":2,\"total_tokens\":3}}}\n\n",
    );

    #[tokio::test]
    async fn responses_to_chat_survives_every_split_point() {
        let data = RESPONSES_SSE.as_bytes();
        let pick = |v: &serde_json::Value| {
            v.pointer("/choices/0/delta/content")
                .and_then(|t| t.as_str())
                .map(String::from)
        };
        for pos in 0..=data.len() {
            let out = run_to_string(stream_responses_to_chat(
                chunked(two(data, pos)),
                "m".into(),
            ))
            .await;
            assert_eq!(texts(&out, pick), "你好世界", "split at {pos}");
        }
    }

    const GEMINI_SSE: &str = concat!(
        "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"你好世界\"}]}}]}\r\n\r\n",
        "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"!\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":1,\"candidatesTokenCount\":2}}\r\n\r\n",
    );

    #[tokio::test]
    async fn gemini_to_chat_survives_every_split_point() {
        let data = GEMINI_SSE.as_bytes();
        let pick = |v: &serde_json::Value| {
            v.pointer("/choices/0/delta/content")
                .and_then(|t| t.as_str())
                .map(String::from)
        };
        for pos in 0..=data.len() {
            let out =
                run_to_string(stream_gemini_to_chat(chunked(two(data, pos)), "m".into())).await;
            assert_eq!(texts(&out, pick), "你好世界!", "split at {pos}");
        }
    }

    #[tokio::test]
    async fn chat_to_gemini_survives_every_split_point() {
        let data = OPENAI_SSE.as_bytes();
        let pick = |v: &serde_json::Value| {
            v.pointer("/candidates/0/content/parts/0/text")
                .and_then(|t| t.as_str())
                .map(String::from)
        };
        for pos in 0..=data.len() {
            let out =
                run_to_string(stream_chat_to_gemini(chunked(two(data, pos)), "m".into())).await;
            assert_eq!(texts(&out, pick), "你好世界", "split at {pos}");
        }
    }
}
