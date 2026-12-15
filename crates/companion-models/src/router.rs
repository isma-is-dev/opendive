//! Execution-profile-aware model routing.
//!
//! The router is a pure function of (registry snapshot, provider sets,
//! profile, requirements): deterministic, no I/O. The same inputs always
//! pick the same model, which keeps privacy behaviour auditable.
//!
//! Provider-set semantics:
//! - An empty `enabled_providers` set means "no restriction".
//! - An empty `authorized_remote` set means "no pre-authorization
//!   information": profiles that may use remote models may pick one, and
//!   the decision flags `requires_remote_consent` so the caller can ask.
//!   A non-empty set restricts remote picks (PrivateCloud/Hybrid) to
//!   those providers.
//! - A model counts as local when `ModelInfo.local` is set or its provider
//!   is in `local_providers` (custom loopback deployments).

use std::collections::HashSet;
use std::sync::{Arc, RwLock};

use companion_protocol::{ExecutionProfile, ModelInfo, ProviderConfig, ProviderKind};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::anthropic::AnthropicProvider;
use crate::error::ProviderError;
use crate::openai::OpenAiCompatibleProvider;
use crate::provider::ModelProvider;
use crate::registry::ModelRegistry;
use crate::scripted::FailingProvider;
use crate::types::NetworkPolicy as Policy;

/// What a task needs from a model, beyond plain text chat.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRequirements {
    /// The model must support tool calls.
    #[serde(default)]
    pub needs_tools: bool,
    /// The model must accept image input.
    #[serde(default)]
    pub needs_vision: bool,
    /// The model must accept audio input.
    #[serde(default)]
    pub needs_audio_input: bool,
    /// The model must support structured output.
    #[serde(default)]
    pub needs_structured_output: bool,
    /// Prefer a local model when one satisfies the requirements.
    #[serde(default)]
    pub prefer_local: bool,
    /// Restrict routing to this provider id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
}

/// The router's answer: one concrete model, why, and whether using it
/// needs the user's remote-data consent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingDecision {
    /// The chosen model.
    pub model: ModelInfo,
    /// Human-readable justification (profile + decisive properties).
    pub reason: String,
    /// True when the chosen model is not local: sending data to it needs
    /// explicit user consent.
    pub requires_remote_consent: bool,
}

/// Why routing failed. `NoModelAvailable` means the registry/profile gate
/// left nothing; `CapabilityUnavailable` means models exist but none of
/// them can do what the task requires.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RoutingError {
    #[error("no model available: {0}")]
    NoModelAvailable(String),
    #[error("capability unavailable: {0}")]
    CapabilityUnavailable(String),
}

/// Deterministic router over a registry snapshot plus provider sets.
pub struct ModelRouter {
    registry: Arc<RwLock<ModelRegistry>>,
    local_providers: HashSet<String>,
    enabled_providers: HashSet<String>,
    authorized_remote: HashSet<String>,
}

impl ModelRouter {
    /// Router over an owned registry snapshot.
    pub fn new(
        registry: ModelRegistry,
        local_providers: HashSet<String>,
        enabled_providers: HashSet<String>,
        authorized_remote: HashSet<String>,
    ) -> Self {
        Self {
            registry: Arc::new(RwLock::new(registry)),
            local_providers,
            enabled_providers,
            authorized_remote,
        }
    }

    /// Router over a shared registry (mutations such as
    /// `merge_discovered` become visible to later routing decisions).
    pub fn from_shared(
        registry: Arc<RwLock<ModelRegistry>>,
        local_providers: HashSet<String>,
        enabled_providers: HashSet<String>,
        authorized_remote: HashSet<String>,
    ) -> Self {
        Self {
            registry,
            local_providers,
            enabled_providers,
            authorized_remote,
        }
    }

    /// Pick the best model for `profile` + `requirements`.
    pub fn route(
        &self,
        profile: ExecutionProfile,
        requirements: &TaskRequirements,
    ) -> Result<RoutingDecision, RoutingError> {
        let ranked = self.ranked(profile, requirements)?;
        let model = ranked
            .into_iter()
            .next()
            .expect("ranked() returns Err instead of an empty list");
        let local = self.effective_local(&model);
        let reason = self.reason_for(profile, requirements, &model, local);
        Ok(RoutingDecision {
            model,
            reason,
            requires_remote_consent: !local,
        })
    }

    /// All currently eligible models for `profile` + `requirements`, best
    /// first. Empty when routing would fail (the error detail of `route`
    /// is intentionally not duplicated here).
    pub fn candidates(
        &self,
        profile: ExecutionProfile,
        requirements: &TaskRequirements,
    ) -> Vec<ModelInfo> {
        self.ranked(profile, requirements).unwrap_or_default()
    }

    fn effective_local(&self, model: &ModelInfo) -> bool {
        model.local || self.local_providers.contains(&model.reference.provider)
    }

    fn enabled(&self, model: &ModelInfo) -> bool {
        self.enabled_providers.is_empty()
            || self.enabled_providers.contains(&model.reference.provider)
    }

    fn remote_allowed_here(&self, model: &ModelInfo) -> bool {
        self.authorized_remote.is_empty()
            || self.authorized_remote.contains(&model.reference.provider)
    }

    fn satisfies(&self, model: &ModelInfo, requirements: &TaskRequirements) -> bool {
        let caps = &model.capabilities;
        caps.text
            && (!requirements.needs_tools || caps.tool_calling)
            && (!requirements.needs_vision || caps.vision)
            && (!requirements.needs_audio_input || caps.audio_input)
            && (!requirements.needs_structured_output || caps.structured_output)
    }

    fn profile_allows(&self, profile: ExecutionProfile, model: &ModelInfo) -> bool {
        let local = self.effective_local(model);
        match profile {
            // Hard rule: offline never returns a remote model.
            ExecutionProfile::Offline => local,
            // Free: local, or an explicitly free remote model.
            ExecutionProfile::Free => local || model.free == Some(true),
            // PrivateCloud: any enabled provider (remote allowed for
            // authorized providers when an authorization set is in force).
            ExecutionProfile::PrivateCloud => local || self.remote_allowed_here(model),
            // Hybrid: local preferred, remote fallback allowed.
            ExecutionProfile::Hybrid => local || self.remote_allowed_here(model),
        }
    }

    fn ranked(
        &self,
        profile: ExecutionProfile,
        requirements: &TaskRequirements,
    ) -> Result<Vec<ModelInfo>, RoutingError> {
        let pool = self
            .registry
            .read()
            .map_err(|_| {
                RoutingError::NoModelAvailable("model registry lock poisoned".to_string())
            })?
            .all();

        let provider_filtered: Vec<ModelInfo> = pool
            .iter()
            .filter(|model| {
                requirements
                    .provider_id
                    .as_deref()
                    .is_none_or(|id| model.reference.provider == id)
            })
            .filter(|model| self.enabled(model))
            .cloned()
            .collect();

        let capable: Vec<ModelInfo> = provider_filtered
            .iter()
            .filter(|model| self.satisfies(model, requirements))
            .cloned()
            .collect();

        if capable.is_empty() {
            return Err(self.capability_error(&pool, &provider_filtered, requirements));
        }

        let mut gated: Vec<ModelInfo> = capable
            .into_iter()
            .filter(|model| self.profile_allows(profile, model))
            .collect();
        if gated.is_empty() {
            return Err(RoutingError::NoModelAvailable(
                self.profile_block_reason(profile, requirements),
            ));
        }

        // Deterministic rank: local before remote (except PrivateCloud,
        // where local is still preferred but not decisive over free), then
        // explicitly-free before unknown/paid, then registry order.
        let rank_of = |model: &ModelInfo| -> (u8, u8) {
            let local_rank = if self.effective_local(model) { 0 } else { 1 };
            let free_rank = if model.free == Some(true) { 0 } else { 1 };
            (local_rank, free_rank)
        };
        let mut indexed: Vec<(usize, ModelInfo)> = gated.drain(..).enumerate().collect();
        indexed.sort_by_key(|(position, model)| {
            let (local_rank, free_rank) = rank_of(model);
            // `prefer_local` is already the default ordering everywhere
            // local models are allowed; keeping it explicit documents that
            // the flag never *demotes* a local model.
            let _ = requirements.prefer_local;
            (local_rank, free_rank, *position)
        });
        Ok(indexed.into_iter().map(|(_, model)| model).collect())
    }

    fn capability_error(
        &self,
        pool: &[ModelInfo],
        provider_filtered: &[ModelInfo],
        requirements: &TaskRequirements,
    ) -> RoutingError {
        if pool.is_empty() {
            return RoutingError::NoModelAvailable("the model registry is empty".to_string());
        }
        if provider_filtered.is_empty() {
            return match &requirements.provider_id {
                Some(id) => RoutingError::NoModelAvailable(format!(
                    "no enabled models are registered for provider '{id}'"
                )),
                None => {
                    RoutingError::NoModelAvailable("no enabled models are registered".to_string())
                }
            };
        }
        let mut missing: Vec<&str> = vec!["text"];
        if requirements.needs_tools {
            missing.push("tool calling");
        }
        if requirements.needs_vision {
            missing.push("vision");
        }
        if requirements.needs_audio_input {
            missing.push("audio input");
        }
        if requirements.needs_structured_output {
            missing.push("structured output");
        }
        RoutingError::CapabilityUnavailable(format!(
            "no enabled model satisfies the required capabilities ({}); {} candidate(s) lack at least one",
            missing.join(", "),
            provider_filtered.len()
        ))
    }

    fn profile_block_reason(
        &self,
        profile: ExecutionProfile,
        requirements: &TaskRequirements,
    ) -> String {
        let wanted = requirements
            .provider_id
            .as_deref()
            .map(|id| format!(" from provider '{id}'"))
            .unwrap_or_default();
        match profile {
            ExecutionProfile::Offline => format!(
                "Offline profile only allows local models, but no local model{wanted} satisfies the requirements"
            ),
            ExecutionProfile::Free => format!(
                "Free profile only allows local models or models explicitly marked free, but none{wanted} satisfies the requirements"
            ),
            ExecutionProfile::PrivateCloud => format!(
                "PrivateCloud profile has no authorized enabled model{wanted} satisfying the requirements"
            ),
            ExecutionProfile::Hybrid => format!(
                "Hybrid profile has no authorized model{wanted} satisfying the requirements"
            ),
        }
    }

    fn reason_for(
        &self,
        profile: ExecutionProfile,
        requirements: &TaskRequirements,
        model: &ModelInfo,
        local: bool,
    ) -> String {
        let mut needs: Vec<&str> = Vec::new();
        if requirements.needs_tools {
            needs.push("tools");
        }
        if requirements.needs_vision {
            needs.push("vision");
        }
        if requirements.needs_audio_input {
            needs.push("audio input");
        }
        if requirements.needs_structured_output {
            needs.push("structured output");
        }
        let need_text = if needs.is_empty() {
            "text".to_string()
        } else {
            needs.join(" + ")
        };
        let locality = if local {
            "local"
        } else if model.free == Some(true) {
            "remote, explicitly free"
        } else {
            "remote"
        };
        format!(
            "{profile} profile: '{}' is the best-ranked {} model satisfying {need_text} requirements",
            model.reference,
            locality,
            profile = profile.label()
        )
    }
}

/// Build providers from configurations under one network policy.
///
/// Returns one `(provider_id, provider, error)` triple per configuration in
/// order: `error` is `None` on success. A broken configuration (disabled,
/// missing base URL or API key, unsupported kind) yields a
/// `FailingProvider` placeholder carrying the Config/Unsupported error, so
/// callers can surface *why* a provider is unusable instead of silently
/// losing it from their lists.
pub fn build_providers(
    configs: &[ProviderConfig],
    policy: Policy,
) -> Vec<(String, Arc<dyn ModelProvider>, Option<String>)> {
    let mut out: Vec<(String, Arc<dyn ModelProvider>, Option<String>)> =
        Vec::with_capacity(configs.len());
    for config in configs {
        let id = config.id.clone();
        if !config.enabled {
            let error = ProviderError::Config(format!("provider '{id}' is disabled"));
            out.push((
                id.clone(),
                Arc::new(FailingProvider::new(id, error.clone())),
                Some(error.to_string()),
            ));
            continue;
        }
        let built: Result<Arc<dyn ModelProvider>, ProviderError> = match config.kind {
            ProviderKind::Anthropic => AnthropicProvider::new(config.clone(), policy)
                .map(|provider| Arc::new(provider) as Arc<dyn ModelProvider>),
            kind if kind.is_openai_compatible() => {
                OpenAiCompatibleProvider::new(config.clone(), policy)
                    .map(|provider| Arc::new(provider) as Arc<dyn ModelProvider>)
            }
            kind => Err(ProviderError::Unsupported(format!(
                "provider kind {kind:?} has no inference implementation in this build"
            ))),
        };
        match built {
            Ok(provider) => out.push((id, provider, None)),
            Err(error) => {
                let message = error.to_string();
                out.push((
                    id.clone(),
                    Arc::new(FailingProvider::new(id, error)),
                    Some(message),
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use companion_protocol::{ModelCapabilities, ModelRef};

    fn caps(text: bool, tools: bool, vision: bool) -> ModelCapabilities {
        ModelCapabilities {
            text,
            streaming: true,
            tool_calling: tools,
            vision,
            audio_input: false,
            audio_output: false,
            structured_output: false,
            reasoning: false,
        }
    }

    fn model(
        provider: &str,
        id: &str,
        local: bool,
        free: Option<bool>,
        capabilities: ModelCapabilities,
    ) -> ModelInfo {
        ModelInfo {
            reference: ModelRef::new(provider, id),
            name: id.to_string(),
            context_window: None,
            capabilities,
            local,
            free,
            quantization: None,
            memory_gb: None,
            notes: None,
            source: Some("builtin".into()),
        }
    }

    fn sample_registry() -> ModelRegistry {
        ModelRegistry::new(vec![
            model(
                "ollama",
                "vision-local",
                true,
                Some(true),
                caps(true, true, true),
            ),
            model(
                "ollama",
                "text-local",
                true,
                Some(true),
                caps(true, true, false),
            ),
            model(
                "openrouter",
                "vision-free",
                false,
                Some(true),
                caps(true, true, true),
            ),
            model("openai", "paid-vision", false, None, caps(true, true, true)),
            model("openai", "paid-text", false, None, caps(true, true, false)),
        ])
    }

    fn sets() -> (HashSet<String>, HashSet<String>, HashSet<String>) {
        (
            HashSet::from(["ollama".to_string()]),
            HashSet::from(["ollama".into(), "openrouter".into(), "openai".into()]),
            HashSet::new(),
        )
    }

    fn make_router(registry: ModelRegistry) -> ModelRouter {
        let (local, enabled, authorized) = sets();
        ModelRouter::new(registry, local, enabled, authorized)
    }

    #[test]
    fn offline_never_returns_remote() {
        let router = make_router(sample_registry());
        let decision = router
            .route(
                ExecutionProfile::Offline,
                &TaskRequirements {
                    needs_vision: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(decision.model.reference.to_string(), "ollama/vision-local");
        assert!(!decision.requires_remote_consent);
        assert!(decision.reason.contains("Offline"), "{}", decision.reason);

        let err = router
            .route(
                ExecutionProfile::Offline,
                &TaskRequirements {
                    provider_id: Some("openai".into()),
                    needs_vision: true,
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(matches!(err, RoutingError::NoModelAvailable(_)), "{err:?}");
        assert!(err.to_string().contains("Offline"), "{err}");
    }

    #[test]
    fn free_prefers_local_then_explicitly_free_remote() {
        let router = make_router(sample_registry());
        let decision = router
            .route(
                ExecutionProfile::Free,
                &TaskRequirements {
                    needs_vision: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            decision.model.reference.provider, "ollama",
            "local vision model must win under Free"
        );

        // Without the local model, the explicitly free remote one wins and
        // the paid one is never chosen under Free.
        let remote_only = ModelRegistry::new(vec![
            model("openai", "paid-vision", false, None, caps(true, true, true)),
            model(
                "openrouter",
                "vision-free",
                false,
                Some(true),
                caps(true, true, true),
            ),
        ]);
        let router = make_router(remote_only);
        let decision = router
            .route(
                ExecutionProfile::Free,
                &TaskRequirements {
                    needs_vision: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            decision.model.reference.to_string(),
            "openrouter/vision-free"
        );
        assert!(decision.requires_remote_consent);

        let paid_only = ModelRegistry::new(vec![model(
            "openai",
            "paid-vision",
            false,
            None,
            caps(true, true, true),
        )]);
        let err = make_router(paid_only)
            .route(ExecutionProfile::Free, &TaskRequirements::default())
            .unwrap_err();
        assert!(matches!(err, RoutingError::NoModelAvailable(_)), "{err:?}");
    }

    #[test]
    fn private_cloud_allows_enabled_remote_and_flags_consent() {
        let router = make_router(sample_registry());
        let decision = router
            .route(
                ExecutionProfile::PrivateCloud,
                &TaskRequirements {
                    provider_id: Some("openai".into()),
                    needs_vision: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(decision.model.reference.to_string(), "openai/paid-vision");
        assert!(decision.requires_remote_consent);

        // Disabled providers are invisible even in PrivateCloud.
        let (local, mut enabled, authorized) = sets();
        enabled.remove("openai");
        let router = ModelRouter::new(sample_registry(), local, enabled, authorized);
        let err = router
            .route(
                ExecutionProfile::PrivateCloud,
                &TaskRequirements {
                    provider_id: Some("openai".into()),
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(matches!(err, RoutingError::NoModelAvailable(_)), "{err:?}");
    }

    #[test]
    fn hybrid_prefers_local_and_falls_back_to_remote() {
        let router = make_router(sample_registry());
        let decision = router
            .route(
                ExecutionProfile::Hybrid,
                &TaskRequirements {
                    needs_tools: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(decision.model.local, "Hybrid must prefer the local model");
        assert!(!decision.requires_remote_consent);

        // provider_id forces the remote fallback path.
        let decision = router
            .route(
                ExecutionProfile::Hybrid,
                &TaskRequirements {
                    provider_id: Some("openrouter".into()),
                    needs_vision: true,
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            decision.model.reference.to_string(),
            "openrouter/vision-free"
        );
        assert!(decision.requires_remote_consent);
    }

    #[test]
    fn capability_and_empty_errors_are_distinct() {
        let router = make_router(sample_registry());
        let err = router
            .route(
                ExecutionProfile::Hybrid,
                &TaskRequirements {
                    needs_audio_input: true,
                    ..Default::default()
                },
            )
            .unwrap_err();
        assert!(
            matches!(err, RoutingError::CapabilityUnavailable(_)),
            "{err:?}"
        );
        assert!(err.to_string().contains("audio input"), "{err}");

        let empty = make_router(ModelRegistry::empty());
        let err = empty
            .route(ExecutionProfile::Offline, &TaskRequirements::default())
            .unwrap_err();
        assert!(matches!(err, RoutingError::NoModelAvailable(_)), "{err:?}");
        assert!(empty
            .candidates(ExecutionProfile::Hybrid, &TaskRequirements::default())
            .is_empty());
    }

    #[test]
    fn candidates_are_ranked_local_first() {
        let router = make_router(sample_registry());
        let candidates = router.candidates(
            ExecutionProfile::Hybrid,
            &TaskRequirements {
                needs_vision: true,
                ..Default::default()
            },
        );
        let refs: Vec<String> = candidates.iter().map(|m| m.reference.to_string()).collect();
        assert_eq!(refs[0], "ollama/vision-local");
        assert!(refs.contains(&"openrouter/vision-free".to_string()));
        assert!(refs.contains(&"openai/paid-vision".to_string()));
        // Free remote ranks ahead of paid remote.
        let free_pos = refs
            .iter()
            .position(|r| r == "openrouter/vision-free")
            .unwrap();
        let paid_pos = refs.iter().position(|r| r == "openai/paid-vision").unwrap();
        assert!(free_pos < paid_pos, "{refs:?}");
    }

    #[tokio::test]
    async fn build_providers_reports_broken_configs() {
        let local_config = ProviderConfig {
            id: "ollama".into(),
            kind: ProviderKind::Ollama,
            name: "Ollama".into(),
            base_url: Some("http://127.0.0.1:11434/v1".into()),
            api_key_env: None,
            api_key: None,
            enabled: true,
            default_models: Vec::new(),
            local: None,
            default_model: None,
            headers: Default::default(),
            remote_authorized: None,
        };
        let broken_config = ProviderConfig {
            id: "openai".into(),
            kind: ProviderKind::OpenAi,
            name: "OpenAI".into(),
            base_url: None,
            api_key_env: Some("COMPANION_MODELS_TEST_DEFINITELY_UNSET_KEY".into()),
            api_key: None,
            enabled: true,
            default_models: Vec::new(),
            local: None,
            default_model: None,
            headers: Default::default(),
            remote_authorized: None,
        };
        std::env::remove_var("COMPANION_MODELS_TEST_DEFINITELY_UNSET_KEY");
        let anthropic_config = ProviderConfig {
            id: "anthropic".into(),
            kind: ProviderKind::Anthropic,
            name: "Anthropic".into(),
            base_url: None,
            api_key_env: None,
            api_key: Some("test-key".into()),
            enabled: true,
            default_models: vec!["claude-test".into()],
            local: None,
            default_model: None,
            headers: Default::default(),
            remote_authorized: None,
        };
        let built = build_providers(
            &[local_config, broken_config, anthropic_config],
            Policy::AllowAll,
        );
        assert_eq!(built.len(), 3);
        assert!(
            built[0].2.is_none() && built[0].1.local() && built[0].1.kind() == ProviderKind::Ollama
        );
        assert!(
            built[1]
                .2
                .as_deref()
                .unwrap_or_default()
                .contains("API key"),
            "{:?}",
            built[1].2
        );
        assert!(matches!(
            built[1].1.health().await,
            Err(ProviderError::Config(_))
        ));
        assert!(built[2].2.is_none() && built[2].1.kind() == ProviderKind::Anthropic);
        let declared = built[2].1.list_models().await.unwrap();
        assert_eq!(declared[0].reference.model, "claude-test");
    }
}
