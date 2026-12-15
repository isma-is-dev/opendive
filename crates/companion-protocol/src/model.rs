use serde::{Deserialize, Serialize};

use crate::ids::ModelRef;

/// Privacy/execution profiles. Switching a profile is an explicit user action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionProfile {
    /// No external network connections; local models, local voice, local automation only.
    Offline,
    /// Free models with explicit control over what leaves the machine.
    Free,
    /// User-authorized remote providers with explicit privacy settings.
    PrivateCloud,
    /// Local perception/automation/sensitive processing with authorized remote reasoning.
    Hybrid,
}

impl ExecutionProfile {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Offline => "Offline",
            Self::Free => "Free",
            Self::PrivateCloud => "Private cloud",
            Self::Hybrid => "Hybrid",
        }
    }

    /// Whether the profile forbids remote (non-loopback) network traffic for inference.
    pub fn forbids_remote_inference(&self) -> bool {
        matches!(self, Self::Offline)
    }

    pub fn all() -> &'static [ExecutionProfile] {
        &[Self::Offline, Self::Free, Self::PrivateCloud, Self::Hybrid]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    OpenCode,
    OpenCodeZen,
    Ollama,
    LlamaCpp,
    LmStudio,
    Vllm,
    OpenAiCompatible,
    OpenAi,
    Anthropic,
    Google,
    OpenRouter,
    DeepSeek,
    Custom,
}

impl ProviderKind {
    /// Providers that normally run on the same machine (loopback).
    pub fn is_local_by_default(&self) -> bool {
        matches!(
            self,
            Self::Ollama | Self::LlamaCpp | Self::LmStudio | Self::Vllm
        )
    }

    /// Whether the provider implements the OpenAI chat completions wire format.
    pub fn is_openai_compatible(&self) -> bool {
        matches!(
            self,
            Self::OpenCode
                | Self::OpenCodeZen
                | Self::Ollama
                | Self::LlamaCpp
                | Self::LmStudio
                | Self::Vllm
                | Self::OpenAiCompatible
                | Self::OpenAi
                | Self::Google
                | Self::OpenRouter
                | Self::DeepSeek
                | Self::Custom
        )
    }

    pub fn requires_api_key_by_default(&self) -> bool {
        matches!(
            self,
            Self::OpenAi
                | Self::Anthropic
                | Self::Google
                | Self::OpenRouter
                | Self::DeepSeek
                | Self::OpenCodeZen
        )
    }

    pub fn all() -> &'static [ProviderKind] {
        &[
            Self::OpenCode,
            Self::OpenCodeZen,
            Self::Ollama,
            Self::LlamaCpp,
            Self::LmStudio,
            Self::Vllm,
            Self::OpenAiCompatible,
            Self::OpenAi,
            Self::Anthropic,
            Self::Google,
            Self::OpenRouter,
            Self::DeepSeek,
            Self::Custom,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ModelCapabilities {
    #[serde(default)]
    pub text: bool,
    #[serde(default)]
    pub streaming: bool,
    #[serde(default)]
    pub tool_calling: bool,
    #[serde(default)]
    pub vision: bool,
    #[serde(default)]
    pub audio_input: bool,
    #[serde(default)]
    pub audio_output: bool,
    #[serde(default)]
    pub structured_output: bool,
    #[serde(default)]
    pub reasoning: bool,
}

impl ModelCapabilities {
    pub fn text_only() -> Self {
        Self {
            text: true,
            streaming: true,
            ..Default::default()
        }
    }

    pub fn chat_with_tools() -> Self {
        Self {
            text: true,
            streaming: true,
            tool_calling: true,
            ..Default::default()
        }
    }

    pub fn multimodal_with_tools() -> Self {
        Self {
            vision: true,
            ..Self::chat_with_tools()
        }
    }

    pub fn labels(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self.text {
            out.push("text");
        }
        if self.streaming {
            out.push("streaming");
        }
        if self.tool_calling {
            out.push("tools");
        }
        if self.vision {
            out.push("vision");
        }
        if self.audio_input {
            out.push("audio-in");
        }
        if self.audio_output {
            out.push("audio-out");
        }
        if self.structured_output {
            out.push("structured");
        }
        if self.reasoning {
            out.push("reasoning");
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub reference: ModelRef,
    pub name: String,
    #[serde(default)]
    pub context_window: Option<u32>,
    pub capabilities: ModelCapabilities,
    pub local: bool,
    #[serde(default)]
    pub free: Option<bool>,
    #[serde(default)]
    pub quantization: Option<String>,
    #[serde(default)]
    pub memory_gb: Option<f32>,
    #[serde(default)]
    pub notes: Option<String>,
    /// Source of this entry: "builtin", "discovered" or "user".
    #[serde(default)]
    pub source: Option<String>,
}

/// Configuration for a provider instance. The API key itself is resolved from
/// the environment (or the OS credential store) through api_key_env and is
/// never persisted in logs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderConfig {
    pub id: String,
    pub kind: ProviderKind,
    pub name: String,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub default_models: Vec<String>,
    /// Override loopback detection for custom/local deployments.
    #[serde(default)]
    pub local: Option<bool>,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    /// Whether the user has explicitly authorized sending data to this provider.
    #[serde(default)]
    pub remote_authorized: Option<bool>,
}

fn default_true() -> bool {
    true
}

impl ProviderConfig {
    pub fn is_local(&self) -> bool {
        if let Some(local) = self.local {
            return local;
        }
        if let Some(url) = &self.base_url {
            if let Ok(parsed) = url::Url::parse(url) {
                if let Some(host) = parsed.host_str() {
                    let host = host.to_ascii_lowercase();
                    if host == "localhost"
                        || host == "127.0.0.1"
                        || host == "::1"
                        || host == "[::1]"
                    {
                        return true;
                    }
                }
            }
        }
        self.kind.is_local_by_default()
    }

    pub fn resolved_base_url(&self) -> Option<String> {
        if let Some(url) = &self.base_url {
            return Some(url.trim_end_matches('/').to_string());
        }
        match self.kind {
            ProviderKind::Ollama => Some("http://127.0.0.1:11434/v1".into()),
            ProviderKind::LlamaCpp => Some("http://127.0.0.1:8080/v1".into()),
            ProviderKind::LmStudio => Some("http://127.0.0.1:1234/v1".into()),
            ProviderKind::Vllm => Some("http://127.0.0.1:8000/v1".into()),
            ProviderKind::OpenAi => Some("https://api.openai.com/v1".into()),
            ProviderKind::Anthropic => Some("https://api.anthropic.com".into()),
            ProviderKind::Google => {
                Some("https://generativelanguage.googleapis.com/v1beta/openai".into())
            }
            ProviderKind::OpenRouter => Some("https://openrouter.ai/api/v1".into()),
            ProviderKind::DeepSeek => Some("https://api.deepseek.com/v1".into()),
            ProviderKind::OpenCodeZen => Some("https://opencode.ai/zen/v1".into()),
            // OpenCode V2 is discovered from its service registration or the
            // OPENCODE_SERVER_URL environment variable, not a fixed /v1 URL.
            ProviderKind::OpenCode => None,
            ProviderKind::OpenAiCompatible | ProviderKind::Custom => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderStatus {
    pub id: String,
    pub kind: ProviderKind,
    pub name: String,
    pub enabled: bool,
    pub local: bool,
    pub reachable: Option<bool>,
    pub models_count: usize,
    pub error: Option<String>,
    /// Editable provider configuration (non-secret fields) so the UI can
    /// display and update a provider without wiping its endpoint or key env.
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default)]
    pub remote_authorized: Option<bool>,
    #[serde(default)]
    pub default_models: Vec<String>,
    #[serde(default)]
    pub default_model: Option<String>,
    /// True when an API key is stored inline or the named env var is set.
    #[serde(default)]
    pub has_api_key: bool,
}
