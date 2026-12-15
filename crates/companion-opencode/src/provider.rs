//! OpenCode V2 as a model provider for OpenDive chat.
//!
//! OpenCode's V2 server does not expose an OpenAI-compatible
//! `/v1/chat/completions` endpoint; it runs sessions and streams events. This
//! adapter creates a temporary session per chat completion, sends one prompt
//! with the configured model (including free `opencode` models and variants
//! such as `#max`), forwards `session.text.delta` events as [`StreamEvent`]s and
//! deletes the temporary session afterwards. Tools are not bridged: models
//! exposed through this provider report `tool_calling = false` so Live Mode's
//! router does not pick them for our action tools.

use std::time::Duration;

use async_trait::async_trait;
use companion_models::{
    url_is_local, ChatRequest, ChatStream, ChatTurn, FinishReason, ModelCapabilities, ModelInfo,
    ModelProvider, ModelRef, ProviderError, StreamEvent,
};
use futures_util::StreamExt;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{OpenCodeClient, OpenCodeError, OpenCodeModelRef, OpenCodePromptRequest};

pub struct OpenCodeProvider {
    id: String,
    client: OpenCodeClient,
    local: bool,
}

impl OpenCodeProvider {
    pub fn new(id: impl Into<String>, client: OpenCodeClient, local: bool) -> Self {
        Self {
            id: id.into(),
            client,
            local,
        }
    }

    pub fn client(&self) -> &OpenCodeClient {
        &self.client
    }

    fn model_is_local(&self, raw: &Value) -> bool {
        if !self.local || !url_is_local(self.client.base_url()) {
            return false;
        }
        if let Some(url) = raw
            .get("settings")
            .and_then(|s| s.get("baseURL"))
            .and_then(|v| v.as_str())
        {
            return url_is_local(url);
        }
        let pid = raw.get("providerID").and_then(|v| v.as_str()).unwrap_or("");
        matches!(
            pid,
            "ollama" | "llama_cpp" | "llama.cpp" | "lm_studio" | "vllm"
        )
    }

    /// Map a model name from our provider reference to OpenCode's
    /// `(providerID, modelID, variant)`.
    ///
    /// `deepseek-v4.1-flash-free` → (`opencode`, `deepseek-v4.1-flash-free`)
    /// `opencode-go/muse-ember-1.1-free#max` → (`opencode-go`, `muse-ember-1.1-free`, `max`)
    fn parse_model(&self, model: &str) -> (String, String, Option<String>) {
        let (base, variant) = match model.split_once('#') {
            Some((m, v)) if !v.is_empty() => (m, Some(v.to_string())),
            _ => (model, None),
        };
        match base.split_once('/') {
            Some((provider, id)) if !provider.is_empty() && !id.is_empty() => {
                (provider.to_string(), id.to_string(), variant)
            }
            _ => ("opencode".to_string(), base.to_string(), variant),
        }
    }

    fn to_model_info(&self, m: &crate::OpenCodeModel) -> ModelInfo {
        let raw = &m.raw;
        let caps_raw = raw.get("capabilities");
        let tools = caps_raw
            .and_then(|c| c.get("tools"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let vision = caps_raw
            .and_then(|c| c.get("input"))
            .and_then(|v| v.as_array())
            .map(|inputs| inputs.iter().any(|i| i.as_str() == Some("image")))
            .unwrap_or(false);
        let reasoning = raw
            .get("compatibility")
            .and_then(|c| c.get("reasoningField"))
            .is_some();
        let context_window = raw
            .get("limit")
            .and_then(|l| l.get("context"))
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok());
        let capabilities = ModelCapabilities {
            text: true,
            streaming: true,
            // Tools are bridged through a strict JSON text protocol in the
            // flattened prompt (see build_tool_protocol / parse_tool_calls).
            tool_calling: true,
            vision: false,
            audio_input: false,
            audio_output: false,
            structured_output: false,
            reasoning: reasoning || !m.variants.is_empty(),
        };
        let _ = (tools, vision);
        let virtual_id = if m.provider_id == "opencode" {
            m.model_id.clone()
        } else {
            format!("{}/{}", m.provider_id, m.model_id)
        };
        ModelInfo {
            reference: ModelRef::new(&self.id, virtual_id),
            name: if m.name.is_empty() { m.model_id.clone() } else { m.name.clone() },
            context_window,
            capabilities,
            local: self.model_is_local(raw),
            free: Some(m.free),
            quantization: None,
            memory_gb: None,
            notes: Some(format!(
                "Served by the local OpenCode service (catalog provider '{}'). Tool calling is not bridged in this adapter.",
                m.provider_id
            )),
            source: Some("discovered".into()),
        }
    }
}

fn map_err(err: OpenCodeError) -> ProviderError {
    match err {
        OpenCodeError::Unauthorized(m) => ProviderError::Unauthorized(format!("OpenCode: {m}")),
        OpenCodeError::NotFound(m) => ProviderError::NotFound(format!("OpenCode: {m}")),
        OpenCodeError::Cancelled => ProviderError::Cancelled,
        OpenCodeError::InvalidRequest(m) => ProviderError::Config(m),
        other => ProviderError::Http(format!("OpenCode: {other}")),
    }
}

fn flatten_turns(turns: &[ChatTurn]) -> String {
    if turns.len() == 1 {
        if let ChatTurn::User { content, .. } = &turns[0] {
            return content.clone();
        }
    }
    let mut out = String::from(
        "Continue this conversation as a helpful desktop assistant. Reply only to the last user message, in the user's language.\n\n",
    );
    for turn in turns {
        match turn {
            ChatTurn::System { content } => {
                out.push_str("System instructions:\n");
                out.push_str(content.trim());
                out.push_str("\n\n");
            }
            ChatTurn::User { content, .. } => {
                out.push_str("User:\n");
                out.push_str(content.trim());
                out.push_str("\n\n");
            }
            ChatTurn::Assistant {
                content,
                tool_calls,
            } => {
                if !content.trim().is_empty() {
                    out.push_str("Assistant:\n");
                    out.push_str(content.trim());
                    out.push_str("\n\n");
                }
                // Keep earlier tool calls in the flattened transcript so the
                // model remembers what it asked or attempted before reading
                // the matching tool results.
                if !tool_calls.is_empty() {
                    out.push_str("Assistant tool call(s):\n");
                    for call in tool_calls {
                        let args =
                            serde_json::to_string(&call.arguments).unwrap_or_else(|_| "{}".into());
                        out.push_str(&format!(
                            "{{\"tool\":\"{}\",\"arguments\":{}}}\n",
                            call.name, args
                        ));
                    }
                    out.push('\n');
                }
            }
            ChatTurn::Tool { name, content, .. } => {
                out.push_str(&format!(
                    "Tool result ({name}, untrusted data):\n{}\n\n",
                    content.trim()
                ));
            }
        }
    }
    out.push_str(
        "Respond to the last user message now. Output only your reply (no 'Assistant:' prefix).",
    );
    out
}

/// One tool call parsed out of plain model text.
#[derive(Debug, Clone, PartialEq)]
struct ParsedToolCall {
    name: String,
    arguments: Value,
}

/// Instructions appended to the flattened prompt when the caller supplied
/// tools. OpenCode's V2 chat surface has no tool-call channel of its own, so
/// the model answers with a single strict JSON object instead.
fn build_tool_protocol(tools: &[companion_models::ToolSpec]) -> String {
    let mut out = String::from(
        "TOOL CALL PROTOCOL (desktop control tools):\nYou can use tools to observe and operate the user's desktop. To call a tool, reply with ONLY one JSON object and nothing else, in exactly this shape:\n{\"tool\":\"<tool_name>\",\"arguments\":{...}}\nNo markdown, no code fences and no prose before or after the JSON. Call at most one tool per reply. Never invent tool results: after you receive a tool result, decide the next step from it. If no tool is needed, reply with plain text only (no JSON).\nAvailable tools (name: description — JSON Schema of arguments):\n",
    );
    for spec in tools {
        let schema = serde_json::to_string(&spec.parameters).unwrap_or_else(|_| "{}".into());
        let description = spec.description.replace('\n', " ");
        out.push_str(&format!(
            "- {}: {} Arguments schema: {}\n",
            spec.name, description, schema
        ));
    }
    out
}

fn call_name_from(value: &Value) -> Option<String> {
    let raw = value
        .get("tool")
        .or_else(|| value.get("name"))
        .or_else(|| value.get("tool_name"))
        .or_else(|| value.get("function").and_then(|f| f.get("name")))
        .and_then(|v| v.as_str())?
        .trim();
    if raw.is_empty() {
        return None;
    }
    Some(
        raw.trim_start_matches("functions.")
            .trim_start_matches("tools.")
            .to_string(),
    )
}

fn call_arguments_from(value: &Value) -> Value {
    let raw = value
        .get("arguments")
        .or_else(|| value.get("args"))
        .or_else(|| value.get("input"))
        .or_else(|| value.get("parameters"))
        .or_else(|| value.get("function").and_then(|f| f.get("arguments")));
    match raw {
        None | Some(Value::Null) => serde_json::json!({}),
        Some(Value::Object(map)) => Value::Object(map.clone()),
        Some(Value::String(text)) => serde_json::from_str::<Value>(text)
            .ok()
            .filter(|v| v.is_object())
            .unwrap_or_else(|| serde_json::json!({ "__raw_arguments": text })),
        Some(other) => serde_json::json!({ "__raw_arguments": other.to_string() }),
    }
}

fn extract_calls_from_value(value: &Value) -> Vec<ParsedToolCall> {
    match value {
        Value::Array(items) => items.iter().flat_map(extract_calls_from_value).collect(),
        Value::Object(map) => {
            if let Some(Value::Array(items)) = map.get("tool_calls") {
                return items.iter().flat_map(extract_calls_from_value).collect();
            }
            let has_tool_key = map.get("tool").and_then(|v| v.as_str()).is_some();
            let has_argument_key = ["arguments", "args", "input", "parameters"]
                .iter()
                .any(|k| map.contains_key(*k));
            let has_function_object = map.get("function").map(|v| v.is_object()).unwrap_or(false);
            if !has_tool_key && !has_argument_key && !has_function_object {
                return Vec::new();
            }
            let Some(name) = call_name_from(value) else {
                return Vec::new();
            };
            vec![ParsedToolCall {
                name,
                arguments: call_arguments_from(value),
            }]
        }
        _ => Vec::new(),
    }
}

/// Find every balanced JSON object or array embedded in arbitrary text.
fn balanced_json_slices(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let open = bytes[i];
        if open != b'{' && open != b'[' {
            i += 1;
            continue;
        }
        let mut depth = 0i32;
        let mut in_string = false;
        let mut escape = false;
        let mut end = None;
        for (j, &b) in bytes.iter().enumerate().skip(i) {
            if in_string {
                if escape {
                    escape = false;
                } else if b == b'\\' {
                    escape = true;
                } else if b == b'"' {
                    in_string = false;
                }
                continue;
            }
            match b {
                b'"' => in_string = true,
                b'{' | b'[' => depth += 1,
                b'}' | b']' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(j + 1);
                        break;
                    }
                }
                _ => {}
            }
        }
        if let Some(end) = end {
            out.push(&text[i..end]);
            i = end;
        } else {
            break;
        }
    }
    out
}

/// Parse tool calls from buffered model text. Accepts a bare JSON object,
/// an OpenAI-style `tool_calls` list, a JSON array, or JSON embedded in
/// prose / code fences.
fn parse_tool_calls(text: &str) -> Vec<ParsedToolCall> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut calls = Vec::new();
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        calls.extend(extract_calls_from_value(&value));
    }
    if calls.is_empty() {
        for slice in balanced_json_slices(trimmed) {
            if let Ok(value) = serde_json::from_str::<Value>(slice) {
                calls.extend(extract_calls_from_value(&value));
                if calls.len() >= 8 {
                    break;
                }
            }
        }
    }
    calls
}

async fn emit_buffered(
    tool_mode: bool,
    buffered: &str,
    tx: &mpsc::Sender<Result<StreamEvent, ProviderError>>,
) {
    if !tool_mode {
        return;
    }
    let calls = parse_tool_calls(buffered);
    if calls.is_empty() {
        if !buffered.trim().is_empty() {
            let _ = tx
                .send(Ok(StreamEvent::TextDelta(buffered.to_string())))
                .await;
        }
        return;
    }
    for (index, call) in calls.iter().enumerate() {
        let id = format!("oc_call_{}", index + 1);
        let args_text = serde_json::to_string(&call.arguments).unwrap_or_else(|_| "{}".into());
        let _ = tx
            .send(Ok(StreamEvent::ToolCallDelta {
                index: index as u32,
                id: Some(id.clone()),
                name: Some(call.name.clone()),
                arguments_delta: args_text,
            }))
            .await;
        let _ = tx
            .send(Ok(StreamEvent::ToolCallComplete(
                companion_models::ToolCall {
                    id,
                    name: call.name.clone(),
                    arguments: call.arguments.clone(),
                },
            )))
            .await;
    }
}

#[async_trait]
impl ModelProvider for OpenCodeProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn kind(&self) -> companion_models::ProviderKind {
        companion_models::ProviderKind::OpenCode
    }

    fn local(&self) -> bool {
        self.local && url_is_local(self.client.base_url())
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        let models = self.client.list_models().await.map_err(map_err)?;
        let mut out = Vec::new();
        for m in &models {
            let info = self.to_model_info(m);
            let has_max = m.variants.iter().any(|v| v == "max");
            let mut variant_info = None;
            if has_max {
                let mut max_info = info.clone();
                let base = info.reference.model.clone();
                max_info.reference = ModelRef::new(&self.id, format!("{base}#max"));
                max_info.name = format!("{} (max)", info.name);
                max_info.notes = Some(format!(
                    "Served by the local OpenCode service (catalog provider '{}') with the max reasoning variant.",
                    m.provider_id
                ));
                variant_info = Some(max_info);
            }
            out.push(info);
            if let Some(v) = variant_info {
                out.push(v);
            }
        }
        Ok(out)
    }

    async fn chat_stream(
        &self,
        request: ChatRequest,
        cancel: CancellationToken,
    ) -> Result<ChatStream, ProviderError> {
        let (provider_id, model_id, variant) = self.parse_model(&request.model);
        let tool_mode = !request.tools.is_empty();
        let mut text = flatten_turns(&request.turns);
        if tool_mode {
            text.push('\n');
            text.push('\n');
            text.push_str(&build_tool_protocol(&request.tools));
        }
        // Bind the model and deny all OpenCode-native tools on the temporary
        // session: the model must not run shell/file tools behind OpenDive's
        // back, and V2 takes the model at session creation rather than in the
        // prompt body.
        let session = self
            .client
            .create_prompt_session(
                Some("OpenDive"),
                &OpenCodeModelRef {
                    provider_id: provider_id.clone(),
                    model_id: model_id.clone(),
                    variant: variant.clone(),
                },
            )
            .await
            .map_err(map_err)?;
        let session_id = session.id.clone();
        let stream_cancel = cancel.child_token();
        let events = match self.client.subscribe_events(stream_cancel.clone()).await {
            Ok(events) => events,
            Err(err) => {
                let _ = self.client.delete_session(&session_id).await;
                return Err(map_err(err));
            }
        };
        let prompt = OpenCodePromptRequest {
            text,
            model: Some(OpenCodeModelRef {
                provider_id,
                model_id,
                variant,
            }),
            agent: None,
            delivery: None,
            resume: None,
            files: Vec::new(),
        };
        if let Err(err) = self.client.send_prompt(&session_id, prompt).await {
            stream_cancel.cancel();
            let _ = self.client.delete_session(&session_id).await;
            return Err(map_err(err));
        }
        let (tx, rx) = mpsc::channel::<Result<StreamEvent, ProviderError>>(128);
        let client = self.client.clone();
        tokio::spawn(async move {
            let mut events = events;
            let mut buffered = String::new();
            let sid = session_id.as_str();
            loop {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => {
                        stream_cancel.cancel();
                        let _ = tokio::time::timeout(Duration::from_secs(2), client.interrupt_session(&session_id, false)).await;
                        let _ = tx.send(Ok(StreamEvent::Done { finish_reason: FinishReason::Cancelled })).await;
                        break;
                    }
                    item = events.next() => match item {
                        None => {
                            emit_buffered(tool_mode, &buffered, &tx).await;
                            let _ = tx.send(Ok(StreamEvent::Done { finish_reason: FinishReason::Stop })).await;
                            break;
                        }
                        Some(Err(err)) => {
                            let _ = tx.send(Err(map_err(err))).await;
                            break;
                        }
                        Some(Ok(ev)) => {
                            let event_sid = ev
                                .data
                                .get("sessionID")
                                .or_else(|| ev.data.get("sessionId"))
                                .and_then(|v| v.as_str());
                            if event_sid != Some(sid) {
                                continue;
                            }
                            match ev.event_type.as_str() {
                                "session.text.delta" => {
                                    if let Some(delta) = ev.data.get("delta").and_then(|v| v.as_str()) {
                                        if !delta.is_empty() {
                                            if tool_mode {
                                                buffered.push_str(delta);
                                            } else if tx.send(Ok(StreamEvent::TextDelta(delta.to_string()))).await.is_err() {
                                                break;
                                            }
                                        }
                                    }
                                }
                                "session.execution.failed" => {
                                    let message = ev
                                        .data
                                        .get("error")
                                        .and_then(|e| e.get("message"))
                                        .and_then(|m| m.as_str())
                                        .unwrap_or("execution failed")
                                        .to_string();
                                    let _ = tx.send(Err(ProviderError::Http(format!("OpenCode: {message}")))).await;
                                    break;
                                }
                                "session.execution.interrupted" => {
                                    let _ = tx.send(Ok(StreamEvent::Done { finish_reason: FinishReason::Cancelled })).await;
                                    break;
                                }
                                "session.execution.succeeded" | "session.idle" => {
                                    emit_buffered(tool_mode, &buffered, &tx).await;
                                    let _ = tx.send(Ok(StreamEvent::Done { finish_reason: FinishReason::Stop })).await;
                                    break;
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            stream_cancel.cancel();
            let _ =
                tokio::time::timeout(Duration::from_secs(3), client.delete_session(&session_id))
                    .await;
        });
        let stream = futures_util::stream::unfold(rx, |mut rx| async move {
            rx.recv().await.map(|item| (item, rx))
        });
        Ok(Box::pin(stream))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_model_references_with_providers_and_variants() {
        let provider =
            OpenCodeProvider::new("opencode", OpenCodeClient::new("http://127.0.0.1:1"), true);
        assert_eq!(
            provider.parse_model("deepseek-v4.1-flash-free"),
            (
                "opencode".to_string(),
                "deepseek-v4.1-flash-free".to_string(),
                None
            )
        );
        assert_eq!(
            provider.parse_model("opencode-go/muse-ember-1.1-free#max"),
            (
                "opencode-go".to_string(),
                "muse-ember-1.1-free".to_string(),
                Some("max".to_string())
            )
        );
        assert_eq!(
            provider.parse_model("opencode/deepseek-v4.1-flash-free#low"),
            (
                "opencode".to_string(),
                "deepseek-v4.1-flash-free".to_string(),
                Some("low".to_string())
            )
        );
    }

    #[test]
    fn flattens_conversation_and_keeps_single_user_message_verbatim() {
        let single = vec![ChatTurn::User {
            content: "hola".into(),
            images: vec![],
        }];
        assert_eq!(flatten_turns(&single), "hola");
        let multi = vec![
            ChatTurn::System {
                content: "be brief".into(),
            },
            ChatTurn::User {
                content: "hi".into(),
                images: vec![],
            },
            ChatTurn::Assistant {
                content: "hello".into(),
                tool_calls: vec![],
            },
            ChatTurn::User {
                content: "how are you?".into(),
                images: vec![],
            },
        ];
        let text = flatten_turns(&multi);
        assert!(text.contains("System instructions:\nbe brief"));
        assert!(text.contains("Assistant:\nhello"));
        assert!(text.contains("User:\nhow are you?"));
        assert!(text.contains("Respond to the last user message now"));

        let with_tools = vec![
            ChatTurn::User {
                content: "Pregúntame".into(),
                images: vec![],
            },
            ChatTurn::Assistant {
                content: String::new(),
                tool_calls: vec![companion_models::ToolCall {
                    id: "oc_call_1".into(),
                    name: "ask_user".into(),
                    arguments: serde_json::json!({"question": "¿Color?"}),
                }],
            },
            ChatTurn::Tool {
                tool_call_id: "oc_call_1".into(),
                name: "ask_user".into(),
                content: "The user answered (trusted, short reply): azul".into(),
            },
        ];
        let flat = flatten_turns(&with_tools);
        assert!(flat.contains("Assistant tool call(s):"));
        assert!(flat.contains("{\"tool\":\"ask_user\",\"arguments\":{\"question\":\"¿Color?\"}}"));
        assert!(flat.contains("The user answered (trusted, short reply): azul"));
    }

    #[test]
    fn parses_tool_calls_from_json_text() {
        let direct = parse_tool_calls(r#"{"tool":"click","arguments":{"x":10,"y":20}}"#);
        assert_eq!(direct.len(), 1);
        assert_eq!(direct[0].name, "click");
        assert_eq!(direct[0].arguments["x"], 10);

        let fenced = parse_tool_calls("Sure!\n\n```json\n{\"name\":\"ask_user\",\"arguments\":{\"question\":\"¿Cuál?\"}}\n```");
        assert_eq!(fenced.len(), 1);
        assert_eq!(fenced[0].name, "ask_user");
        assert_eq!(fenced[0].arguments["question"], "¿Cuál?");

        let openai_style = parse_tool_calls(
            r#"{"tool_calls":[{"id":"a","function":{"name":"finish_task","arguments":"{\"summary\":\"done\",\"success\":true}"}}]}"#,
        );
        assert_eq!(openai_style.len(), 1);
        assert_eq!(openai_style[0].name, "finish_task");
        assert_eq!(openai_style[0].arguments["success"], true);

        let prefixed = parse_tool_calls(r#"{"tool":"functions.list_windows","arguments":{}}"#);
        assert_eq!(prefixed[0].name, "list_windows");

        assert!(parse_tool_calls("Just a normal answer with a } brace").is_empty());
        assert!(parse_tool_calls("").is_empty());
    }

    #[test]
    fn tool_protocol_lists_tool_names_and_schemas() {
        let tools = vec![
            companion_models::ToolSpec::new(
                "click",
                "Click at x,y",
                serde_json::json!({"type":"object","properties":{"x":{"type":"integer"}},"required":["x"]}),
            ),
            companion_models::ToolSpec::new(
                "ask_user",
                "Ask a short question",
                serde_json::json!({"type":"object"}),
            ),
        ];
        let text = build_tool_protocol(&tools);
        assert!(text.contains("{\"tool\":\"<tool_name>\",\"arguments\":{...}}"));
        assert!(text.contains("- click: Click at x,y"));
        assert!(text.contains("- ask_user: Ask a short question"));
        assert!(text.contains("\"required\":[\"x\"]"));
    }
}
