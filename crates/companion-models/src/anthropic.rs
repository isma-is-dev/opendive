//! Anthropic Messages API provider (native dialect).
//!
//! POSTs to `{base}/v1/messages` with an `x-api-key` header and
//! `anthropic-version: 2023-06-01`. System turns are concatenated into the
//! top-level `system` field; tool results become `user` messages holding
//! `tool_result` blocks; images become base64 `image` blocks.
//!
//! Anthropic also offers a models endpoint, but it is optional: this
//! provider reports the models declared in its configuration
//! (`default_models` / `default_model`) and says so in each entry's notes.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use async_trait::async_trait;
use companion_protocol::{
    FinishReason, ModelCapabilities, ModelInfo, ModelRef, ProviderConfig, ProviderKind,
};
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

use crate::error::ProviderError;
use crate::net::{
    apply_headers, build_client, check_policy, free_heuristic, map_status, resolved_api_key,
    AuthStyle,
};
use crate::provider::ModelProvider;
use crate::sse::{
    cancelled_stream, flush_tool_calls, parse_usage, stream_from, Flow, SseProcessor, ToolAccum,
};
use crate::types::{ChatRequest, ChatStream, ChatTurn, NetworkPolicy, StreamEvent};

const ANTHROPIC_VERSION: &str = "2023-06-01";
/// Anthropic requires an explicit cap; used when the caller did not set one.
const DEFAULT_MAX_TOKENS: u32 = 4096;

/// Provider for the Anthropic Messages API.
///
/// The API key is resolved once at construction (config value or the
/// environment variable named by `api_key_env`) and is never logged.
pub struct AnthropicProvider {
    config: ProviderConfig,
    policy: NetworkPolicy,
    client: reqwest::Client,
    api_key: Option<String>,
    base_url: String,
    local: bool,
}

impl std::fmt::Debug for AnthropicProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AnthropicProvider")
            .field("id", &self.config.id)
            .field("kind", &self.config.kind)
            .field("base_url", &self.base_url)
            .field("local", &self.local)
            .field("has_api_key", &self.api_key.is_some())
            .finish()
    }
}

impl AnthropicProvider {
    /// Create a provider with a default HTTP client (10s connect timeout).
    ///
    /// Fails with a Config error when no API key can be resolved: the native
    /// Messages API always requires one.
    pub fn new(config: ProviderConfig, policy: NetworkPolicy) -> Result<Self, ProviderError> {
        let client = build_client()?;
        Self::with_client(config, policy, client)
    }

    /// Create a provider around a caller-supplied HTTP client.
    pub fn with_client(
        config: ProviderConfig,
        policy: NetworkPolicy,
        client: reqwest::Client,
    ) -> Result<Self, ProviderError> {
        let base_url = config.resolved_base_url().ok_or_else(|| {
            ProviderError::Config(format!(
                "provider '{}' has no base URL configured",
                config.id
            ))
        })?;
        let api_key = resolved_api_key(&config);
        if api_key.is_none() {
            return Err(ProviderError::Config(format!(
                "provider '{}' (Anthropic) requires an API key, but none was configured (api_key / api_key_env)",
                config.id
            )));
        }
        let local = config.is_local();
        Ok(Self {
            config,
            policy,
            client,
            api_key,
            base_url,
            local,
        })
    }

    /// The resolved endpoint base URL (no trailing slash).
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Messages endpoint. Accepts both `https://api.anthropic.com` (the
    /// default, no suffix) and a user-supplied base already ending in `/v1`.
    fn messages_url(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if base.ends_with("/v1") {
            format!("{base}/messages")
        } else {
            format!("{base}/v1/messages")
        }
    }

    fn models_url(&self) -> String {
        let base = self.base_url.trim_end_matches('/');
        if base.ends_with("/v1") {
            format!("{base}/models")
        } else {
            format!("{base}/v1/models")
        }
    }

    fn authorized(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let builder = apply_headers(
            builder,
            &self.config,
            self.api_key.as_deref(),
            AuthStyle::AnthropicKey,
        );
        builder.header("anthropic-version", ANTHROPIC_VERSION)
    }
}

#[async_trait]
impl ModelProvider for AnthropicProvider {
    fn id(&self) -> &str {
        &self.config.id
    }

    fn kind(&self) -> ProviderKind {
        ProviderKind::Anthropic
    }

    fn local(&self) -> bool {
        self.local
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        // Declared, not discovered: the configured default models are the
        // source of truth here, and no request is made.
        let mut ids: Vec<String> = self.config.default_models.clone();
        if let Some(single) = &self.config.default_model {
            if !ids.iter().any(|id| id == single) {
                ids.push(single.clone());
            }
        }
        Ok(ids
            .into_iter()
            .map(|id| ModelInfo {
                reference: ModelRef::new(self.config.id.clone(), id.clone()),
                name: id.clone(),
                context_window: None,
                capabilities: ModelCapabilities {
                    text: true,
                    streaming: true,
                    tool_calling: true,
                    vision: true,
                    audio_input: false,
                    audio_output: false,
                    structured_output: false,
                    reasoning: false,
                },
                local: self.local,
                free: if free_heuristic(&id) { Some(true) } else { None },
                quantization: None,
                memory_gb: None,
                notes: Some("Declared in provider configuration, not discovered (declared, not discovered).".to_string()),
                source: Some("declared".to_string()),
            })
            .collect())
    }

    async fn chat_stream(
        &self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<ChatStream, ProviderError> {
        let url = self.messages_url();
        check_policy(self.policy, &url)?;
        if cancel.is_cancelled() {
            return Ok(cancelled_stream());
        }
        let stream_requested = request.stream;
        let body = build_messages_body(&request);
        debug!(provider = %self.config.id, model = %request.model, stream = stream_requested, "starting anthropic completion");
        let mut builder = self.client.post(&url).json(&body);
        if !stream_requested {
            builder = builder.timeout(Duration::from_secs(120));
        }
        let builder = self.authorized(builder);
        let send_result = {
            let token = cancel.clone();
            tokio::select! {
                biased;
                _ = token.cancelled() => return Ok(cancelled_stream()),
                res = builder.send() => res,
            }
        };
        let response = send_result.map_err(|e| {
            ProviderError::Network(format!(
                "POST {url} failed for provider '{}': {e}",
                self.config.id
            ))
        })?;
        if !response.status().is_success() {
            if cancel.is_cancelled() {
                return Ok(cancelled_stream());
            }
            let token = cancel.clone();
            let status = response.status().as_u16();
            let body_result = tokio::select! {
                biased;
                _ = token.cancelled() => return Ok(cancelled_stream()),
                text = response.text() => text,
            };
            let body_text = body_result.unwrap_or_default();
            warn!(provider = %self.config.id, status, "anthropic provider returned an error status");
            return Err(map_status(status, &body_text));
        }
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !stream_requested || content_type.contains("application/json") {
            let token = cancel.clone();
            let text_result = tokio::select! {
                biased;
                _ = token.cancelled() => return Ok(cancelled_stream()),
                text = response.text() => text,
            };
            let text = text_result.map_err(|e| {
                ProviderError::Network(format!(
                    "reading response from provider '{}' failed: {e}",
                    self.config.id
                ))
            })?;
            if text.trim_start().starts_with("data:") || text.trim_start().starts_with("event:") {
                // Some servers answer SSE even when stream=false was asked.
                let events = events_from_sse_text(&text)?;
                return Ok(futures_util::stream::iter(
                    events.into_iter().map(Ok::<StreamEvent, ProviderError>),
                )
                .boxed());
            }
            let value: Value = serde_json::from_str(&text).map_err(|e| {
                ProviderError::InvalidResponse(format!(
                    "provider '{}' returned malformed JSON: {e}",
                    self.config.id
                ))
            })?;
            if value.get("type").and_then(Value::as_str) == Some("error") {
                return Err(ProviderError::InvalidResponse(format!(
                    "anthropic error response: {}",
                    crate::net::truncate_str(&text, 300)
                )));
            }
            let events = events_from_message_json(&value)?;
            return Ok(futures_util::stream::iter(
                events.into_iter().map(Ok::<StreamEvent, ProviderError>),
            )
            .boxed());
        }
        let provider_id = self.config.id.clone();
        let normalized = response
            .bytes_stream()
            .eventsource()
            .map(move |res| {
                res.map(|ev| (ev.event, ev.data)).map_err(|e| {
                    ProviderError::Network(format!(
                        "SSE stream error from provider '{provider_id}': {e}"
                    ))
                })
            })
            .boxed();
        Ok(stream_from(
            normalized,
            cancel,
            AnthropicProcessor::default(),
        ))
    }

    async fn health(&self) -> Result<bool, ProviderError> {
        let url = self.models_url();
        check_policy(self.policy, &url)?;
        let request = self
            .authorized(self.client.get(&url))
            .timeout(Duration::from_secs(30));
        match request.send().await {
            Ok(response) => Ok(response.status().is_success()),
            Err(_) => Ok(false),
        }
    }
}

/// Split an image payload into `(media_type, base64_data)`.
/// Accepts raw base64 or a `data:<media>;base64,<data>` URL.
fn split_image(image: &str) -> (String, String) {
    if let Some(rest) = image.strip_prefix("data:") {
        if let Some((media, data)) = rest.split_once(';') {
            let media = if media.is_empty() {
                "image/png".to_string()
            } else {
                media.to_string()
            };
            let data = data.strip_prefix("base64,").unwrap_or(data);
            // `rest` was "<media>;base64,<data>": split_once(';') consumed the
            // separator; strip a leading "base64," marker if present, else the
            // remainder after the first comma is the payload.
            let payload = match data.split_once(',') {
                Some((_, payload)) => payload.to_string(),
                None => data.to_string(),
            };
            return (media, payload);
        }
    }
    ("image/png".to_string(), image.to_string())
}

fn image_block(image: &str) -> Value {
    let (media_type, data) = split_image(image);
    serde_json::json!({
        "type": "image",
        "source": { "type": "base64", "media_type": media_type, "data": data },
    })
}

/// Build the Messages API request body from a neutral request.
fn build_messages_body(request: &ChatRequest) -> Value {
    let mut system_parts: Vec<&str> = Vec::new();
    let mut messages: Vec<Value> = Vec::new();
    let mut index = 0;
    while index < request.turns.len() {
        match &request.turns[index] {
            ChatTurn::System { content } => {
                system_parts.push(content.as_str());
                index += 1;
            }
            ChatTurn::User { content, images } => {
                if images.is_empty() {
                    messages.push(serde_json::json!({ "role": "user", "content": content }));
                } else {
                    let mut blocks = vec![serde_json::json!({ "type": "text", "text": content })];
                    for image in images {
                        blocks.push(image_block(image));
                    }
                    messages.push(serde_json::json!({ "role": "user", "content": blocks }));
                }
                index += 1;
            }
            ChatTurn::Assistant {
                content,
                tool_calls,
            } => {
                if tool_calls.is_empty() {
                    messages.push(serde_json::json!({ "role": "assistant", "content": content }));
                } else {
                    let mut blocks: Vec<Value> = Vec::new();
                    if !content.is_empty() {
                        blocks.push(serde_json::json!({ "type": "text", "text": content }));
                    }
                    for call in tool_calls {
                        blocks.push(serde_json::json!({
                            "type": "tool_use", "id": call.id, "name": call.name, "input": call.arguments,
                        }));
                    }
                    messages.push(serde_json::json!({ "role": "assistant", "content": blocks }));
                }
                index += 1;
            }
            ChatTurn::Tool { .. } => {
                // Coalesce consecutive tool results into one user message.
                let mut blocks: Vec<Value> = Vec::new();
                while index < request.turns.len() {
                    match &request.turns[index] {
                        ChatTurn::Tool {
                            tool_call_id,
                            content,
                            ..
                        } => {
                            blocks.push(serde_json::json!({
                                "type": "tool_result", "tool_use_id": tool_call_id, "content": content,
                            }));
                            index += 1;
                        }
                        _ => break,
                    }
                }
                messages.push(serde_json::json!({ "role": "user", "content": blocks }));
            }
        }
    }

    let mut body = Map::new();
    body.insert("model".into(), Value::String(request.model.clone()));
    body.insert(
        "max_tokens".into(),
        serde_json::json!(request.max_tokens.unwrap_or(DEFAULT_MAX_TOKENS)),
    );
    body.insert("messages".into(), Value::Array(messages));
    if !system_parts.is_empty() {
        body.insert("system".into(), Value::String(system_parts.join("\n\n")));
    }
    body.insert("stream".into(), Value::Bool(request.stream));
    if let Some(temperature) = request.temperature {
        body.insert("temperature".into(), serde_json::json!(temperature));
    }
    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                serde_json::json!({
                    "name": tool.name, "description": tool.description, "input_schema": tool.parameters,
                })
            })
            .collect();
        body.insert("tools".into(), Value::Array(tools));
    }
    Value::Object(body)
}

/// Map an Anthropic `stop_reason` to the neutral enum.
pub(crate) fn map_anthropic_finish(reason: &str) -> FinishReason {
    match reason {
        "tool_use" => FinishReason::ToolCalls,
        "max_tokens" => FinishReason::Length,
        "refusal" | "content_filter" => FinishReason::ContentFilter,
        // end_turn, stop_sequence, pause_turn and anything else normal.
        _ => FinishReason::Stop,
    }
}

/// Translate a complete (non-streaming) Messages JSON body into events.
pub(crate) fn events_from_message_json(value: &Value) -> Result<Vec<StreamEvent>, ProviderError> {
    let mut events = Vec::new();
    let mut saw_tools = false;
    if let Some(blocks) = value.get("content").and_then(Value::as_array) {
        for block in blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(text) = block
                        .get("text")
                        .and_then(Value::as_str)
                        .filter(|t| !t.is_empty())
                    {
                        events.push(StreamEvent::TextDelta(text.to_string()));
                    }
                }
                Some("tool_use") => {
                    saw_tools = true;
                    let call = companion_protocol::ToolCall {
                        id: block
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        name: block
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        arguments: block
                            .get("input")
                            .cloned()
                            .unwrap_or_else(|| serde_json::json!({})),
                    };
                    events.push(StreamEvent::ToolCallDelta {
                        index: 0,
                        id: Some(call.id.clone()),
                        name: Some(call.name.clone()),
                        arguments_delta: serde_json::to_string(&call.arguments).unwrap_or_default(),
                    });
                    events.push(StreamEvent::ToolCallComplete(call));
                }
                // thinking / redacted_thinking blocks are not assistant text.
                _ => {}
            }
        }
    }
    if let Some(usage) = value.get("usage").and_then(parse_usage) {
        events.push(StreamEvent::Usage(usage));
    }
    let finish = value
        .get("stop_reason")
        .and_then(Value::as_str)
        .map(map_anthropic_finish)
        .unwrap_or(if saw_tools {
            FinishReason::ToolCalls
        } else {
            FinishReason::Stop
        });
    events.push(StreamEvent::done(finish));
    Ok(events)
}

/// Fold a complete SSE document (already buffered) through the streaming
/// processor. Used when a server sends SSE despite stream=false.
fn events_from_sse_text(text: &str) -> Result<Vec<StreamEvent>, ProviderError> {
    let mut processor = AnthropicProcessor::default();
    let mut pending: VecDeque<StreamEvent> = VecDeque::new();
    let mut event_name = "message";
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("event:") {
            event_name = name.trim();
        } else if let Some(data) = line.strip_prefix("data:") {
            if matches!(
                processor.on_event(event_name, data.trim(), &mut pending)?,
                Flow::Finished
            ) {
                break;
            }
            event_name = "message";
        }
    }
    processor.on_eof(&mut pending);
    Ok(pending.into_iter().collect())
}
/// Dialect processor for Anthropic SSE events.
#[derive(Debug, Default)]
struct AnthropicProcessor {
    tool_calls: BTreeMap<u32, ToolAccum>,
    input_tokens: u64,
    output_tokens: u64,
    has_usage: bool,
    finish_reason: Option<FinishReason>,
    saw_tool_use: bool,
    flushed: bool,
}

impl AnthropicProcessor {
    fn flush_finish(&mut self, out: &mut VecDeque<StreamEvent>) {
        if self.flushed {
            return;
        }
        self.flushed = true;
        let had_tools = self.saw_tool_use || !self.tool_calls.is_empty();
        flush_tool_calls(&mut self.tool_calls, out);
        if self.has_usage {
            out.push_back(StreamEvent::Usage(companion_protocol::TokenUsage {
                input_tokens: self.input_tokens,
                output_tokens: self.output_tokens,
            }));
        }
        let reason = self.finish_reason.take().unwrap_or(if had_tools {
            FinishReason::ToolCalls
        } else {
            FinishReason::Stop
        });
        out.push_back(StreamEvent::done(reason));
    }
}

impl SseProcessor for AnthropicProcessor {
    fn on_event(
        &mut self,
        event: &str,
        data: &str,
        out: &mut VecDeque<StreamEvent>,
    ) -> Result<Flow, ProviderError> {
        let data = data.trim();
        if data.is_empty() {
            return Ok(Flow::Continue);
        }
        let value: Value = serde_json::from_str(data).map_err(|e| {
            ProviderError::InvalidResponse(format!("malformed Anthropic SSE JSON chunk: {e}"))
        })?;
        // The JSON `type` is authoritative; the SSE event name is a fallback.
        let event_type = value.get("type").and_then(Value::as_str).unwrap_or(event);
        match event_type {
            "message_start" => {
                if let Some(usage) = value
                    .get("message")
                    .and_then(|m| m.get("usage"))
                    .or_else(|| value.get("usage"))
                {
                    if let Some(parsed) = parse_usage(usage) {
                        self.input_tokens = parsed.input_tokens;
                        self.output_tokens = parsed.output_tokens;
                        self.has_usage = true;
                    }
                }
            }
            "content_block_start" => {
                let index = value.get("index").and_then(Value::as_u64).unwrap_or(0) as u32;
                let block = value.get("content_block");
                match block.and_then(|b| b.get("type")).and_then(Value::as_str) {
                    Some("text") => {
                        if let Some(text) = block
                            .and_then(|b| b.get("text"))
                            .and_then(Value::as_str)
                            .filter(|t| !t.is_empty())
                        {
                            out.push_back(StreamEvent::TextDelta(text.to_string()));
                        }
                    }
                    Some("tool_use") => {
                        self.saw_tool_use = true;
                        let id = block
                            .and_then(|b| b.get("id"))
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        let name = block
                            .and_then(|b| b.get("name"))
                            .and_then(Value::as_str)
                            .map(str::to_string);
                        let input = block.and_then(|b| b.get("input"));
                        let initial = match input {
                            Some(Value::Object(obj)) if obj.is_empty() => String::new(),
                            Some(other) => serde_json::to_string(other).unwrap_or_default(),
                            None => String::new(),
                        };
                        let accum = self.tool_calls.entry(index).or_default();
                        accum.id = id.clone();
                        accum.name = name.clone();
                        // An empty initial `{}` is a placeholder; the real
                        // arguments arrive as input_json_delta fragments.
                        if accum.arguments.is_empty() {
                            accum.arguments = initial;
                        }
                        out.push_back(StreamEvent::ToolCallDelta {
                            index,
                            id,
                            name,
                            arguments_delta: String::new(),
                        });
                    }
                    _ => {}
                }
            }
            "content_block_delta" => {
                let index = value.get("index").and_then(Value::as_u64).unwrap_or(0) as u32;
                let delta = value.get("delta");
                match delta.and_then(|d| d.get("type")).and_then(Value::as_str) {
                    Some("text_delta") => {
                        if let Some(text) = delta
                            .and_then(|d| d.get("text"))
                            .and_then(Value::as_str)
                            .filter(|t| !t.is_empty())
                        {
                            out.push_back(StreamEvent::TextDelta(text.to_string()));
                        }
                    }
                    Some("input_json_delta") => {
                        let fragment = delta
                            .and_then(|d| d.get("partial_json"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        self.tool_calls
                            .entry(index)
                            .or_default()
                            .arguments
                            .push_str(&fragment);
                        out.push_back(StreamEvent::ToolCallDelta {
                            index,
                            id: None,
                            name: None,
                            arguments_delta: fragment,
                        });
                    }
                    // thinking_delta / signature_delta: not assistant text.
                    _ => {}
                }
            }
            "content_block_stop" => {
                let index = value.get("index").and_then(Value::as_u64).unwrap_or(0) as u32;
                if let Some(accum) = self.tool_calls.remove(&index) {
                    out.push_back(StreamEvent::ToolCallComplete(accum.complete()));
                }
            }
            "message_delta" => {
                if let Some(reason) = value
                    .get("delta")
                    .and_then(|d| d.get("stop_reason"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    self.finish_reason = Some(map_anthropic_finish(reason));
                }
                if let Some(usage) = value.get("usage") {
                    if let Some(parsed) = parse_usage(usage) {
                        // message_delta carries cumulative output; input may
                        // only be present on message_start, so keep whichever
                        // values this chunk actually reports.
                        if usage.get("input_tokens").and_then(Value::as_u64).is_some() {
                            self.input_tokens = parsed.input_tokens;
                        }
                        if usage.get("output_tokens").and_then(Value::as_u64).is_some() {
                            self.output_tokens = parsed.output_tokens;
                        }
                        self.has_usage = true;
                    }
                }
            }
            "message_stop" => {
                self.flush_finish(out);
                return Ok(Flow::Finished);
            }
            "ping" => {}
            "error" => {
                let message = value
                    .get("error")
                    .and_then(|e| e.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("unknown anthropic error");
                return Err(ProviderError::InvalidResponse(format!(
                    "anthropic error event: {message}"
                )));
            }
            _ => {}
        }
        Ok(Flow::Continue)
    }

    fn on_eof(&mut self, out: &mut VecDeque<StreamEvent>) {
        self.flush_finish(out);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{ChatTurn, ToolSpec};
    use axum::{
        http::HeaderMap,
        response::{
            sse::{Event, KeepAlive, Sse},
            IntoResponse, Response,
        },
        routing::post,
        Json, Router,
    };
    use companion_protocol::{FinishReason as FR, TokenUsage};
    use futures_util::StreamExt;
    use std::convert::Infallible;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct MockState {
        events: Vec<(String, String)>,
        captured: Arc<Mutex<Vec<Value>>>,
        headers: Arc<Mutex<Vec<(String, String)>>>,
        json: Option<Value>,
    }

    async fn messages_handler(
        axum::extract::State(state): axum::extract::State<MockState>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> Response {
        {
            let mut recorded = state.headers.lock().unwrap();
            for name in ["x-api-key", "anthropic-version", "content-type"] {
                if let Some(value) = headers.get(name).and_then(|v| v.to_str().ok()) {
                    recorded.push((name.to_string(), value.to_string()));
                }
            }
        }
        state.captured.lock().unwrap().push(body);
        if let Some(json) = &state.json {
            return Json(json.clone()).into_response();
        }
        let stream =
            futures_util::stream::iter(state.events.clone().into_iter().map(|(event, data)| {
                Ok::<_, Infallible>(Event::default().event(event).data(data))
            }));
        Sse::new(stream)
            .keep_alive(
                KeepAlive::new()
                    .interval(Duration::from_secs(3600))
                    .text(""),
            )
            .into_response()
    }

    async fn serve(state: MockState) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let router = Router::new()
            .route("/v1/messages", post(messages_handler))
            .with_state(state);
        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        format!("http://127.0.0.1:{port}")
    }

    fn config(base: String) -> ProviderConfig {
        ProviderConfig {
            id: "anthropic-mock".into(),
            kind: ProviderKind::Anthropic,
            name: "Anthropic mock".into(),
            base_url: Some(base),
            api_key_env: None,
            api_key: Some("sk-ant-test".into()),
            enabled: true,
            default_models: vec!["claude-test".into()],
            local: None,
            default_model: None,
            headers: Default::default(),
            remote_authorized: None,
        }
    }

    async fn collect(mut stream: ChatStream) -> Vec<StreamEvent> {
        let mut out = Vec::new();
        while let Some(item) = StreamExt::next(&mut stream).await {
            out.push(item.unwrap());
        }
        out
    }

    fn ev(event: &str, data: Value) -> (String, String) {
        (event.to_string(), data.to_string())
    }

    #[tokio::test]
    async fn anthropic_sse_stream_text_tools_usage_and_request_shape() {
        let state = MockState {
            events: vec![
                ev(
                    "message_start",
                    serde_json::json!({"type": "message_start", "message": {"usage": {"input_tokens": 10, "output_tokens": 1}}}),
                ),
                ev(
                    "content_block_start",
                    serde_json::json!({"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
                ),
                ev(
                    "content_block_delta",
                    serde_json::json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "Hel"}}),
                ),
                ev(
                    "content_block_delta",
                    serde_json::json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "lo"}}),
                ),
                ev(
                    "content_block_stop",
                    serde_json::json!({"type": "content_block_stop", "index": 0}),
                ),
                ev(
                    "content_block_start",
                    serde_json::json!({"type": "content_block_start", "index": 1, "content_block": {"type": "tool_use", "id": "toolu_1", "name": "get_weather", "input": {}}}),
                ),
                ev(
                    "content_block_delta",
                    serde_json::json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "{\"city\":"}}),
                ),
                ev(
                    "content_block_delta",
                    serde_json::json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "\"Paris\"}"}}),
                ),
                ev(
                    "content_block_stop",
                    serde_json::json!({"type": "content_block_stop", "index": 1}),
                ),
                ev(
                    "message_delta",
                    serde_json::json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {"output_tokens": 5}}),
                ),
                ev("message_stop", serde_json::json!({"type": "message_stop"})),
            ],
            ..Default::default()
        };
        let base = serve(state.clone()).await;
        let provider = AnthropicProvider::new(config(base), NetworkPolicy::AllowAll).unwrap();
        let request = ChatRequest::new(
            "claude-test",
            vec![
                ChatTurn::system("first instruction"),
                ChatTurn::system("second instruction"),
                ChatTurn::user_with_images("look", vec!["data:image/png;base64,QUJD".into()]),
                ChatTurn::Assistant {
                    content: String::new(),
                    tool_calls: vec![companion_protocol::ToolCall {
                        id: "toolu_0".into(),
                        name: "get_weather".into(),
                        arguments: serde_json::json!({"city": "Lyon"}),
                    }],
                },
                ChatTurn::tool("toolu_0", "get_weather", "sunny"),
            ],
        )
        .with_tools(vec![ToolSpec::new(
            "get_weather",
            "weather",
            serde_json::json!({"type": "object", "properties": {"city": {"type": "string"}}}),
        )]);
        let stream = provider
            .chat_stream(request, CancellationToken::new())
            .await
            .unwrap();
        let events = collect(stream).await;
        assert!(
            events.contains(&StreamEvent::TextDelta("Hel".into())),
            "{events:?}"
        );
        assert!(
            events.contains(&StreamEvent::TextDelta("lo".into())),
            "{events:?}"
        );
        let complete = events.iter().find_map(|e| match e {
            StreamEvent::ToolCallComplete(call) => Some(call.clone()),
            _ => None,
        });
        assert_eq!(
            complete,
            Some(companion_protocol::ToolCall {
                id: "toolu_1".into(),
                name: "get_weather".into(),
                arguments: serde_json::json!({"city": "Paris"}),
            })
        );
        assert!(
            events.contains(&StreamEvent::Usage(TokenUsage {
                input_tokens: 10,
                output_tokens: 5
            })),
            "{events:?}"
        );
        assert_eq!(events.last(), Some(&StreamEvent::done(FR::ToolCalls)));

        let captured = state.captured.lock().unwrap();
        let body = &captured[0];
        assert_eq!(body["model"], "claude-test");
        assert!(body["system"]
            .as_str()
            .unwrap()
            .contains("first instruction"));
        assert!(body["system"]
            .as_str()
            .unwrap()
            .contains("second instruction"));
        assert_eq!(body["max_tokens"], 4096);
        assert_eq!(body["messages"][0]["content"][1]["type"], "image");
        assert_eq!(body["messages"][0]["content"][1]["source"]["data"], "QUJD");
        assert_eq!(
            body["messages"][0]["content"][1]["source"]["media_type"],
            "image/png"
        );
        assert_eq!(body["messages"][1]["content"][0]["type"], "tool_use");
        assert_eq!(body["messages"][1]["content"][0]["input"]["city"], "Lyon");
        assert_eq!(body["messages"][2]["role"], "user");
        assert_eq!(body["messages"][2]["content"][0]["type"], "tool_result");
        assert_eq!(body["messages"][2]["content"][0]["tool_use_id"], "toolu_0");
        assert_eq!(body["messages"][2]["content"][0]["content"], "sunny");
        assert_eq!(body["tools"][0]["input_schema"]["type"], "object");
        let headers = state.headers.lock().unwrap();
        assert!(
            headers
                .iter()
                .any(|(k, v)| k == "x-api-key" && v == "sk-ant-test"),
            "{headers:?}"
        );
        assert!(
            headers
                .iter()
                .any(|(k, v)| k == "anthropic-version" && v == "2023-06-01"),
            "{headers:?}"
        );
    }

    #[tokio::test]
    async fn anthropic_non_stream_json_becomes_events() {
        let state = MockState {
            json: Some(serde_json::json!({
                "type": "message",
                "content": [
                    {"type": "text", "text": "answer"},
                    {"type": "tool_use", "id": "t1", "name": "f", "input": {"a": 1}},
                ],
                "stop_reason": "tool_use",
                "usage": {"input_tokens": 4, "output_tokens": 6},
            })),
            ..Default::default()
        };
        let base = serve(state).await;
        let provider = AnthropicProvider::new(config(base), NetworkPolicy::AllowAll).unwrap();
        let mut request = ChatRequest::text("claude-test", "hi");
        request.stream = false;
        let stream = provider
            .chat_stream(request, CancellationToken::new())
            .await
            .unwrap();
        let events = collect(stream).await;
        assert_eq!(events[0], StreamEvent::TextDelta("answer".into()));
        assert!(events.iter().any(|e| matches!(e, StreamEvent::ToolCallComplete(c) if c.id == "t1" && c.arguments["a"] == 1)));
        assert!(events.contains(&StreamEvent::Usage(TokenUsage {
            input_tokens: 4,
            output_tokens: 6
        })));
        assert_eq!(events.last(), Some(&StreamEvent::done(FR::ToolCalls)));
    }

    #[tokio::test]
    async fn anthropic_declared_models_and_missing_key() {
        let provider =
            AnthropicProvider::new(config("http://127.0.0.1:9".into()), NetworkPolicy::AllowAll)
                .unwrap();
        let models = provider.list_models().await.unwrap();
        assert_eq!(models.len(), 1);
        assert_eq!(
            models[0].reference.to_string(),
            "anthropic-mock/claude-test"
        );
        assert!(
            models[0].capabilities.vision
                && models[0].capabilities.tool_calling
                && models[0].capabilities.streaming
        );
        assert_eq!(models[0].source.as_deref(), Some("declared"));
        assert!(models[0]
            .notes
            .as_deref()
            .unwrap_or_default()
            .contains("declared, not discovered"));

        let mut cfg = config("http://127.0.0.1:9".into());
        cfg.api_key = None;
        match AnthropicProvider::new(cfg, NetworkPolicy::AllowAll) {
            Err(ProviderError::Config(msg)) => assert!(msg.contains("API key"), "{msg}"),
            other => panic!("expected Config error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn anthropic_local_only_blocks_remote() {
        let provider = AnthropicProvider::new(
            config("http://example.com".into()),
            NetworkPolicy::LocalOnly,
        )
        .unwrap();
        match provider
            .chat_stream(
                ChatRequest::new("claude-test", vec![ChatTurn::user("hi")]),
                CancellationToken::new(),
            )
            .await
        {
            Ok(_) => panic!("expected a policy block, got a stream"),
            Err(ProviderError::BlockedByPolicy(_)) => {}
            Err(other) => panic!("expected BlockedByPolicy, got {other:?}"),
        }
        assert!(matches!(
            provider.health().await,
            Err(ProviderError::BlockedByPolicy(_))
        ));
    }
}
