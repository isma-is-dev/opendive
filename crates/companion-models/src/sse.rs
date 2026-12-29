//! Shared server-sent-events engine for the streaming providers.
//!
//! A dialect processor turns raw `(event_name, data)` pairs into
//! StreamEvents; the engine owns the read loop, cancellation handling
//! and stream termination, so both dialects behave identically with respect
//! to `Done` events and cancellation.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::pin::Pin;

use futures_util::stream::{BoxStream, Stream};
use futures_util::StreamExt;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use companion_protocol::{FinishReason, TokenUsage, ToolCall};

use crate::error::ProviderError;
use crate::types::{ChatStream, StreamEvent};

/// Control flow returned by a dialect processor after each SSE event.
pub(crate) enum Flow {
    /// Keep reading events.
    Continue,
    /// End of stream reached ([DONE] / message_stop): drain queued events, then stop.
    Finished,
}

/// Translates one provider dialect into neutral stream events.
pub(crate) trait SseProcessor: Send + 'static {
    fn on_event(
        &mut self,
        event: &str,
        data: &str,
        out: &mut VecDeque<StreamEvent>,
    ) -> Result<Flow, ProviderError>;
    /// The transport ended without an explicit end marker: flush and finish.
    fn on_eof(&mut self, out: &mut VecDeque<StreamEvent>);
}

/// Accumulator for one in-progress tool call (keyed by index in processors).
#[derive(Debug, Default)]
pub(crate) struct ToolAccum {
    pub id: Option<String>,
    pub name: Option<String>,
    /// Raw arguments text accumulated so far.
    pub arguments: String,
}

impl ToolAccum {
    /// Build the completed tool call, parsing the accumulated arguments JSON.
    /// Empty arguments become `{}`; unparsable text is kept as a JSON string
    /// so nothing the model produced is silently dropped.
    pub fn complete(&self) -> ToolCall {
        let raw = self.arguments.trim();
        let arguments = if raw.is_empty() {
            serde_json::json!({})
        } else {
            serde_json::from_str(raw).unwrap_or_else(|_| Value::String(self.arguments.clone()))
        };
        ToolCall {
            id: self.id.clone().unwrap_or_default(),
            name: self.name.clone().unwrap_or_default(),
            arguments,
        }
    }
}

/// Drain accumulated tool calls (in index order) as completion events.
pub(crate) fn flush_tool_calls(
    accums: &mut BTreeMap<u32, ToolAccum>,
    out: &mut VecDeque<StreamEvent>,
) {
    for (_, accum) in std::mem::take(accums) {
        out.push_back(StreamEvent::ToolCallComplete(accum.complete()));
    }
}

/// Parse a usage object from either dialect (`prompt_tokens`/`input_tokens`).
pub(crate) fn parse_usage(value: &Value) -> Option<TokenUsage> {
    let input = value
        .get("prompt_tokens")
        .or_else(|| value.get("input_tokens"))
        .and_then(Value::as_u64);
    let output = value
        .get("completion_tokens")
        .or_else(|| value.get("output_tokens"))
        .and_then(Value::as_u64);
    match (input, output) {
        (None, None) => None,
        (input, output) => Some(TokenUsage {
            input_tokens: input.unwrap_or(0),
            output_tokens: output.unwrap_or(0),
        }),
    }
}

/// A stream that yields exactly one `Done { Cancelled }` event.
pub(crate) fn cancelled_stream() -> ChatStream {
    futures_util::stream::once(async { Ok(StreamEvent::done(FinishReason::Cancelled)) }).boxed()
}

/// One server-sent event after buffering lines and joining multi-line data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SseEvent {
    pub event: String,
    pub data: String,
}

/// Incremental SSE decoder that owns its line buffer across network chunks.
///
/// The decoder accepts LF, CRLF and CR line endings, ignores comments, joins
/// repeated `data:` fields with newlines and strips a leading UTF-8 BOM
/// without panicking when the BOM is split across chunks.
#[derive(Default)]
struct SseDecoder {
    prefix: Vec<u8>,
    started: bool,
    line: Vec<u8>,
    data: String,
    event: String,
    has_data: bool,
    skip_lf: bool,
}

impl SseDecoder {
    const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

    fn feed(&mut self, chunk: &[u8], out: &mut VecDeque<SseEvent>) {
        if !self.started {
            self.prefix.extend_from_slice(chunk);
            if self.prefix.len() < Self::BOM.len() && Self::BOM.starts_with(&self.prefix) {
                return;
            }
            self.started = true;
            let bytes = std::mem::take(&mut self.prefix);
            let body = bytes.strip_prefix(&Self::BOM).unwrap_or(&bytes);
            self.feed_bytes(body, out);
            return;
        }
        self.feed_bytes(chunk, out);
    }

    fn feed_bytes(&mut self, bytes: &[u8], out: &mut VecDeque<SseEvent>) {
        for &byte in bytes {
            if self.skip_lf {
                self.skip_lf = false;
                if byte == b'\n' {
                    continue;
                }
            }
            match byte {
                b'\n' => self.finish_line(out),
                b'\r' => {
                    self.finish_line(out);
                    self.skip_lf = true;
                }
                _ => self.line.push(byte),
            }
        }
    }

    fn finish_line(&mut self, out: &mut VecDeque<SseEvent>) {
        if !self.started {
            self.started = true;
            let bytes = std::mem::take(&mut self.prefix);
            let body = bytes.strip_prefix(&Self::BOM).unwrap_or(&bytes);
            self.feed_bytes(body, out);
            return;
        }
        let line = String::from_utf8_lossy(&self.line).into_owned();
        self.line.clear();
        if line.is_empty() {
            if self.has_data {
                let mut data = std::mem::take(&mut self.data);
                if data.ends_with('\n') {
                    data.pop();
                }
                out.push_back(SseEvent {
                    event: std::mem::take(&mut self.event),
                    data,
                });
            }
            self.has_data = false;
            self.event.clear();
            return;
        }
        if line.starts_with(':') {
            return;
        }
        let (field, value) = line.split_once(':').unwrap_or((&line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "data" => {
                self.data.push_str(value);
                self.data.push('\n');
                self.has_data = true;
            }
            "event" => self.event = value.to_string(),
            _ => {}
        }
    }

    fn finish(&mut self, out: &mut VecDeque<SseEvent>) {
        if !self.started {
            self.started = true;
            let bytes = std::mem::take(&mut self.prefix);
            let body = bytes.strip_prefix(&Self::BOM).unwrap_or(&bytes);
            self.feed_bytes(body, out);
        }
        if !self.line.is_empty() {
            self.finish_line(out);
        }
        if self.has_data {
            let mut data = std::mem::take(&mut self.data);
            if data.ends_with('\n') {
                data.pop();
            }
            out.push_back(SseEvent {
                event: std::mem::take(&mut self.event),
                data,
            });
            self.has_data = false;
        }
    }
}

/// Turn a byte stream from an HTTP response into parsed SSE events.
///
/// Transport errors are converted to strings so callers can attach provider
/// context; parse failures never panic on arbitrary UTF-8 chunk boundaries.
pub fn sse_events<S, B, E>(stream: S) -> BoxStream<'static, Result<SseEvent, String>>
where
    S: Stream<Item = Result<B, E>> + Send + 'static,
    B: AsRef<[u8]> + Send + 'static,
    E: fmt::Display + Send + 'static,
{
    struct State<S> {
        stream: Pin<Box<S>>,
        decoder: SseDecoder,
        queued: VecDeque<SseEvent>,
        done: bool,
    }
    let state = State {
        stream: Box::pin(stream),
        decoder: SseDecoder::default(),
        queued: VecDeque::new(),
        done: false,
    };
    futures_util::stream::unfold(state, |mut state| async move {
        loop {
            if let Some(event) = state.queued.pop_front() {
                return Some((Ok(event), state));
            }
            if state.done {
                return None;
            }
            match state.stream.next().await {
                Some(Ok(chunk)) => state.decoder.feed(chunk.as_ref(), &mut state.queued),
                Some(Err(err)) => {
                    state.done = true;
                    return Some((Err(err.to_string()), state));
                }
                None => {
                    state.done = true;
                    state.decoder.finish(&mut state.queued);
                }
            }
        }
    })
    .boxed()
}

struct SseState<P> {
    stream: BoxStream<'static, Result<(String, String), ProviderError>>,
    cancel: CancellationToken,
    pending: VecDeque<StreamEvent>,
    reading_done: bool,
    processor: P,
}

/// Drive a normalized SSE byte stream through a dialect processor.
///
/// Cancellation is checked before every read and raced against every read,
/// so cancelling ends the stream promptly with a single
/// `Done { Cancelled }` instead of hanging on a silent connection.
pub(crate) fn stream_from<P: SseProcessor>(
    stream: BoxStream<'static, Result<(String, String), ProviderError>>,
    cancel: CancellationToken,
    processor: P,
) -> ChatStream {
    let state = SseState {
        stream,
        cancel,
        pending: VecDeque::new(),
        reading_done: false,
        processor,
    };
    futures_util::stream::unfold(state, |mut st| async move {
        loop {
            if let Some(event) = st.pending.pop_front() {
                let event = Ok(event);
                return Some((event, st));
            }
            if st.reading_done {
                return None;
            }
            if st.cancel.is_cancelled() {
                st.reading_done = true;
                return Some((Ok(StreamEvent::done(FinishReason::Cancelled)), st));
            }
            let cancel = st.cancel.clone();
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    st.reading_done = true;
                    return Some((Ok(StreamEvent::done(FinishReason::Cancelled)), st));
                }
                next = st.stream.next() => {
                    match next {
                        None => {
                            st.reading_done = true;
                            st.processor.on_eof(&mut st.pending);
                        }
                        Some(Err(err)) => {
                            st.reading_done = true;
                            st.pending.clear();
                            return Some((Err(err), st));
                        }
                        Some(Ok((event_name, data))) => {
                            match st.processor.on_event(&event_name, &data, &mut st.pending) {
                                Ok(Flow::Continue) => {}
                                Ok(Flow::Finished) => {
                                    st.reading_done = true;
                                }
                                Err(err) => {
                                    st.reading_done = true;
                                    st.pending.clear();
                                    return Some((Err(err), st));
                                }
                            }
                        }
                    }
                }
            }
        }
    })
    .boxed()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn parses_bom_crlf_comments_and_multiline_data_across_chunks() {
        let chunks: Vec<Result<Vec<u8>, String>> = vec![
            Ok(vec![0xEF, 0xBB]),
            Ok(vec![
                0xBF, b':', b' ', b'k', b'e', b'e', b'p', b'\r', b'\n', b'e', b'v', b'e', b'n',
                b't', b':', b' ', b'm', b'e', b's', b's', b'a', b'g', b'e', b'\r', b'\n',
            ]),
            Ok(b"data: hola \xF0\x9F".to_vec()),
            Ok(b"\x98\x80\r\ndata: segundo\r\n\r\n".to_vec()),
            Ok(b"data:[DONE]\n\n".to_vec()),
        ];
        let events: Vec<_> = sse_events(futures_util::stream::iter(chunks))
            .collect::<Vec<_>>()
            .await;
        assert_eq!(events.len(), 2);
        let first = events[0].as_ref().unwrap();
        assert_eq!(first.event, "message");
        assert_eq!(first.data, "hola 😀\nsegundo");
        assert_eq!(events[1].as_ref().unwrap().data, "[DONE]");
        assert!(events.iter().all(Result::is_ok));
    }

    #[tokio::test]
    async fn dispatches_a_final_event_without_a_blank_line_and_reports_transport_errors() {
        let chunks: Vec<Result<Vec<u8>, String>> = vec![Ok(b"data: final".to_vec())];
        let events: Vec<_> = sse_events(futures_util::stream::iter(chunks))
            .collect::<Vec<_>>()
            .await;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].as_ref().unwrap().data, "final");

        let failed: Vec<Result<Vec<u8>, String>> = vec![Err("connection reset".into())];
        let events: Vec<_> = sse_events(futures_util::stream::iter(failed))
            .collect::<Vec<_>>()
            .await;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].as_ref().unwrap_err(), "connection reset");
    }
}
