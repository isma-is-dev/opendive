//! OpenCode V2 as a model provider for OpenDive chat.
//!
//! OpenCode's V2 server does not expose an OpenAI-compatible
//! `/v1/chat/completions` endpoint; it runs sessions and streams events. This
//! adapter creates a temporary session per chat completion, sends one prompt
//! with the configured model (including free `opencode` models and variants
//! such as `#max`), forwards `session.text.delta` events as [`StreamEvent`]s and
//! deletes the temporary session afterwards. Tools are bridged with a strict
//! JSON text protocol in the flattened prompt (see `build_tool_protocol`),
//! with a fallback parser for DeepSeek/DSML-style XML tool calls and cleanup
//! of leaked `<tool_result>` markup.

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
        "TOOL CALL PROTOCOL (desktop control tools):\nYou can use tools to observe and operate the user's desktop. To call a tool, reply with ONLY one JSON object and nothing else, in exactly this shape:\n{\"tool\":\"<tool_name>\",\"arguments\":{...}}\nNo markdown, no code fences and no prose before or after the JSON. Call at most one tool per reply. IMPORTANT: never use XML, DSML, <tool_call>, <function=...>, <parameter=...> or any native tool-call syntax; the ONLY accepted format is the JSON object above. Never write <tool_result> yourself: real tool results are delivered to you by the host after the call executes. If no tool is needed, reply with plain text only (no JSON).\nAvailable tools (name: description — JSON Schema of arguments):\n",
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
        None | Some(Value::Null) => {
            // Models sometimes flatten the arguments into the same object as
            // the tool name, e.g. {"tool":"finish_task","summary":"...","success":true}.
            if let Value::Object(map) = value {
                let mut args = serde_json::Map::new();
                for (key, val) in map {
                    if !matches!(
                        key.as_str(),
                        "tool" | "name" | "tool_name" | "type" | "id" | "function"
                    ) {
                        args.insert(key.clone(), val.clone());
                    }
                }
                if !args.is_empty() {
                    return Value::Object(args);
                }
            }
            serde_json::json!({})
        }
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

/// Remove `<tool_result>...</tool_result>` blocks that models sometimes
/// hallucinate or echo from native tool-calling transcripts.
fn strip_tool_results(text: &str) -> String {
    let mut out = text.to_string();
    while let Some(start) = out.find("<tool_result>") {
        if let Some(rel_end) = out[start..].find("</tool_result>") {
            let end = start + rel_end + "</tool_result>".len();
            out.replace_range(start..end, "");
        } else {
            out.truncate(start);
            break;
        }
    }
    out
}

/// Remove blocks that start with `open` and end with `close` (dropping an
/// unclosed trailing block once the stream has ended).
fn remove_markup_block(out: &mut String, open: &str, close: &str) {
    while let Some(start) = out.find(open) {
        if let Some(rel_end) = out[start..].find(close) {
            let end = start + rel_end + close.len();
            out.replace_range(start..end, "");
        } else {
            out.truncate(start);
            break;
        }
    }
}

/// Canonicalize DeepSeek/DSML markers: real models may put whitespace around
/// the keyword and between the closing bar and the tag name, e.g.
/// `</｜DSML｜ invoke>` or `<｜DSML｜ parameter ...>`. Returns the input unchanged
/// (only marker spacing is normalized) so offsets stay stable.
fn normalize_dsml_markers(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '<' {
            let mut j = i + 1;
            let closing = j < chars.len() && chars[j] == '/';
            if closing {
                j += 1;
            }
            if j < chars.len() && (chars[j] == '｜' || chars[j] == '|') {
                j += 1;
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                let keyword_start = j;
                while j < chars.len() && chars[j].is_ascii_alphabetic() {
                    j += 1;
                }
                let keyword: String = chars[keyword_start..j].iter().collect();
                if keyword.eq_ignore_ascii_case("DSML") {
                    while j < chars.len() && chars[j].is_whitespace() {
                        j += 1;
                    }
                    if j < chars.len() && (chars[j] == '｜' || chars[j] == '|') {
                        j += 1;
                        while j < chars.len() && chars[j].is_whitespace() {
                            j += 1;
                        }
                        out.push('<');
                        if closing {
                            out.push('/');
                        }
                        out.push('｜');
                        out.push_str("DSML");
                        out.push('｜');
                        i = j;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Remove all DSML / XML tool-call markup from model prose so raw tags never
/// reach the user or the planner summary.
fn strip_tool_markup(text: &str) -> String {
    let normalized = normalize_dsml_markers(text);
    let mut out = strip_tool_results(&normalized);
    for (open, close) in [
        ("<tool_call>", "</tool_call>"),
        ("<function=", "</function>"),
        ("<function ", "</function>"),
        ("<｜DSML｜function_calls>", "</｜DSML｜function_calls>"),
        ("<｜DSML｜calls>", "</｜DSML｜calls>"),
        ("<｜DSML｜invoke", "</｜DSML｜invoke>"),
        ("<｜DSML｜parameter", "</｜DSML｜parameter>"),
        ("<｜tool_calls_begin｜>", "<｜tool_calls_end｜>"),
        ("<｜tool_call_begin｜>", "<｜tool_call_end｜>"),
        ("<|DSML|function_calls>", "</|DSML|function_calls>"),
        ("<|DSML|calls>", "</|DSML|calls>"),
        ("<|DSML|invoke", "</|DSML|invoke>"),
        ("<|DSML|parameter", "</|DSML|parameter>"),
    ] {
        remove_markup_block(&mut out, open, close);
    }
    for tag in [
        "<tool_call>",
        "</tool_call>",
        "</tool_result>",
        "<tool_result>",
        "</function>",
    ] {
        out = out.replace(tag, "");
    }
    // Drop stray DSML/special-token tags such as <｜DSML｜calls> or
    // <｜tool_calls_end｜> that may remain after their content was removed.
    for bar in ['｜', '|'] {
        let open = format!("<{bar}");
        let close = format!("{bar}>");
        while let Some(start) = out.find(&open) {
            if let Some(rel_end) = out[start..].find(&close) {
                let end = start + rel_end + close.len();
                let token = &out[start..end];
                let lower = token.to_ascii_lowercase();
                if lower.contains("dsml") || lower.contains("tool") {
                    out.replace_range(start..end, "");
                    continue;
                }
            }
            break;
        }
    }
    out.trim().to_string()
}

fn parse_dsml_parameters(body: &str) -> Value {
    let mut map = serde_json::Map::new();
    let mut rest = body;
    while let Some(pos) = rest.find("<parameter") {
        let after = &rest[pos + "<parameter".len()..];
        let Some(gt) = after.find('>') else { break };
        let header = after[..gt].trim();
        let key = if let Some(rest) = header.strip_prefix('=') {
            rest.trim().trim_matches(['"', '\'']).to_string()
        } else if let Some(idx) = header.find("name=") {
            header[idx + 5..]
                .trim()
                .trim_start_matches(['"', '\''])
                .split(['"', '\'', ' ', '\t', '\n', '\r'])
                .next()
                .unwrap_or("")
                .to_string()
        } else {
            String::new()
        };
        let val_start = pos + "<parameter".len() + gt + 1;
        let Some(rel_end) = rest[val_start..].find("</parameter>") else {
            break;
        };
        let raw_val = rest[val_start..val_start + rel_end].trim();
        if !key.is_empty() {
            let looks_structured = raw_val.starts_with('{')
                || raw_val.starts_with('[')
                || raw_val == "true"
                || raw_val == "false"
                || raw_val.parse::<f64>().is_ok();
            let value = if looks_structured {
                serde_json::from_str::<Value>(raw_val)
                    .unwrap_or_else(|_| Value::String(raw_val.to_string()))
            } else {
                Value::String(raw_val.to_string())
            };
            map.insert(key, value);
        }
        rest = &rest[val_start + rel_end + "</parameter>".len()..];
    }
    if map.is_empty() {
        let trimmed = body.trim();
        if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(trimmed) {
            return Value::Object(obj);
        }
    }
    Value::Object(map)
}

fn attr_value(header: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=");
    let idx = header.find(&needle)?;
    let rest = header[idx + needle.len()..].trim_start();
    let quote = rest.chars().next()?;
    if quote == '"' || quote == '\'' {
        let inner = &rest[1..];
        let end = inner.find(quote)?;
        Some(inner[..end].to_string())
    } else {
        Some(
            rest.split_whitespace()
                .next()
                .unwrap_or("")
                .trim_end_matches('/')
                .to_string(),
        )
    }
}

fn parse_dsml_marker_value(raw: &str, force_string: bool) -> Value {
    if force_string {
        return Value::String(raw.to_string());
    }
    let looks_structured = raw.starts_with('{')
        || raw.starts_with('[')
        || raw == "true"
        || raw == "false"
        || raw == "null"
        || raw.parse::<f64>().is_ok();
    if looks_structured {
        serde_json::from_str::<Value>(raw).unwrap_or_else(|_| Value::String(raw.to_string()))
    } else {
        Value::String(raw.to_string())
    }
}

/// Parse DeepSeek full-width DSML tool calls, e.g.
/// `<｜DSML｜calls><｜DSML｜invoke name="read_clipboard"></｜DSML｜invoke></｜DSML｜calls>`
/// and `<｜DSML｜invoke name="open_path"><｜DSML｜parameter name="path" string="true">...</｜DSML｜parameter></｜DSML｜invoke>`.
fn parse_dsml_marker_tool_calls(text: &str) -> Vec<ParsedToolCall> {
    let mut calls = Vec::new();
    let mut rest = text;
    loop {
        let next = ["<｜DSML｜invoke", "<|DSML|invoke"]
            .iter()
            .filter_map(|pat| rest.find(pat).map(|pos| (pos, *pat)))
            .min_by_key(|(pos, _)| *pos);
        let Some((pos, open)) = next else { break };
        let after = &rest[pos + open.len()..];
        let Some(gt) = after.find('>') else { break };
        let header = after[..gt].trim();
        let name = attr_value(header, "name")
            .unwrap_or_default()
            .trim()
            .trim_start_matches("functions.")
            .trim_start_matches("tools.")
            .to_string();
        let body_start = pos + open.len() + gt + 1;
        let close_candidates = ["</｜DSML｜invoke>", "</|DSML|invoke>"];
        let close = close_candidates
            .iter()
            .filter_map(|c| rest[body_start..].find(c).map(|rel| (rel, *c)))
            .min_by_key(|(rel, _)| *rel);
        let Some((rel_end, close_tag)) = close else {
            break;
        };
        let body = &rest[body_start..body_start + rel_end];
        if !name.is_empty() {
            let mut args = serde_json::Map::new();
            let mut body_rest = body;
            loop {
                let param_open = ["<｜DSML｜parameter", "<|DSML|parameter"]
                    .iter()
                    .filter_map(|p| body_rest.find(p).map(|i| (i, *p)))
                    .min_by_key(|(i, _)| *i);
                let Some((p_pos, p_open)) = param_open else {
                    break;
                };
                let p_after = &body_rest[p_pos + p_open.len()..];
                let Some(p_gt) = p_after.find('>') else { break };
                let p_header = p_after[..p_gt].trim();
                let key = attr_value(p_header, "name").unwrap_or_default();
                let force_string =
                    p_header.contains("string=\"true\"") || p_header.contains("string='true'");
                let p_val_start = p_pos + p_open.len() + p_gt + 1;
                let p_close = ["</｜DSML｜parameter>", "</|DSML|parameter>"]
                    .iter()
                    .filter_map(|c| body_rest[p_val_start..].find(c).map(|rel| (rel, *c)))
                    .min_by_key(|(rel, _)| *rel);
                let Some((p_rel, p_close_tag)) = p_close else {
                    break;
                };
                let raw_val = body_rest[p_val_start..p_val_start + p_rel].trim();
                if !key.is_empty() {
                    args.insert(key, parse_dsml_marker_value(raw_val, force_string));
                }
                body_rest = &body_rest[p_val_start + p_rel + p_close_tag.len()..];
            }
            calls.push(ParsedToolCall {
                name,
                arguments: Value::Object(args),
            });
        }
        rest = &rest[body_start + rel_end + close_tag.len()..];
    }
    calls
}

/// Fallback parser for DeepSeek/DSML-style XML tool calls, e.g.
/// `<tool_call><function=open_path><parameter=path>https://...</parameter></function></tool_call>`
/// and the full-width DSML `<｜DSML｜invoke name="...">` format.
fn parse_dsml_tool_calls(text: &str) -> Vec<ParsedToolCall> {
    let normalized = normalize_dsml_markers(text);
    let text = normalized.as_str();
    let mut calls = parse_dsml_marker_tool_calls(text);
    let mut rest = text;
    while let Some(pos) = rest.find("<function") {
        let after = &rest[pos + "<function".len()..];
        let Some(gt) = after.find('>') else { break };
        let header = after[..gt].trim();
        let raw_name = if let Some(name) = header.strip_prefix('=') {
            name.trim().trim_matches(['"', '\''])
        } else if let Some(idx) = header.find("name=") {
            header[idx + 5..]
                .trim()
                .trim_start_matches(['"', '\''])
                .split(['"', '\'', ' ', '\t', '\n', '\r'])
                .next()
                .unwrap_or("")
        } else {
            ""
        };
        let name = raw_name
            .trim_start_matches("functions.")
            .trim_start_matches("tools.")
            .to_string();
        let body_start = pos + "<function".len() + gt + 1;
        let Some(rel_end) = rest[body_start..].find("</function>") else {
            break;
        };
        let body = &rest[body_start..body_start + rel_end];
        if !name.is_empty() {
            calls.push(ParsedToolCall {
                name,
                arguments: parse_dsml_parameters(body),
            });
        }
        rest = &rest[body_start + rel_end + "</function>".len()..];
    }
    calls
}

/// Parse tool calls from buffered model text. Accepts a bare JSON object,
/// an OpenAI-style `tool_calls` list, a JSON array, JSON embedded in
/// prose / code fences, or DSML/XML `<function=...>` calls as a fallback.
fn parse_tool_calls(text: &str) -> Vec<ParsedToolCall> {
    let dsml = parse_dsml_tool_calls(text);
    if !dsml.is_empty() {
        return dsml;
    }
    let cleaned = strip_tool_results(text);
    let trimmed = cleaned.trim();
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

const MARKUP_STARTS: &[&str] = &[
    "<｜DSML｜",
    "</｜DSML｜",
    "<|DSML|",
    "</|DSML|",
    "<tool_call>",
    "<tool_result>",
    "<function=",
    "<function ",
    "<parameter",
    "<｜tool_calls_begin｜>",
    "<｜tool_call_begin｜>",
    "<|tool_calls_begin|>",
    "<|tool_call_begin|>",
];

/// Streaming text filter that strips tool-call markup from chat replies even
/// when the provider is used without OpenDive tools (plain chat mode). It emits
/// normal text as it arrives and only holds back a short suffix when it could
/// be the start of a markup tag.
#[derive(Default)]
struct MarkupFilter {
    pending: String,
}

impl MarkupFilter {
    fn push(&mut self, delta: &str) -> String {
        self.pending.push_str(delta);
        self.pending = normalize_dsml_markers(&self.pending);
        let mut out = String::new();
        loop {
            let Some(idx) = self.pending.match_indices('<').map(|(i, _)| i).find(|&i| {
                let rest = &self.pending[i..];
                MARKUP_STARTS.iter().any(|marker| {
                    rest.starts_with(marker)
                        || (rest.len() < marker.len() && marker.starts_with(rest))
                })
            }) else {
                // No marker start; still hold a trailing partial token (e.g. "<" or "<｜").
                let hold = trailing_marker_prefix_len(&self.pending);
                let split = self.pending.len() - hold;
                out.push_str(&self.pending[..split]);
                self.pending = self.pending[split..].to_string();
                return out;
            };
            let rest = &self.pending[idx..];
            if MARKUP_STARTS.iter().any(|m| rest.starts_with(*m)) {
                out.push_str(&self.pending[..idx]);
                if let Some(consumed) = markup_block_len(rest) {
                    self.pending = self.pending[idx + consumed..].to_string();
                    continue;
                }
                // Partial block: keep from the marker start and wait for more deltas.
                self.pending = self.pending[idx..].to_string();
                return out;
            }
            // Partial marker prefix at the end of pending: emit text before it.
            out.push_str(&self.pending[..idx]);
            self.pending = self.pending[idx..].to_string();
            return out;
        }
    }

    fn finish(&mut self) -> String {
        let mut out = self.push("");
        out.push_str(&strip_tool_markup(&self.pending));
        self.pending.clear();
        out
    }
}

/// Length of a suffix of `text` that is a prefix of one of the markup starts.
fn trailing_marker_prefix_len(text: &str) -> usize {
    let max = MARKUP_STARTS
        .iter()
        .map(|m| m.len())
        .max()
        .unwrap_or(0)
        .min(text.len());
    for len in (1..=max).rev() {
        let boundary = text.len() - len;
        if !text.is_char_boundary(boundary) {
            continue;
        }
        let suffix = &text[boundary..];
        if MARKUP_STARTS.iter().any(|m| m.starts_with(suffix)) {
            return len;
        }
    }
    0
}

/// If `rest` begins with a complete markup block, return its byte length.
/// Returns None while the block is still incomplete.
fn markup_block_len(rest: &str) -> Option<usize> {
    let close_pairs: &[(&str, &str)] = &[
        ("<｜DSML｜calls>", "</｜DSML｜calls>"),
        ("<｜DSML｜function_calls>", "</｜DSML｜function_calls>"),
        ("<｜DSML｜invoke", "</｜DSML｜invoke>"),
        ("<｜DSML｜parameter", "</｜DSML｜parameter>"),
        ("<|DSML|calls>", "</|DSML|calls>"),
        ("<|DSML|function_calls>", "</|DSML|function_calls>"),
        ("<|DSML|invoke", "</|DSML|invoke>"),
        ("<|DSML|parameter", "</|DSML|parameter>"),
        ("<tool_call>", "</tool_call>"),
        ("<tool_result>", "</tool_result>"),
        ("<function=", "</function>"),
        ("<function ", "</function>"),
        ("<parameter", "</parameter>"),
        ("<｜tool_calls_begin｜>", "<｜tool_calls_end｜>"),
        ("<｜tool_call_begin｜>", "<｜tool_call_end｜>"),
        ("<|tool_calls_begin|>", "<|tool_calls_end|>"),
        ("<|tool_call_begin|>", "<|tool_call_end|>"),
    ];
    // A closing tag (e.g. a stray `</｜DSML｜invoke>`) completes at its `>`.
    if rest.starts_with("</") {
        return rest.find('>').map(|gt| gt + 1);
    }
    if let Some((_, close)) = close_pairs.iter().find(|(open, _)| rest.starts_with(open)) {
        // For invoke/calls/parameter/call tags, consume attributes up to `>`.
        let open_end = rest.find('>').map(|gt| gt + 1)?;
        let rel = rest[open_end..].find(close)?;
        return Some(open_end + rel + close.len());
    }
    // Unknown DSML/special tag: drop the tag itself and keep waiting for more.
    if rest.starts_with("<｜") || rest.starts_with("<|") {
        return rest.find('>').map(|gt| gt + 1);
    }
    None
}

async fn flush_model_text(
    tool_mode: bool,
    buffered: &str,
    filter: &mut MarkupFilter,
    tx: &mpsc::Sender<Result<StreamEvent, ProviderError>>,
) {
    if tool_mode {
        emit_buffered(tool_mode, buffered, tx).await;
        return;
    }
    let tail = filter.finish();
    if !tail.is_empty() {
        let _ = tx.send(Ok(StreamEvent::TextDelta(tail))).await;
    }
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
        let clean = strip_tool_markup(buffered);
        if !clean.is_empty() {
            let _ = tx.send(Ok(StreamEvent::TextDelta(clean))).await;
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
            let mut filter = MarkupFilter::default();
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
                            flush_model_text(tool_mode, &buffered, &mut filter, &tx).await;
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
                                            } else {
                                                let clean = filter.push(delta);
                                                if !clean.is_empty() && tx.send(Ok(StreamEvent::TextDelta(clean))).await.is_err() {
                                                    break;
                                                }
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
                                    flush_model_text(tool_mode, &buffered, &mut filter, &tx).await;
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
    fn parses_dsml_xml_tool_calls_as_fallback() {
        let dsml = "<tool_call>\n<function=open_path>\n<parameter=path>https://www.infojobs.net/</parameter>\n</function>\n</tool_call>";
        let calls = parse_tool_calls(dsml);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "open_path");
        assert_eq!(calls[0].arguments["path"], "https://www.infojobs.net/");

        let attributed = "<function name=\"click\"><parameter name=\"x\">10</parameter><parameter name=\"y\">20</parameter></function>";
        let calls = parse_tool_calls(attributed);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "click");
        assert_eq!(calls[0].arguments["x"], 10);
        assert_eq!(calls[0].arguments["y"], 20);

        let escaped = parse_tool_calls(
            "<tool_call><function=press_keys><parameter=keys>[\"ctrl\",\"c\"]</parameter></function></tool_call>",
        );
        assert_eq!(escaped.len(), 1);
        assert_eq!(escaped[0].arguments["keys"][0], "ctrl");
    }

    #[test]
    fn parses_fullwidth_dsml_invoke_tool_calls() {
        let raw = "Ábreme el link.\n<｜DSML｜calls>\n<｜DSML｜invoke name=\"read_clipboard\">\n</｜DSML｜invoke>\n</｜DSML｜calls>";
        let calls = parse_tool_calls(raw);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "read_clipboard");
        assert_eq!(calls[0].arguments, serde_json::json!({}));
        assert_eq!(strip_tool_markup(raw), "Ábreme el link.");

        let open = "<｜DSML｜calls><｜DSML｜invoke name=\"open_path\"><｜DSML｜parameter name=\"path\" string=\"true\">https://www.linkedin.com/in/ismadev/</｜DSML｜parameter></｜DSML｜invoke></｜DSML｜calls>";
        let calls = parse_tool_calls(open);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "open_path");
        assert_eq!(
            calls[0].arguments["path"],
            "https://www.linkedin.com/in/ismadev/"
        );
        assert_eq!(strip_tool_markup(open), "");

        let numeric = "<｜DSML｜invoke name=\"click\"><｜DSML｜parameter name=\"x\">42</｜DSML｜parameter><｜DSML｜parameter name=\"y\">7</｜DSML｜parameter></｜DSML｜invoke>";
        let calls = parse_tool_calls(numeric);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].arguments["x"], 42);
        assert_eq!(calls[0].arguments["y"], 7);
    }

    #[test]
    fn parses_spaced_dsml_invoke_and_flattened_json_arguments() {
        let raw = "\n\n<\u{FF5C}DSML\u{FF5C} calls>\n<\u{FF5C}DSML\u{FF5C} invoke name=\"read_accessibility_tree\">\n<\u{FF5C}DSML\u{FF5C} parameter name=\"window_id\" string=\"false\">200</\u{FF5C}DSML\u{FF5C} parameter>\n</\u{FF5C}DSML\u{FF5C} invoke>\n</\u{FF5C}DSML\u{FF5C} calls>";
        let calls = parse_tool_calls(raw);
        assert_eq!(calls.len(), 1, "spaced DSML must parse: {calls:?}");
        assert_eq!(calls[0].name, "read_accessibility_tree");
        assert_eq!(calls[0].arguments, serde_json::json!({"window_id": 200}));
        assert_eq!(strip_tool_markup(raw), "");

        let flat = parse_tool_calls(
            r#"{"tool":"finish_task","success":false,"summary":"No encontre el boton"}"#,
        );
        assert_eq!(flat.len(), 1);
        assert_eq!(flat[0].name, "finish_task");
        assert_eq!(flat[0].arguments["success"], false);
        assert_eq!(flat[0].arguments["summary"], "No encontre el boton");
    }

    #[test]
    fn streaming_markup_filter_never_emits_dsml_tags() {
        let chunks = [
            "Hola ",
            "<｜DS",
            "ML｜calls>\n<｜DSML｜invoke name=\"read_clipboard\">\n</｜DSML｜invoke>\n</｜DSML｜calls>",
            " mundo",
            " <tool_call><function=open_path><parameter=path>https://x.test/</parameter></function></tool_call>!",
        ];
        let mut filter = MarkupFilter::default();
        let mut streamed = String::new();
        for chunk in chunks {
            streamed.push_str(&filter.push(chunk));
            assert!(!streamed.contains("DSML"), "leaked markup: {streamed}");
            assert!(!streamed.contains("tool_call"), "leaked markup: {streamed}");
        }
        streamed.push_str(&filter.finish());
        assert_eq!(streamed, "Hola  mundo !");
    }

    #[test]
    fn strips_hallucinated_tool_result_and_call_markup() {
        let mixed = "<tool_call><function=open_path><parameter=path>https://www.infojobs.net/</parameter></function></tool_call><tool_result>{\"error\":{\"message\":\"No tool named open_path\"}}</tool_result>";
        assert_eq!(parse_tool_calls(mixed).len(), 1);
        assert_eq!(strip_tool_markup(mixed), "");

        let with_text = "Listo.\n<tool_result>{\"error\":\"boom\"}</tool_result>\nHecho.";
        assert_eq!(strip_tool_markup(with_text), "Listo.\n\nHecho.");

        let only_result = "<tool_result>{\"ok\":true}</tool_result>";
        assert!(parse_tool_calls(only_result).is_empty());
        assert_eq!(strip_tool_markup(only_result), "");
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
