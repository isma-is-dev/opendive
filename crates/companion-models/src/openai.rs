//! OpenAI-compatible chat completions provider.
//!
//! Speaks to Ollama, llama.cpp (`llama-server`), LM Studio, vLLM, OpenCode,
//! OpenRouter, DeepSeek, Google's OpenAI-compatible endpoint and any other
//! service exposing `GET /models` + `POST /chat/completions`.
//!
//! Streaming uses server-sent events; a plain JSON answer (stream=false, or
//! a JSON content type even when streaming was requested) is translated into
//! the same event sequence.

use std::collections::{BTreeMap, VecDeque};
use std::time::Duration;

use async_trait::async_trait;
use companion_protocol::{FinishReason, ModelInfo, ProviderConfig, ProviderKind, ToolCall};
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

use crate::error::ProviderError;
use crate::net::{
    apply_headers, build_client, check_policy, context_window_hint, discovered_model, map_status,
    resolved_api_key, AuthStyle,
};
use crate::provider::ModelProvider;
use crate::sse::{
    cancelled_stream, flush_tool_calls, parse_usage, stream_from, Flow, SseProcessor, ToolAccum,
};
use crate::types::{ChatRequest, ChatStream, ChatTurn, NetworkPolicy, StreamEvent};

/// Provider for the OpenAI chat-completions wire format.
///
/// The API key (when the endpoint needs one) is resolved once at
/// construction from `ProviderConfig::api_key` or the environment variable
/// named by `api_key_env`, and is never logged.
pub struct OpenAiCompatibleProvider {
    config: ProviderConfig,
    policy: NetworkPolicy,
    client: reqwest::Client,
    api_key: Option<String>,
    base_url: String,
    local: bool,
}

impl std::fmt::Debug for OpenAiCompatibleProvider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenAiCompatibleProvider")
            .field("id", &self.config.id)
            .field("kind", &self.config.kind)
            .field("base_url", &self.base_url)
            .field("local", &self.local)
            .field("has_api_key", &self.api_key.is_some())
            .finish()
    }
}

impl OpenAiCompatibleProvider {
    /// Create a provider with a default HTTP client (10s connect timeout).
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
                "provider '{}' has no base URL and kind {:?} has no default endpoint",
                config.id, config.kind
            ))
        })?;
        let api_key = resolved_api_key(&config);
        if config.kind.requires_api_key_by_default() && api_key.is_none() {
            return Err(ProviderError::Config(format!(
                "provider '{}' ({:?}) requires an API key, but none was configured (api_key / api_key_env)",
                config.id, config.kind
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

    fn models_url(&self) -> String {
        format!("{}/models", self.base_url.trim_end_matches('/'))
    }

    fn chat_url(&self) -> String {
        format!("{}/chat/completions", self.base_url.trim_end_matches('/'))
    }

    fn authorized(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        apply_headers(
            builder,
            &self.config,
            self.api_key.as_deref(),
            AuthStyle::Bearer,
        )
    }

    /// Read an error body and turn a failed response into the mapped error.
    async fn status_error(&self, response: reqwest::Response) -> ProviderError {
        let status = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();
        warn!(provider = %self.config.id, status, "model provider returned an error status");
        map_status(status, &body)
    }
}

#[async_trait]
impl ModelProvider for OpenAiCompatibleProvider {
    fn id(&self) -> &str {
        &self.config.id
    }

    fn kind(&self) -> ProviderKind {
        self.config.kind
    }

    fn local(&self) -> bool {
        self.local
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        let url = self.models_url();
        check_policy(self.policy, &url)?;
        let request = self
            .authorized(self.client.get(&url))
            .timeout(Duration::from_secs(120));
        let response = request.send().await.map_err(|e| {
            ProviderError::Network(format!(
                "GET {url} failed for provider '{}': {e}",
                self.config.id
            ))
        })?;
        if !response.status().is_success() {
            return Err(self.status_error(response).await);
        }
        let value: Value = response.json().await.map_err(|e| {
            ProviderError::InvalidResponse(format!(
                "provider '{}' returned a non-JSON /models body: {e}",
                self.config.id
            ))
        })?;
        let data = value.get("data").and_then(Value::as_array).ok_or_else(|| {
            ProviderError::InvalidResponse(format!(
                "provider '{}' /models response has no data array",
                self.config.id
            ))
        })?;
        debug!(provider = %self.config.id, models = data.len(), "listed models");
        Ok(data
            .iter()
            .filter_map(|entry| {
                let id = entry.get("id").and_then(Value::as_str)?;
                Some(discovered_model(
                    &self.config.id,
                    id,
                    self.local,
                    context_window_hint(entry),
                ))
            })
            .collect())
    }

    async fn chat_stream(
        &self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<ChatStream, ProviderError> {
        let url = self.chat_url();
        check_policy(self.policy, &url)?;
        if cancel.is_cancelled() {
            return Ok(cancelled_stream());
        }
        let stream_requested = request.stream;
        let body = build_chat_body(&request);
        debug!(provider = %self.config.id, model = %request.model, stream = stream_requested, "starting chat completion");
        let mut builder = self.client.post(&url).json(&body);
        if !stream_requested {
            // Non-streaming completions may legitimately take a while.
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
            warn!(provider = %self.config.id, status, "model provider returned an error status");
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
            let events = if text.trim_start().starts_with("data:") {
                // Some servers answer SSE even when stream=false was asked.
                events_from_sse_text(&text)?
            } else {
                let value: Value = serde_json::from_str(&text).map_err(|e| {
                    ProviderError::InvalidResponse(format!(
                        "provider '{}' returned malformed JSON: {e}",
                        self.config.id
                    ))
                })?;
                events_from_completion_json(&value)?
            };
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
        Ok(stream_from(normalized, cancel, OpenAiProcessor::default()))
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

/// Map an OpenAI `finish_reason` string to the neutral enum.
pub(crate) fn map_openai_finish(reason: &str) -> FinishReason {
    match reason {
        "tool_calls" => FinishReason::ToolCalls,
        "length" => FinishReason::Length,
        "content_filter" => FinishReason::ContentFilter,
        // "stop" and anything unrecognised that still means a normal ending.
        _ => FinishReason::Stop,
    }
}

fn image_url(image: &str) -> String {
    if image.starts_with("data:") {
        image.to_string()
    } else {
        format!("data:image/png;base64,{image}")
    }
}

/// Translate a neutral ChatTurn into the OpenAI wire message object.
fn turn_to_message(turn: &ChatTurn) -> Value {
    match turn {
        ChatTurn::System { content } => serde_json::json!({ "role": "system", "content": content }),
        ChatTurn::User { content, images } => {
            if images.is_empty() {
                serde_json::json!({ "role": "user", "content": content })
            } else {
                let mut parts = vec![serde_json::json!({ "type": "text", "text": content })];
                for image in images {
                    parts.push(serde_json::json!({ "type": "image_url", "image_url": { "url": image_url(image) } }));
                }
                serde_json::json!({ "role": "user", "content": parts })
            }
        }
        ChatTurn::Assistant {
            content,
            tool_calls,
        } => {
            let mut message = Map::new();
            message.insert("role".into(), Value::String("assistant".into()));
            message.insert("content".into(), Value::String(content.clone()));
            if !tool_calls.is_empty() {
                let calls: Vec<Value> = tool_calls
                    .iter()
                    .map(|call| {
                        serde_json::json!({
                            "id": call.id,
                            "type": "function",
                            "function": {
                                "name": call.name,
                                "arguments": serde_json::to_string(&call.arguments).unwrap_or_else(|_| "{}".into()),
                            },
                        })
                    })
                    .collect();
                message.insert("tool_calls".into(), Value::Array(calls));
            }
            Value::Object(message)
        }
        ChatTurn::Tool {
            tool_call_id,
            name,
            content,
        } => {
            serde_json::json!({ "role": "tool", "tool_call_id": tool_call_id, "name": name, "content": content })
        }
    }
}

fn build_chat_body(request: &ChatRequest) -> Value {
    let mut body = Map::new();
    body.insert("model".into(), Value::String(request.model.clone()));
    body.insert(
        "messages".into(),
        Value::Array(request.turns.iter().map(turn_to_message).collect()),
    );
    body.insert("stream".into(), Value::Bool(request.stream));
    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                serde_json::json!({
                    "type": "function",
                    "function": { "name": tool.name, "description": tool.description, "parameters": tool.parameters },
                })
            })
            .collect();
        body.insert("tools".into(), Value::Array(tools));
    }
    if let Some(temperature) = request.temperature {
        body.insert("temperature".into(), serde_json::json!(temperature));
    }
    if let Some(max_tokens) = request.max_tokens {
        body.insert("max_tokens".into(), serde_json::json!(max_tokens));
    }
    Value::Object(body)
}

/// Extract readable text from a message `content` that may be a string or an
/// array of content parts (`{"type":"text","text":...}`).
fn content_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect(),
        _ => String::new(),
    }
}

/// Parse one tool call object from a (non-streaming) message.
fn parse_message_tool_call(entry: &Value) -> ToolCall {
    let function = entry.get("function");
    let name = function
        .and_then(|f| f.get("name"))
        .or_else(|| entry.get("name"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let arguments = match function.and_then(|f| f.get("arguments")) {
        Some(Value::String(raw)) => {
            let raw = raw.trim();
            if raw.is_empty() {
                serde_json::json!({})
            } else {
                serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_string()))
            }
        }
        Some(other) => other.clone(),
        None => serde_json::json!({}),
    };
    ToolCall {
        id: entry
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        name,
        arguments,
    }
}

/// Translate a complete (non-streaming) chat completion JSON body into the
/// uniform event sequence.
pub(crate) fn events_from_completion_json(
    value: &Value,
) -> Result<Vec<StreamEvent>, ProviderError> {
    let choice = value
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .ok_or_else(|| {
            ProviderError::InvalidResponse("completion JSON has no choices[0]".to_string())
        })?;
    let message = choice.get("message").or_else(|| choice.get("delta"));
    let mut events = Vec::new();
    let mut saw_tools = false;
    if let Some(message) = message {
        let text = message.get("content").map(content_text).unwrap_or_default();
        if !text.is_empty() {
            events.push(StreamEvent::TextDelta(text));
        }
        if let Some(calls) = message.get("tool_calls").and_then(Value::as_array) {
            for (index, entry) in calls.iter().enumerate() {
                saw_tools = true;
                let call = parse_message_tool_call(entry);
                let raw_arguments = entry
                    .get("function")
                    .and_then(|f| f.get("arguments"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| serde_json::to_string(&call.arguments).unwrap_or_default());
                events.push(StreamEvent::ToolCallDelta {
                    index: index as u32,
                    id: Some(call.id.clone()),
                    name: Some(call.name.clone()),
                    arguments_delta: raw_arguments,
                });
                events.push(StreamEvent::ToolCallComplete(call));
            }
        }
    }
    if let Some(usage) = value.get("usage").and_then(parse_usage) {
        events.push(StreamEvent::Usage(usage));
    }
    let finish = choice
        .get("finish_reason")
        .and_then(Value::as_str)
        .map(map_openai_finish)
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
    let mut processor = OpenAiProcessor::default();
    let mut pending: VecDeque<StreamEvent> = VecDeque::new();
    for line in text.lines() {
        if let Some(data) = line.strip_prefix("data:") {
            if matches!(
                processor.on_event("", data.trim(), &mut pending)?,
                Flow::Finished
            ) {
                break;
            }
        }
    }
    processor.on_eof(&mut pending);
    Ok(pending.into_iter().collect())
}
/// Dialect processor for OpenAI-style SSE chunks.
#[derive(Debug, Default)]
struct OpenAiProcessor {
    tool_calls: BTreeMap<u32, ToolAccum>,
    usage: Option<companion_protocol::TokenUsage>,
    finish_reason: Option<FinishReason>,
    flushed: bool,
}

impl OpenAiProcessor {
    fn flush_finish(&mut self, out: &mut VecDeque<StreamEvent>) {
        if self.flushed {
            return;
        }
        self.flushed = true;
        let had_tools = !self.tool_calls.is_empty();
        flush_tool_calls(&mut self.tool_calls, out);
        if let Some(usage) = self.usage.take() {
            out.push_back(StreamEvent::Usage(usage));
        }
        let reason = self.finish_reason.take().unwrap_or(if had_tools {
            FinishReason::ToolCalls
        } else {
            FinishReason::Stop
        });
        out.push_back(StreamEvent::done(reason));
    }
}

impl SseProcessor for OpenAiProcessor {
    fn on_event(
        &mut self,
        _event: &str,
        data: &str,
        out: &mut VecDeque<StreamEvent>,
    ) -> Result<Flow, ProviderError> {
        let data = data.trim();
        if data == "[DONE]" {
            self.flush_finish(out);
            return Ok(Flow::Finished);
        }
        if data.is_empty() {
            return Ok(Flow::Continue);
        }
        let value: Value = serde_json::from_str(data).map_err(|e| {
            ProviderError::InvalidResponse(format!("malformed SSE JSON chunk: {e}"))
        })?;
        if let Some(usage) = value.get("usage").and_then(parse_usage) {
            self.usage = Some(usage);
        }
        let Some(choice) = value
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
        else {
            return Ok(Flow::Continue);
        };
        if let Some(reason) = choice
            .get("finish_reason")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            self.finish_reason = Some(map_openai_finish(reason));
        }
        let Some(delta) = choice.get("delta").or_else(|| choice.get("message")) else {
            return Ok(Flow::Continue);
        };
        if let Some(content) = delta.get("content") {
            let text = content_text(content);
            if !text.is_empty() {
                out.push_back(StreamEvent::TextDelta(text));
            }
        }
        // `reasoning_content` / `reasoning` deltas are intentionally not
        // surfaced as data: they are chain-of-thought, not assistant text.
        if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
            for (position, entry) in calls.iter().enumerate() {
                let index = entry
                    .get("index")
                    .and_then(Value::as_u64)
                    .map(|n| n as u32)
                    .unwrap_or(position as u32);
                let function = entry.get("function");
                let id = entry
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                let name = function
                    .and_then(|f| f.get("name"))
                    .or_else(|| entry.get("name"))
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty());
                let fragment = function
                    .and_then(|f| f.get("arguments"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                {
                    let accum = self.tool_calls.entry(index).or_default();
                    if let Some(id) = id {
                        accum.id = Some(id.to_string());
                    }
                    if let Some(name) = name {
                        accum.name = Some(name.to_string());
                    }
                    accum.arguments.push_str(&fragment);
                }
                out.push_back(StreamEvent::ToolCallDelta {
                    index,
                    id: id.map(str::to_string),
                    name: name.map(str::to_string),
                    arguments_delta: fragment,
                });
            }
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
        http::{HeaderMap, StatusCode},
        response::{
            sse::{Event, KeepAlive, Sse},
            IntoResponse, Response,
        },
        routing::{get, post},
        Json, Router,
    };
    use companion_protocol::{FinishReason as FR, TokenUsage};
    use futures_util::StreamExt;
    use std::convert::Infallible;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct MockState {
        chunks: Vec<String>,
        captured: Arc<Mutex<Vec<Value>>>,
        auth: Arc<Mutex<Vec<String>>>,
        models: Value,
        json: Option<Value>,
        status: Option<StatusCode>,
        hang: bool,
    }

    async fn models_handler(
        axum::extract::State(state): axum::extract::State<MockState>,
    ) -> Response {
        if let Some(status) = state.status {
            return (status, "mock error body").into_response();
        }
        Json(if state.models.is_null() {
            serde_json::json!({"data": []})
        } else {
            state.models.clone()
        })
        .into_response()
    }

    async fn chat_handler(
        axum::extract::State(state): axum::extract::State<MockState>,
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> Response {
        if let Some(auth) = headers.get("authorization").and_then(|v| v.to_str().ok()) {
            state.auth.lock().unwrap().push(auth.to_string());
        }
        state.captured.lock().unwrap().push(body);
        if let Some(status) = state.status {
            return (status, "mock error body").into_response();
        }
        if let Some(json) = &state.json {
            return Json(json.clone()).into_response();
        }
        if state.hang {
            let first_chunk = state.chunks[0].clone();
            let first = futures_util::stream::once(async move {
                Ok::<_, Infallible>(Event::default().data(first_chunk))
            });
            let stream = first.chain(futures_util::stream::pending());
            return Sse::new(stream)
                .keep_alive(
                    KeepAlive::new()
                        .interval(Duration::from_secs(3600))
                        .text(""),
                )
                .into_response();
        }
        let stream = futures_util::stream::iter(
            state
                .chunks
                .clone()
                .into_iter()
                .map(|chunk| Ok::<_, Infallible>(Event::default().data(chunk))),
        );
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
            .route("/v1/models", get(models_handler))
            .route("/v1/chat/completions", post(chat_handler))
            .with_state(state);
        tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        format!("http://127.0.0.1:{port}/v1")
    }

    fn config(base: String) -> ProviderConfig {
        ProviderConfig {
            id: "mock".into(),
            kind: ProviderKind::OpenAiCompatible,
            name: "Mock".into(),
            base_url: Some(base),
            api_key_env: None,
            api_key: Some("test-key".into()),
            enabled: true,
            default_models: Vec::new(),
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

    async fn chat_err(provider: &OpenAiCompatibleProvider, request: ChatRequest) -> ProviderError {
        match provider
            .chat_stream(request, CancellationToken::new())
            .await
        {
            Ok(_) => panic!("expected an error, got a stream"),
            Err(err) => err,
        }
    }

    fn chunk(delta: Value, finish_reason: Option<&str>) -> String {
        serde_json::json!({
            "choices": [{ "delta": delta, "finish_reason": finish_reason }],
        })
        .to_string()
    }

    #[tokio::test]
    async fn streaming_text_deltas_usage_and_done() {
        let mut last =
            serde_json::from_str::<Value>(&chunk(serde_json::json!({}), Some("stop"))).unwrap();
        last["usage"] = serde_json::json!({"prompt_tokens": 3, "completion_tokens": 2});
        let state = MockState {
            chunks: vec![
                chunk(serde_json::json!({"content": "Hello "}), None),
                chunk(
                    serde_json::json!({"content": "world", "reasoning_content": "hidden"}),
                    None,
                ),
                last.to_string(),
                "[DONE]".into(),
            ],
            ..Default::default()
        };
        let base = serve(state).await;
        let provider =
            OpenAiCompatibleProvider::new(config(base), NetworkPolicy::AllowAll).unwrap();
        let request = ChatRequest::new("m", vec![ChatTurn::user("hi")]);
        let stream = provider
            .chat_stream(request, CancellationToken::new())
            .await
            .unwrap();
        let events = collect(stream).await;
        assert_eq!(
            events,
            vec![
                StreamEvent::TextDelta("Hello ".into()),
                StreamEvent::TextDelta("world".into()),
                StreamEvent::Usage(TokenUsage {
                    input_tokens: 3,
                    output_tokens: 2
                }),
                StreamEvent::done(FR::Stop),
            ]
        );
    }

    #[tokio::test]
    async fn streaming_tool_call_accumulates_to_complete() {
        let state = MockState {
            chunks: vec![
                chunk(
                    serde_json::json!({"tool_calls": [{"index": 0, "id": "call_1", "type": "function", "function": {"name": "get_weather", "arguments": "{\"city\":"}}]}),
                    None,
                ),
                chunk(
                    serde_json::json!({"tool_calls": [{"index": 0, "function": {"arguments": "\"Paris\"}"}}]}),
                    None,
                ),
                chunk(serde_json::json!({}), Some("tool_calls")),
                "[DONE]".into(),
            ],
            ..Default::default()
        };
        let base = serve(state).await;
        let provider =
            OpenAiCompatibleProvider::new(config(base), NetworkPolicy::AllowAll).unwrap();
        let request = ChatRequest::new("m", vec![ChatTurn::user("weather?")]).with_tools(vec![
            ToolSpec::new(
                "get_weather",
                "weather",
                serde_json::json!({"type": "object"}),
            ),
        ]);
        let stream = provider
            .chat_stream(request, CancellationToken::new())
            .await
            .unwrap();
        let events = collect(stream).await;
        assert_eq!(
            events[0],
            StreamEvent::ToolCallDelta {
                index: 0,
                id: Some("call_1".into()),
                name: Some("get_weather".into()),
                arguments_delta: "{\"city\":".into()
            }
        );
        assert_eq!(
            events[1],
            StreamEvent::ToolCallDelta {
                index: 0,
                id: None,
                name: None,
                arguments_delta: "\"Paris\"}".into()
            }
        );
        assert_eq!(
            events[2],
            StreamEvent::ToolCallComplete(companion_protocol::ToolCall {
                id: "call_1".into(),
                name: "get_weather".into(),
                arguments: serde_json::json!({"city": "Paris"}),
            })
        );
        assert_eq!(events[3], StreamEvent::done(FR::ToolCalls));
        assert_eq!(events.len(), 4);
    }

    #[tokio::test]
    async fn non_stream_json_response_becomes_events() {
        let state = MockState {
            json: Some(serde_json::json!({
                "choices": [{
                    "message": {
                        "content": "hi there",
                        "tool_calls": [{"id": "c1", "type": "function", "function": {"name": "f", "arguments": "{\"a\":1}"}}],
                    },
                    "finish_reason": "tool_calls",
                }],
                "usage": {"prompt_tokens": 1, "completion_tokens": 2},
            })),
            ..Default::default()
        };
        let base = serve(state.clone()).await;
        let provider =
            OpenAiCompatibleProvider::new(config(base), NetworkPolicy::AllowAll).unwrap();
        let mut request = ChatRequest::text("m", "hello");
        request.stream = false;
        let stream = provider
            .chat_stream(request, CancellationToken::new())
            .await
            .unwrap();
        let events = collect(stream).await;
        assert_eq!(events[0], StreamEvent::TextDelta("hi there".into()));
        assert!(matches!(events[1], StreamEvent::ToolCallDelta { .. }));
        assert_eq!(
            events[2],
            StreamEvent::ToolCallComplete(companion_protocol::ToolCall {
                id: "c1".into(),
                name: "f".into(),
                arguments: serde_json::json!({"a": 1}),
            })
        );
        assert_eq!(
            events[3],
            StreamEvent::Usage(TokenUsage {
                input_tokens: 1,
                output_tokens: 2
            })
        );
        assert_eq!(events[4], StreamEvent::done(FR::ToolCalls));
        // Even with stream=false the request body must say so.
        let captured = state.captured.lock().unwrap();
        assert_eq!(captured[0]["stream"], false);
    }

    #[tokio::test]
    async fn stream_false_still_parses_sse_answers() {
        let state = MockState {
            chunks: vec![
                chunk(serde_json::json!({"content": "buffered"}), Some("stop")),
                "[DONE]".into(),
            ],
            ..Default::default()
        };
        let base = serve(state).await;
        let provider =
            OpenAiCompatibleProvider::new(config(base), NetworkPolicy::AllowAll).unwrap();
        let mut request = ChatRequest::new("m", vec![ChatTurn::user("hi")]);
        request.stream = false;
        let stream = provider
            .chat_stream(request, CancellationToken::new())
            .await
            .unwrap();
        let events = collect(stream).await;
        assert_eq!(
            events,
            vec![
                StreamEvent::TextDelta("buffered".into()),
                StreamEvent::done(FR::Stop)
            ]
        );
    }
    #[tokio::test]
    async fn unauthorized_status_maps_to_unauthorized() {
        let state = MockState {
            status: Some(StatusCode::UNAUTHORIZED),
            ..Default::default()
        };
        let base = serve(state).await;
        let provider =
            OpenAiCompatibleProvider::new(config(base), NetworkPolicy::AllowAll).unwrap();
        let err = chat_err(&provider, ChatRequest::new("m", vec![ChatTurn::user("hi")])).await;
        assert!(matches!(err, ProviderError::Unauthorized(_)), "{err:?}");
        let err = provider.list_models().await.unwrap_err();
        assert!(matches!(err, ProviderError::Unauthorized(_)), "{err:?}");
    }

    #[tokio::test]
    async fn malformed_sse_json_is_invalid_response() {
        let state = MockState {
            chunks: vec!["this is not json".into()],
            ..Default::default()
        };
        let base = serve(state).await;
        let provider =
            OpenAiCompatibleProvider::new(config(base), NetworkPolicy::AllowAll).unwrap();
        let mut stream = provider
            .chat_stream(
                ChatRequest::new("m", vec![ChatTurn::user("hi")]),
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let first = StreamExt::next(&mut stream).await.unwrap();
        assert!(
            matches!(first, Err(ProviderError::InvalidResponse(_))),
            "{first:?}"
        );
    }

    #[tokio::test]
    async fn cancellation_mid_stream_stops_promptly() {
        let state = MockState {
            chunks: vec![chunk(serde_json::json!({"content": "first"}), None)],
            hang: true,
            ..Default::default()
        };
        let base = serve(state).await;
        let provider =
            OpenAiCompatibleProvider::new(config(base), NetworkPolicy::AllowAll).unwrap();
        let token = CancellationToken::new();
        let mut stream = provider
            .chat_stream(
                ChatRequest::new("m", vec![ChatTurn::user("hi")]),
                token.clone(),
            )
            .await
            .unwrap();
        let first = StreamExt::next(&mut stream).await.unwrap().unwrap();
        assert_eq!(first, StreamEvent::TextDelta("first".into()));
        token.cancel();
        let second = tokio::time::timeout(Duration::from_secs(5), StreamExt::next(&mut stream))
            .await
            .expect("stream must end promptly after cancellation")
            .unwrap()
            .unwrap();
        assert_eq!(second, StreamEvent::done(FR::Cancelled));
        assert!(StreamExt::next(&mut stream).await.is_none());
    }

    #[tokio::test]
    async fn list_models_discovers_with_heuristics() {
        let state = MockState {
            models: serde_json::json!({"data": [{"id": "qwen2.5-vl:7b"}, {"id": "some-model:free"}, {"id": "text-embedding-3-small"}]}),
            ..Default::default()
        };
        let base = serve(state).await;
        let provider =
            OpenAiCompatibleProvider::new(config(base), NetworkPolicy::AllowAll).unwrap();
        let models = provider.list_models().await.unwrap();
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].reference.to_string(), "mock/qwen2.5-vl:7b");
        assert!(
            models[0].capabilities.vision
                && models[0].capabilities.tool_calling
                && models[0].capabilities.streaming
        );
        assert!(models[0].local, "loopback base URL must be local");
        assert_eq!(models[0].source.as_deref(), Some("discovered"));
        assert_eq!(models[1].free, Some(true));
        assert_eq!(models[0].free, None);
        assert!(
            !models[2].capabilities.tool_calling && !models[2].capabilities.text,
            "embeddings are not chat models"
        );
        let report = provider.probe("qwen2.5-vl:7b").await.unwrap();
        assert!(
            report.reachable && report.probed && report.vision,
            "{report:?}"
        );
        assert!(provider.health().await.unwrap());
    }

    #[tokio::test]
    async fn local_only_blocks_remote_without_connecting() {
        let mut cfg = config("http://example.com/v1".into());
        cfg.api_key = None;
        let provider = OpenAiCompatibleProvider::new(cfg, NetworkPolicy::LocalOnly).unwrap();
        let err = provider.list_models().await.unwrap_err();
        assert!(matches!(err, ProviderError::BlockedByPolicy(_)), "{err:?}");
        let err = chat_err(&provider, ChatRequest::new("m", vec![ChatTurn::user("hi")])).await;
        assert!(matches!(err, ProviderError::BlockedByPolicy(_)), "{err:?}");
        assert!(matches!(
            provider.health().await,
            Err(ProviderError::BlockedByPolicy(_))
        ));
    }

    #[test]
    fn missing_api_key_is_config_error() {
        std::env::remove_var("COMPANION_MODELS_TEST_MISSING_OPENAI_KEY");
        let mut cfg = config("http://127.0.0.1:9/v1".into());
        cfg.kind = ProviderKind::OpenAi;
        cfg.api_key = None;
        cfg.api_key_env = Some("COMPANION_MODELS_TEST_MISSING_OPENAI_KEY".into());
        match OpenAiCompatibleProvider::new(cfg, NetworkPolicy::AllowAll) {
            Err(ProviderError::Config(msg)) => assert!(msg.contains("API key"), "{msg}"),
            other => panic!("expected Config error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn request_mapping_covers_all_turn_kinds_and_auth_header() {
        let state = MockState {
            json: Some(
                serde_json::json!({"choices": [{"message": {"content": "ok"}, "finish_reason": "stop"}]}),
            ),
            ..Default::default()
        };
        let base = serve(state.clone()).await;
        let provider =
            OpenAiCompatibleProvider::new(config(base), NetworkPolicy::AllowAll).unwrap();
        let mut request = ChatRequest::new(
            "vision-model",
            vec![
                ChatTurn::system("be terse"),
                ChatTurn::user_with_images(
                    "look",
                    vec!["QUJD".into(), "data:image/jpeg;base64,RERG".into()],
                ),
                ChatTurn::Assistant {
                    content: "checking".into(),
                    tool_calls: vec![companion_protocol::ToolCall {
                        id: "c1".into(),
                        name: "f".into(),
                        arguments: serde_json::json!({"x": 1}),
                    }],
                },
                ChatTurn::tool("c1", "f", "result text"),
            ],
        )
        .with_tools(vec![ToolSpec::new(
            "f",
            "tool f",
            serde_json::json!({"type": "object"}),
        )])
        .with_temperature(0.5)
        .with_max_tokens(99);
        request.stream = false;
        let stream = provider
            .chat_stream(request, CancellationToken::new())
            .await
            .unwrap();
        let events = collect(stream).await;
        assert_eq!(events[0], StreamEvent::TextDelta("ok".into()));

        let captured = state.captured.lock().unwrap();
        let body = &captured[0];
        assert_eq!(body["model"], "vision-model");
        assert_eq!(body["temperature"], 0.5);
        assert_eq!(body["max_tokens"], 99);
        assert_eq!(
            body["messages"][0],
            serde_json::json!({"role": "system", "content": "be terse"})
        );
        assert_eq!(body["messages"][1]["role"], "user");
        assert_eq!(
            body["messages"][1]["content"][0],
            serde_json::json!({"type": "text", "text": "look"})
        );
        assert_eq!(
            body["messages"][1]["content"][1]["image_url"]["url"],
            "data:image/png;base64,QUJD"
        );
        assert_eq!(
            body["messages"][1]["content"][2]["image_url"]["url"],
            "data:image/jpeg;base64,RERG"
        );
        assert_eq!(body["messages"][2]["tool_calls"][0]["type"], "function");
        assert_eq!(
            body["messages"][2]["tool_calls"][0]["function"]["name"],
            "f"
        );
        assert_eq!(
            body["messages"][2]["tool_calls"][0]["function"]["arguments"],
            "{\"x\":1}"
        );
        assert_eq!(
            body["messages"][3],
            serde_json::json!({"role": "tool", "tool_call_id": "c1", "name": "f", "content": "result text"})
        );
        assert_eq!(body["tools"][0]["function"]["name"], "f");
        assert_eq!(body["tools"][0]["function"]["parameters"]["type"], "object");
        let auth = state.auth.lock().unwrap();
        assert_eq!(auth[0], "Bearer test-key");
    }
}
