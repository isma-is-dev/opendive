//! The model catalog: vetted built-in entries plus user entries and
//! provider-discovered models merged on top.
//!
//! The built-in catalog lives in `models/registry/builtin.json`
//! (schema: `{ version, providers, models }`). Its claims are deliberately
//! conservative: quantization, memory and context-window figures are null
//! where they depend on the user's runtime, and free-tier entries carry a
//! note that availability may change.

use std::path::Path;

use companion_protocol::{ModelInfo, ModelRef, ProviderConfig, ProviderKind};
use serde::{Deserialize, Serialize};

use crate::error::ProviderError;

/// Current built-in catalog schema version.
pub const BUILTIN_CATALOG_VERSION: u32 = 1;

const BUILTIN_JSON: &str = include_str!("../../../models/registry/builtin.json");

/// One vetted provider preset from the built-in catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderPreset {
    /// Provider instance id used in model references.
    pub id: String,
    /// Wire-format family.
    pub kind: ProviderKind,
    /// Display name.
    pub name: String,
    /// Default endpoint base URL, when the preset has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// Whether this preset normally runs on this machine.
    #[serde(default)]
    pub local: bool,
    /// Whether the preset normally requires an API key.
    #[serde(default)]
    pub requires_api_key: bool,
    /// Honest caveats about the preset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

impl ProviderPreset {
    /// Turn the preset into a ready-to-edit provider configuration.
    ///
    /// The user still supplies credentials (`api_key` / `api_key_env`) and
    /// explicitly authorizes remote use; nothing is authorized here beyond
    /// loopback presets.
    pub fn to_config(&self) -> ProviderConfig {
        ProviderConfig {
            id: self.id.clone(),
            kind: self.kind,
            name: self.name.clone(),
            base_url: self.base_url.clone(),
            api_key_env: None,
            api_key: None,
            enabled: true,
            default_models: Vec::new(),
            local: Some(self.local),
            default_model: None,
            headers: Default::default(),
            remote_authorized: if self.local { Some(true) } else { None },
        }
    }
}

/// The parsed built-in catalog file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuiltinCatalog {
    /// Schema version of the catalog document.
    pub version: u32,
    /// Provider presets.
    #[serde(default)]
    pub providers: Vec<ProviderPreset>,
    /// Built-in model entries.
    #[serde(default)]
    pub models: Vec<ModelInfo>,
}

/// Parse the embedded built-in catalog.
pub fn load_builtin_catalog() -> Result<BuiltinCatalog, ProviderError> {
    let catalog: BuiltinCatalog = serde_json::from_str(BUILTIN_JSON).map_err(|e| {
        ProviderError::InvalidResponse(format!("built-in model catalog is malformed: {e}"))
    })?;
    if catalog.version != BUILTIN_CATALOG_VERSION {
        return Err(ProviderError::InvalidResponse(format!(
            "built-in model catalog version {} is not supported by this build (expected {BUILTIN_CATALOG_VERSION})",
            catalog.version
        )));
    }
    Ok(catalog)
}

/// An ordered, de-duplicated catalog of models.
///
/// Entries are keyed by [`ModelRef`] (`provider/model`); registering or
/// discovering a model whose reference already exists replaces the earlier
/// entry in place, so discovered data overrides built-in data without
/// changing the overall ordering.
#[derive(Debug, Clone, Default)]
pub struct ModelRegistry {
    models: Vec<ModelInfo>,
    presets: Vec<ProviderPreset>,
}

impl ModelRegistry {
    /// An empty registry (no presets, no models).
    pub fn empty() -> Self {
        Self::default()
    }

    /// A registry holding exactly the given models (no presets).
    pub fn new(models: Vec<ModelInfo>) -> Self {
        let mut registry = Self::empty();
        for model in models {
            registry.register(model);
        }
        registry
    }

    /// A registry from a parsed catalog document.
    pub fn from_catalog(catalog: BuiltinCatalog) -> Self {
        let mut registry = Self::empty();
        registry.presets = catalog.providers;
        for model in catalog.models {
            registry.register(model);
        }
        registry
    }

    /// The registry with the built-in catalog.
    pub fn builtin() -> Result<Self, ProviderError> {
        Ok(Self::from_catalog(load_builtin_catalog()?))
    }

    /// Load the built-in catalog, then merge a user models file when given.
    ///
    /// The user file may be a bare JSON array of model entries or an object
    /// with a `models` array (the catalog shape). Entries without a source
    /// are recorded as `user` source. A missing/unreadable file is a Config
    /// error; malformed content is an InvalidResponse error.
    pub fn load(user_models: Option<&Path>) -> Result<Self, ProviderError> {
        let mut registry = Self::builtin()?;
        let Some(path) = user_models else {
            return Ok(registry);
        };
        let text = std::fs::read_to_string(path).map_err(|e| {
            ProviderError::Config(format!(
                "failed to read user models file '{}': {e}",
                path.display()
            ))
        })?;
        let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
            ProviderError::InvalidResponse(format!(
                "user models file '{}' is not valid JSON: {e}",
                path.display()
            ))
        })?;
        let models: Vec<ModelInfo> = if value.is_array() {
            serde_json::from_value(value).map_err(|e| {
                ProviderError::InvalidResponse(format!(
                    "user models file '{}' entries are malformed: {e}",
                    path.display()
                ))
            })?
        } else if let Some(entries) = value.get("models") {
            serde_json::from_value(entries.clone()).map_err(|e| {
                ProviderError::InvalidResponse(format!(
                    "user models file '{}' entries are malformed: {e}",
                    path.display()
                ))
            })?
        } else {
            return Err(ProviderError::InvalidResponse(format!(
                "user models file '{}' must be a JSON array or an object with a \"models\" array",
                path.display()
            )));
        };
        for mut model in models {
            if model.source.is_none() {
                model.source = Some("user".to_string());
            }
            registry.register(model);
        }
        Ok(registry)
    }

    /// All registered models, in registry order.
    pub fn all(&self) -> Vec<ModelInfo> {
        self.models.clone()
    }

    /// Number of registered models.
    pub fn len(&self) -> usize {
        self.models.len()
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    /// Look up one model by reference.
    pub fn get(&self, reference: &ModelRef) -> Option<ModelInfo> {
        self.models
            .iter()
            .find(|m| &m.reference == reference)
            .cloned()
    }

    /// All provider presets known to this registry.
    pub fn presets(&self) -> &[ProviderPreset] {
        &self.presets
    }

    /// Look up a provider preset by id.
    pub fn provider_preset(&self, id: &str) -> Option<&ProviderPreset> {
        self.presets.iter().find(|p| p.id == id)
    }

    /// Insert a model, replacing any existing entry with the same reference.
    pub fn register(&mut self, model: ModelInfo) {
        if let Some(existing) = self
            .models
            .iter_mut()
            .find(|m| m.reference == model.reference)
        {
            *existing = model;
        } else {
            self.models.push(model);
        }
    }

    /// Merge models discovered from a provider.
    ///
    /// The provider id is stamped onto each reference (discovery is *from*
    /// that provider, whatever the entries claim), and a missing source
    /// becomes `discovered`. Existing entries with the same reference are
    /// replaced, so fresh discovery overrides built-in data.
    pub fn merge_discovered(&mut self, provider_id: &str, models: Vec<ModelInfo>) {
        for mut model in models {
            model.reference.provider = provider_id.to_string();
            if model.source.is_none() {
                model.source = Some("discovered".to_string());
            }
            self.register(model);
        }
    }

    /// Filter models by the given hard requirements. All flags are ANDed;
    /// `free_only` requires an explicit `free == Some(true)` (unknown is not
    /// treated as free).
    pub fn filter(
        &self,
        local_only: bool,
        free_only: bool,
        vision: bool,
        tools: bool,
        provider_id: Option<&str>,
    ) -> Vec<ModelInfo> {
        self.models
            .iter()
            .filter(|model| !local_only || model.local)
            .filter(|model| !free_only || model.free == Some(true))
            .filter(|model| !vision || model.capabilities.vision)
            .filter(|model| !tools || model.capabilities.tool_calling)
            .filter(|model| provider_id.is_none_or(|id| model.reference.provider == id))
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use companion_protocol::ModelCapabilities;

    fn model(provider: &str, id: &str) -> ModelInfo {
        ModelInfo {
            reference: ModelRef::new(provider, id),
            name: id.to_string(),
            context_window: None,
            capabilities: ModelCapabilities {
                text: true,
                streaming: true,
                tool_calling: false,
                vision: false,
                audio_input: false,
                audio_output: false,
                structured_output: false,
                reasoning: false,
            },
            local: false,
            free: None,
            quantization: None,
            memory_gb: None,
            notes: None,
            source: None,
        }
    }

    #[test]
    fn builtin_catalog_parses_and_covers_required_presets() {
        let catalog = load_builtin_catalog().unwrap();
        assert_eq!(catalog.version, 1);
        let preset_ids: Vec<&str> = catalog.providers.iter().map(|p| p.id.as_str()).collect();
        for required in [
            "ollama",
            "llama_cpp",
            "lm_studio",
            "vllm",
            "opencode",
            "opencode_zen",
            "openai",
            "anthropic",
            "google",
            "openrouter",
            "deepseek",
            "openai_compatible",
        ] {
            assert!(preset_ids.contains(&required), "missing preset {required}");
        }
        let ollama = catalog.providers.iter().find(|p| p.id == "ollama").unwrap();
        assert_eq!(
            ollama.base_url.as_deref(),
            Some("http://127.0.0.1:11434/v1")
        );
        assert!(ollama.local && !ollama.requires_api_key);
        let anthropic = catalog
            .providers
            .iter()
            .find(|p| p.id == "anthropic")
            .unwrap();
        assert_eq!(anthropic.kind, ProviderKind::Anthropic);
        assert!(anthropic.requires_api_key && !anthropic.local);
        // Every model reference must point at a known preset.
        for entry in &catalog.models {
            assert!(
                preset_ids.contains(&entry.reference.provider.as_str()),
                "unknown provider in {}",
                entry.reference
            );
            assert_eq!(entry.source.as_deref(), Some("builtin"));
            // Honest catalog: no invented quantizations or memory figures.
            assert!(entry.quantization.is_none(), "{}", entry.reference);
            assert!(entry.memory_gb.is_none(), "{}", entry.reference);
        }
    }

    #[test]
    fn builtin_catalog_has_free_opencode_and_local_vision_models() {
        let registry = ModelRegistry::builtin().unwrap();
        for id in [
            "deepseek-v4.1-flash-free",
            "muse-ember-1.1-free",
            "nemotron-3.5-super-vl-free",
            "tidepool-alpha-free",
            "subq-savant-1.4-free",
            "hy4-flash-free",
        ] {
            let reference = ModelRef::new("opencode", id);
            let entry = registry
                .get(&reference)
                .unwrap_or_else(|| panic!("missing {reference}"));
            assert_eq!(entry.free, Some(true), "{reference}");
            assert!(!entry.local, "{reference}");
            assert!(
                entry
                    .notes
                    .as_deref()
                    .unwrap_or_default()
                    .contains("may change"),
                "{reference}"
            );
        }
        let vision_local = registry.filter(true, false, true, false, None);
        assert!(
            !vision_local.is_empty(),
            "expected local vision models in the builtin catalog"
        );
        assert!(vision_local
            .iter()
            .any(|m| m.reference.model.contains("vl")));
        let loaded = ModelRegistry::load(None).unwrap();
        assert_eq!(loaded.len(), registry.len());
    }

    #[test]
    fn register_and_merge_discovered_deduplicate_by_reference() {
        let mut registry = ModelRegistry::new(vec![model("ollama", "llama3.2:3b")]);
        let mut discovered = model("ignored-provider", "llama3.2:3b");
        discovered.name = "fresh name".into();
        registry.merge_discovered("ollama", vec![discovered, model("ollama", "gemma3:4b")]);
        assert_eq!(registry.len(), 2);
        let entry = registry
            .get(&ModelRef::new("ollama", "llama3.2:3b"))
            .unwrap();
        assert_eq!(
            entry.name, "fresh name",
            "discovered entry must override the builtin one"
        );
        assert_eq!(
            registry
                .get(&ModelRef::new("ollama", "gemma3:4b"))
                .unwrap()
                .source
                .as_deref(),
            Some("discovered")
        );
        // register() replaces in place too.
        let mut renamed = model("ollama", "gemma3:4b");
        renamed.name = "renamed".into();
        registry.register(renamed);
        assert_eq!(registry.len(), 2);
        assert_eq!(registry.all()[1].name, "renamed");
    }

    #[test]
    fn filter_combines_flags() {
        let mut local_vision = model("ollama", "qwen-vl");
        local_vision.local = true;
        local_vision.free = Some(true);
        local_vision.capabilities.vision = true;
        local_vision.capabilities.tool_calling = true;
        let mut remote_free = model("openrouter", "some:free");
        remote_free.free = Some(true);
        let remote_paid = model("openai", "gpt-paid");
        let registry = ModelRegistry::new(vec![local_vision, remote_free, remote_paid]);
        assert_eq!(registry.filter(true, false, false, false, None).len(), 1);
        assert_eq!(registry.filter(false, true, false, false, None).len(), 2);
        assert_eq!(registry.filter(false, false, true, true, None).len(), 1);
        let only_openai = registry.filter(false, false, false, false, Some("openai"));
        assert_eq!(only_openai.len(), 1);
        assert_eq!(only_openai[0].reference.model, "gpt-paid");
        assert!(registry
            .filter(true, true, false, false, Some("openai"))
            .is_empty());
    }

    #[test]
    fn load_merges_user_file_array_and_object_forms() {
        let mut user_model = model("ollama", "user-model:1b");
        user_model.source = None;
        let dir = tempfile::tempdir().unwrap();
        let array_path = dir.path().join("models.json");
        std::fs::write(
            &array_path,
            serde_json::to_string(&[user_model.clone()]).unwrap(),
        )
        .unwrap();
        let registry = ModelRegistry::load(Some(&array_path)).unwrap();
        let entry = registry.get(&user_model.reference).unwrap();
        assert_eq!(entry.source.as_deref(), Some("user"));
        assert!(
            registry
                .get(&ModelRef::new("ollama", "llama3.2:3b"))
                .is_some(),
            "builtin entries must survive the merge"
        );

        let object_path = dir.path().join("catalog.json");
        std::fs::write(
            &object_path,
            serde_json::json!({ "version": 1, "providers": [], "models": [user_model] })
                .to_string(),
        )
        .unwrap();
        let registry = ModelRegistry::load(Some(&object_path)).unwrap();
        assert!(registry
            .get(&ModelRef::new("ollama", "user-model:1b"))
            .is_some());

        let missing = ModelRegistry::load(Some(&dir.path().join("absent.json")));
        assert!(
            matches!(missing, Err(ProviderError::Config(_))),
            "{missing:?}"
        );

        let bad_path = dir.path().join("bad.json");
        std::fs::write(&bad_path, "{ not json").unwrap();
        assert!(matches!(
            ModelRegistry::load(Some(&bad_path)),
            Err(ProviderError::InvalidResponse(_))
        ));
    }

    #[test]
    fn preset_to_config_is_sane() {
        let registry = ModelRegistry::builtin().unwrap();
        let ollama = registry.provider_preset("ollama").unwrap().to_config();
        assert!(ollama.enabled && ollama.is_local());
        assert_eq!(
            ollama.resolved_base_url().as_deref(),
            Some("http://127.0.0.1:11434/v1")
        );
        let anthropic = registry.provider_preset("anthropic").unwrap().to_config();
        assert!(!anthropic.is_local());
        assert_eq!(anthropic.remote_authorized, None);
    }
}
