//! Provider-neutral chat types exchanged with every model provider.

use serde::{Deserialize, Serialize};

use companion_protocol::{FinishReason, TokenUsage, ToolCall};

use crate::error::ProviderError;

/// Extract the host from a URL string without pulling in a URL parser crate.
/// Returns the lower-cased host, without port or IPv6 brackets.
pub fn url_host(url: &str) -> Option<String> {
    let after_scheme = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = after_scheme.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    if let Some(rest) = host_port.strip_prefix('[') {
        // IPv6 literal: [::1]:8080
        return rest
            .split(']')
            .next()
            .filter(|h| !h.is_empty())
            .map(str::to_string);
    }
    let host = host_port.split(':').next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

/// Whether a host name refers to this machine (loopback).
///
/// Only the exact loopback spellings are accepted: `localhost`, `127.0.0.1`
/// and `::1` (with or without brackets).
pub fn is_local_host(host: &str) -> bool {
    let host = host
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();
    let host = host.strip_suffix('.').unwrap_or(&host);
    matches!(host, "localhost" | "127.0.0.1" | "::1")
}

/// Whether a URL points at this machine.
pub fn url_is_local(url: &str) -> bool {
    url_host(url).is_some_and(|h| is_local_host(&h))
}

/// Gate for outbound model traffic.
///
/// `LocalOnly` is the privacy hard-stop: any request whose URL host is not
/// loopback fails with ProviderError::BlockedByPolicy *before* anything
/// is sent, so a misconfigured remote endpoint can never leak a prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NetworkPolicy {
    /// No restriction beyond whatever each provider does.
    #[default]
    AllowAll,
    /// Only loopback URLs (localhost / 127.0.0.1 / ::1) may be contacted.
    LocalOnly,
}

impl NetworkPolicy {
    /// Whether a request to `url` may proceed under this policy.
    pub fn allows_url(&self, url: &str) -> bool {
        match self {
            Self::AllowAll => true,
            Self::LocalOnly => url_is_local(url),
        }
    }

    /// Fail with ProviderError::BlockedByPolicy when `url` is not allowed.
    ///
    /// Call this before building or sending any request.
    pub fn check_url(&self, url: &str) -> Result<(), ProviderError> {
        if self.allows_url(url) {
            Ok(())
        } else {
            let host = url_host(url).unwrap_or_else(|| "<unparseable host>".to_string());
            Err(ProviderError::BlockedByPolicy(format!(
                "local-only policy forbids contacting host '{host}'"
            )))
        }
    }

    pub fn is_local_only(&self) -> bool {
        matches!(self, Self::LocalOnly)
    }
}

/// One turn of a chat conversation, in provider-neutral form.
///
/// Serializes with an internal `role` tag (snake_case); field names are
/// camelCase on the wire (`toolCallId`, `toolCalls`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum ChatTurn {
    /// System instruction text.
    System {
        /// The instruction text.
        content: String,
    },
    /// A user message, optionally with images.
    #[serde(rename_all = "camelCase")]
    User {
        /// The message text (may be empty when only images are attached).
        content: String,
        /// Image payloads: raw base64 strings or full `data:` URLs. Providers
        /// that need a data URL add the `data:image/png;base64,` prefix when
        /// it is missing.
        #[serde(default)]
        images: Vec<String>,
    },
    /// An assistant message, optionally carrying tool calls it issued.
    #[serde(rename_all = "camelCase")]
    Assistant {
        /// The visible assistant text (may be empty for pure tool calls).
        content: String,
        /// Tool calls the assistant issued in this turn.
        #[serde(default)]
        tool_calls: Vec<ToolCall>,
    },
    /// The result of a tool call, fed back to the model.
    #[serde(rename_all = "camelCase")]
    Tool {
        /// Identifier of the call this result answers.
        tool_call_id: String,
        /// Name of the tool that produced the result.
        name: String,
        /// The tool result, already rendered as text.
        content: String,
    },
}

impl ChatTurn {
    pub fn system(content: impl Into<String>) -> Self {
        Self::System {
            content: content.into(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self::User {
            content: content.into(),
            images: Vec::new(),
        }
    }

    pub fn user_with_images(content: impl Into<String>, images: Vec<String>) -> Self {
        Self::User {
            content: content.into(),
            images,
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self::Assistant {
            content: content.into(),
            tool_calls: Vec::new(),
        }
    }

    pub fn tool(
        tool_call_id: impl Into<String>,
        name: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self::Tool {
            tool_call_id: tool_call_id.into(),
            name: name.into(),
            content: content.into(),
        }
    }
}

/// A tool the model may call, described in provider-neutral form.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ToolSpec {
    /// Tool name as the model will see it.
    pub name: String,
    /// Human/model-readable description of what the tool does.
    #[serde(default)]
    pub description: String,
    /// JSON Schema object describing the tool arguments.
    #[serde(default)]
    pub parameters: serde_json::Value,
}

impl ToolSpec {
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        parameters: serde_json::Value,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            parameters,
        }
    }
}

/// A single chat completion request.
///
/// `stream: true` asks the provider for an incremental StreamEvent
/// stream; `stream: false` asks for one complete answer (providers still
/// deliver it as stream events, for a uniform consumer API).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ChatRequest {
    /// Model identifier at the target provider (without provider prefix).
    pub model: String,
    /// Conversation history, oldest first.
    #[serde(default)]
    pub turns: Vec<ChatTurn>,
    /// Tools the model may call in this request.
    #[serde(default)]
    pub tools: Vec<ToolSpec>,
    /// Sampling temperature, when the caller wants one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// Maximum generated tokens, when the caller wants a cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// Whether to stream tokens incrementally.
    #[serde(default)]
    pub stream: bool,
}

impl ChatRequest {
    /// A streaming request for `model` with the given conversation.
    pub fn new(model: impl Into<String>, turns: Vec<ChatTurn>) -> Self {
        Self {
            model: model.into(),
            turns,
            tools: Vec::new(),
            temperature: None,
            max_tokens: None,
            stream: true,
        }
    }

    /// A one-shot (non-streaming) single user message.
    pub fn text(model: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            stream: false,
            turns: vec![ChatTurn::user(content)],
            ..Self::new(model, Vec::new())
        }
    }

    pub fn with_tools(mut self, tools: Vec<ToolSpec>) -> Self {
        self.tools = tools;
        self
    }

    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = Some(temperature);
        self
    }

    pub fn with_max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = Some(max_tokens);
        self
    }
}

/// One incremental piece of a chat completion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StreamEvent {
    /// A fragment of assistant text.
    TextDelta(String),
    /// A fragment of an in-progress tool call.
    ToolCallDelta {
        /// Index of the tool call within this completion (0-based).
        index: u32,
        /// Tool call id, present on the first fragment(s) that carry it.
        id: Option<String>,
        /// Tool name, present on the first fragment(s) that carry it.
        name: Option<String>,
        /// Arguments fragment (raw JSON text, may be empty).
        arguments_delta: String,
    },
    /// A tool call whose arguments are now complete.
    ToolCallComplete(ToolCall),
    /// Token usage reported by the provider.
    Usage(TokenUsage),
    /// The completion finished; every stream ends with exactly one of these.
    Done {
        /// Why the completion ended.
        finish_reason: FinishReason,
    },
}

impl StreamEvent {
    pub fn text(delta: impl Into<String>) -> Self {
        Self::TextDelta(delta.into())
    }

    pub fn done(finish_reason: FinishReason) -> Self {
        Self::Done { finish_reason }
    }
}

/// A lazy stream of completion events. Polling it drives the network read;
/// dropping it aborts the request. Every stream ends after a `Done` event
/// (or after one `Err` item for unrecoverable mid-stream failures).
pub type ChatStream = futures_util::stream::BoxStream<'static, Result<StreamEvent, ProviderError>>;

/// Result of probing a provider/model pair for its real capabilities.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityReport {
    /// Model identifier that was probed.
    pub model: String,
    /// Whether the provider answered at all.
    pub reachable: bool,
    /// Whether streaming responses were observed/supported.
    pub streaming: bool,
    /// Whether tool calling was observed/supported.
    pub tool_calling: bool,
    /// Whether image input was observed/supported.
    pub vision: bool,
    /// Whether a probe was actually attempted (vs. assumed defaults).
    pub probed: bool,
    /// Human-readable evidence lines behind the booleans above.
    #[serde(default)]
    pub evidence: Vec<String>,
    /// Probe time in Unix milliseconds.
    #[serde(default)]
    pub probed_at_unix_ms: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_host_spellings() {
        assert!(is_local_host("localhost"));
        assert!(is_local_host("LOCALHOST"));
        assert!(is_local_host("127.0.0.1"));
        assert!(is_local_host("::1"));
        assert!(is_local_host("[::1]"));
        assert!(!is_local_host("example.com"));
        assert!(!is_local_host("192.168.1.4"));
        assert!(!is_local_host(""));
    }

    #[test]
    fn url_host_extraction() {
        assert_eq!(
            url_host("http://127.0.0.1:11434/v1").as_deref(),
            Some("127.0.0.1")
        );
        assert_eq!(
            url_host("https://api.openai.com/v1").as_deref(),
            Some("api.openai.com")
        );
        assert_eq!(url_host("http://[::1]:8080/v1").as_deref(), Some("::1"));
        assert_eq!(
            url_host("http://user@localhost:1234/x?y=1").as_deref(),
            Some("localhost")
        );
        assert_eq!(url_host(""), None);
    }

    #[test]
    fn local_only_policy_blocks_remote_before_any_io() {
        let policy = NetworkPolicy::LocalOnly;
        assert!(policy.check_url("http://127.0.0.1:11434/v1").is_ok());
        assert!(policy.check_url("http://localhost:8080/v1").is_ok());
        assert!(policy.check_url("http://[::1]:8080/v1").is_ok());
        let err = policy.check_url("http://example.com/v1").unwrap_err();
        assert!(matches!(err, ProviderError::BlockedByPolicy(_)), "{err:?}");
        assert!(matches!(
            policy.check_url("https://api.openai.com/v1").unwrap_err(),
            ProviderError::BlockedByPolicy(_)
        ));
        assert!(NetworkPolicy::AllowAll
            .check_url("https://api.openai.com/v1")
            .is_ok());
    }

    #[test]
    fn chat_turn_serde_roundtrip_and_tags() {
        let turns = vec![
            ChatTurn::system("be brief"),
            ChatTurn::user_with_images("look", vec!["abc".into()]),
            ChatTurn::Assistant {
                content: String::new(),
                tool_calls: vec![ToolCall {
                    id: "c1".into(),
                    name: "f".into(),
                    arguments: serde_json::json!({"a": 1}),
                }],
            },
            ChatTurn::tool("c1", "f", "done"),
        ];
        let value = serde_json::to_value(&turns).unwrap();
        assert_eq!(value[0]["role"], "system");
        assert_eq!(value[1]["role"], "user");
        assert_eq!(value[1]["images"][0], "abc");
        assert_eq!(value[2]["role"], "assistant");
        assert_eq!(value[2]["toolCalls"][0]["arguments"]["a"], 1);
        assert_eq!(value[3]["role"], "tool");
        assert_eq!(value[3]["toolCallId"], "c1");
        let back: Vec<ChatTurn> = serde_json::from_value(value).unwrap();
        assert_eq!(back, turns);
        // images / tool_calls are optional on the wire.
        let minimal: ChatTurn =
            serde_json::from_value(serde_json::json!({"role":"user","content":"hi"})).unwrap();
        assert_eq!(minimal, ChatTurn::user("hi"));
    }

    #[test]
    fn request_serde_camel_case() {
        let req = ChatRequest::new("m", vec![ChatTurn::user("hi")]).with_max_tokens(42);
        let value = serde_json::to_value(&req).unwrap();
        assert_eq!(value["maxTokens"], 42);
        assert_eq!(value["stream"], true);
        assert!(value.get("temperature").is_none());
    }
}
