//! Shared server-sent-events engine for the streaming providers.
//!
//! A dialect processor turns raw `(event_name, data)` pairs into
//! StreamEvents; the engine owns the read loop, cancellation handling
//! and stream termination, so both dialects behave identically with respect
//! to `Done` events and cancellation.

use std::collections::{BTreeMap, VecDeque};

use futures_util::{stream::BoxStream, StreamExt};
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
