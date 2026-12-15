//! Shared HTTP plumbing for the real providers: policy gate, auth headers,
//! status mapping and model heuristics. Keys are handled here and nowhere
//! else; nothing in this module logs them.

use companion_protocol::{ModelCapabilities, ModelInfo, ModelRef, ProviderConfig};

use crate::error::ProviderError;
use crate::types::NetworkPolicy;

/// Resolve the API key for a provider: explicit config value first, then the
/// environment variable named by `api_key_env`. Empty values count as absent.
pub(crate) fn resolved_api_key(config: &ProviderConfig) -> Option<String> {
    if let Some(key) = config.api_key.as_ref().filter(|k| !k.trim().is_empty()) {
        return Some(key.clone());
    }
    config
        .api_key_env
        .as_ref()
        .and_then(|name| std::env::var(name).ok())
        .filter(|k| !k.trim().is_empty())
}

/// Truncate text to at most `max_chars` characters, adding an ellipsis marker.
pub(crate) fn truncate_str(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push_str("...(truncated)");
    out
}

/// Map a non-success HTTP status (and a snippet of its body) to an error.
pub(crate) fn map_status(status: u16, body: &str) -> ProviderError {
    let snippet = truncate_str(body.trim(), 300);
    let detail = if snippet.is_empty() {
        format!("provider returned HTTP {status}")
    } else {
        format!("provider returned HTTP {status}: {snippet}")
    };
    match status {
        401 | 403 => ProviderError::Unauthorized(detail),
        404 => ProviderError::NotFound(detail),
        _ => ProviderError::Http(detail),
    }
}

/// Build the shared HTTP client: 10s connect timeout, no total timeout here
/// (per-request timeouts are applied where the operation needs one).
pub(crate) fn build_client() -> Result<reqwest::Client, ProviderError> {
    reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(10))
        .build()
        .map_err(|e| ProviderError::Config(format!("failed to build HTTP client: {e}")))
}

/// How the API key is presented to a provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuthStyle {
    /// `Authorization: Bearer <key>` (OpenAI-compatible endpoints).
    Bearer,
    /// `x-api-key: <key>` (Anthropic Messages API).
    AnthropicKey,
}

/// Apply configured custom headers plus the auth header to a request.
///
/// Custom headers named like the auth header are skipped so the resolved
/// key always wins and never gets duplicated.
pub(crate) fn apply_headers(
    mut builder: reqwest::RequestBuilder,
    config: &ProviderConfig,
    api_key: Option<&str>,
    style: AuthStyle,
) -> reqwest::RequestBuilder {
    use reqwest::header::{HeaderName, HeaderValue};

    let auth_header_name = match style {
        AuthStyle::Bearer => "authorization",
        AuthStyle::AnthropicKey => "x-api-key",
    };
    for (name, value) in &config.headers {
        if name.eq_ignore_ascii_case(auth_header_name) {
            continue;
        }
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            builder = builder.header(name, value);
        }
    }
    if let Some(key) = api_key {
        let header_value = match style {
            AuthStyle::Bearer => HeaderValue::from_str(&format!("Bearer {key}")),
            AuthStyle::AnthropicKey => HeaderValue::from_str(key),
        };
        if let Ok(value) = header_value {
            let name = match style {
                AuthStyle::Bearer => reqwest::header::AUTHORIZATION,
                AuthStyle::AnthropicKey => HeaderName::from_static("x-api-key"),
            };
            builder = builder.header(name, value);
        }
    }
    builder
}

/// Heuristic vision support from a model id: ids mentioning a vision family.
pub(crate) fn vision_heuristic(model_id: &str) -> bool {
    let id = model_id.to_ascii_lowercase();
    ["vl", "vision", "gpt-4o", "gpt-6", "gemini", "claude"]
        .iter()
        .any(|t| id.contains(t))
}

/// Heuristic free-tier marker from a model id (`:free` suffix or `-free` suffix).
pub(crate) fn free_heuristic(model_id: &str) -> bool {
    model_id.contains(":free") || model_id.ends_with("-free")
}

/// Ids that are clearly not chat models, so tool calling is not claimed.
fn looks_non_chat(model_id: &str) -> bool {
    let id = model_id.to_ascii_lowercase();
    ["embed", "rerank", "whisper", "moderation"]
        .iter()
        .any(|t| id.contains(t))
}

/// Build the ModelInfo for one entry of an OpenAI-compatible `/models`
/// listing. Capabilities are heuristics from the id, not verified facts;
/// the registry records them with `discovered` source.
pub(crate) fn discovered_model(
    provider_id: &str,
    model_id: &str,
    local: bool,
    context_window: Option<u32>,
) -> ModelInfo {
    let non_chat = looks_non_chat(model_id);
    ModelInfo {
        reference: ModelRef::new(provider_id.to_string(), model_id.to_string()),
        name: model_id.to_string(),
        context_window,
        capabilities: ModelCapabilities {
            text: !non_chat,
            streaming: true,
            tool_calling: !non_chat,
            vision: vision_heuristic(model_id),
            audio_input: false,
            audio_output: false,
            structured_output: false,
            reasoning: false,
        },
        local,
        free: if free_heuristic(model_id) {
            Some(true)
        } else {
            None
        },
        quantization: None,
        memory_gb: None,
        notes: Some(
            "Discovered via GET /models; capabilities are id-based heuristics, not verified."
                .to_string(),
        ),
        source: Some("discovered".to_string()),
    }
}

/// Parse a context-window hint from a `/models` entry, when the server sends one.
pub(crate) fn context_window_hint(entry: &serde_json::Value) -> Option<u32> {
    [
        "context_length",
        "max_model_len",
        "context_window",
        "max_tokens",
    ]
    .iter()
    .find_map(|field| entry.get(*field).and_then(serde_json::Value::as_u64))
    .and_then(|n| u32::try_from(n).ok())
    .filter(|n| *n > 0)
}

/// Enforce the network policy for `url` before any byte is sent.
pub(crate) fn check_policy(policy: NetworkPolicy, url: &str) -> Result<(), ProviderError> {
    policy.check_url(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_mapping() {
        assert!(matches!(
            map_status(401, "bad key"),
            ProviderError::Unauthorized(_)
        ));
        assert!(matches!(
            map_status(403, ""),
            ProviderError::Unauthorized(_)
        ));
        assert!(matches!(
            map_status(404, "nope"),
            ProviderError::NotFound(_)
        ));
        assert!(matches!(map_status(500, "boom"), ProviderError::Http(_)));
        let long = "x".repeat(5000);
        match map_status(500, &long) {
            ProviderError::Http(msg) => assert!(msg.chars().count() < 400, "{}", msg.len()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn key_resolution_prefers_config_then_env() {
        let mut config = ProviderConfig {
            id: "t".into(),
            kind: companion_protocol::ProviderKind::OpenAi,
            name: "t".into(),
            base_url: None,
            api_key_env: None,
            api_key: Some("explicit".into()),
            enabled: true,
            default_models: Vec::new(),
            local: None,
            default_model: None,
            headers: Default::default(),
            remote_authorized: None,
        };
        assert_eq!(resolved_api_key(&config).as_deref(), Some("explicit"));
        config.api_key = None;
        assert_eq!(resolved_api_key(&config), None);
        let env_name = "COMPANION_MODELS_TEST_KEY_RESOLUTION";
        std::env::set_var(env_name, "from-env");
        config.api_key_env = Some(env_name.to_string());
        assert_eq!(resolved_api_key(&config).as_deref(), Some("from-env"));
        std::env::remove_var(env_name);
        config.api_key = Some("   ".into());
        // whitespace-only counts as absent; env was removed above.
        assert_eq!(resolved_api_key(&config), None);
    }

    #[test]
    fn heuristics() {
        assert!(vision_heuristic("qwen2.5-vl:7b"));
        assert!(vision_heuristic("gpt-4o-mini"));
        assert!(vision_heuristic("claude-sonnet-4"));
        assert!(!vision_heuristic("llama3.2:3b"));
        assert!(free_heuristic("model:free"));
        assert!(free_heuristic("hy4-flash-free"));
        assert!(!free_heuristic("gpt-4o"));
    }
}
