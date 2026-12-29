use std::path::{Path, PathBuf};

use companion_models::ModelRegistry;
use companion_protocol::{ExecutionProfile, ProviderConfig, ProviderKind, VoiceMode};
use companion_security::PolicyConfig;
use serde::{Deserialize, Serialize};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_HOTKEY: &str = "Alt+Space";

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CursorSpeed {
    Fast,
    #[default]
    Balanced,
    Deliberate,
}

impl CursorSpeed {
    pub(crate) fn pacing_ms(self, balanced_ms: u64) -> u64 {
        match self {
            Self::Fast => 40,
            Self::Balanced => balanced_ms,
            Self::Deliberate => 400,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExecutionSettings {
    pub profile: ExecutionProfile,
    pub default_model: Option<String>,
    pub hotkey: String,
    pub theme: String,
    pub language: String,
    pub reduce_motion: bool,
    pub cursor_speed: CursorSpeed,
    pub yield_on_pointer_movement: bool,
    pub text_scale: f32,
    pub ephemeral_by_default: bool,
    pub memory_enabled: bool,
    pub autostart: bool,
    pub onboarding_done: bool,
}

impl Default for ExecutionSettings {
    fn default() -> Self {
        Self {
            profile: ExecutionProfile::Free,
            default_model: None,
            hotkey: DEFAULT_HOTKEY.to_string(),
            theme: "system".into(),
            language: "en".into(),
            reduce_motion: false,
            cursor_speed: CursorSpeed::default(),
            yield_on_pointer_movement: false,
            text_scale: 1.0,
            ephemeral_by_default: false,
            memory_enabled: false,
            autostart: false,
            onboarding_done: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VoiceSettings {
    pub mode: VoiceMode,
    pub language: String,
    pub wake_word_enabled: bool,
    /// "none" | "openai_compatible" | "whisper_cli" | "hex" | "echo_local"
    pub asr_engine: String,
    pub asr_base_url: Option<String>,
    pub asr_model: Option<String>,
    pub asr_api_key_env: Option<String>,
    pub whisper_binary: Option<String>,
    pub whisper_model_path: Option<String>,
    /// "none" | "windows_sapi" | "openai_compatible" | "say" | "espeak" | "piper" | "echo_local"
    pub tts_engine: String,
    pub tts_base_url: Option<String>,
    pub tts_model: Option<String>,
    pub tts_voice: Option<String>,
    pub tts_api_key_env: Option<String>,
    pub speech_rate: f32,
    pub microphone: Option<String>,
    pub speak_responses: bool,
    pub partial_interval_ms: u64,
    pub end_silence_ms: u32,
}

fn default_tts_engine() -> String {
    if cfg!(windows) {
        "windows_sapi".into()
    } else if cfg!(target_os = "macos") {
        "say".into()
    } else {
        "espeak".into()
    }
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            mode: VoiceMode::PushToTalk,
            language: "en-US".into(),
            wake_word_enabled: false,
            asr_engine: "none".into(),
            asr_base_url: None,
            asr_model: None,
            asr_api_key_env: None,
            whisper_binary: Some("whisper-cli".into()),
            whisper_model_path: None,
            tts_engine: default_tts_engine(),
            tts_base_url: None,
            tts_model: None,
            tts_voice: None,
            tts_api_key_env: None,
            speech_rate: 1.0,
            microphone: None,
            speak_responses: true,
            partial_interval_ms: 300,
            end_silence_ms: 1100,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SettingsPatch {
    pub execution: Option<ExecutionSettingsPatch>,
    pub voice: Option<VoiceSettingsPatch>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ExecutionSettingsPatch {
    pub profile: Option<ExecutionProfile>,
    pub default_model: Option<Option<String>>,
    pub hotkey: Option<String>,
    pub theme: Option<String>,
    pub language: Option<String>,
    pub reduce_motion: Option<bool>,
    pub cursor_speed: Option<CursorSpeed>,
    pub yield_on_pointer_movement: Option<bool>,
    pub text_scale: Option<f32>,
    pub ephemeral_by_default: Option<bool>,
    pub memory_enabled: Option<bool>,
    pub autostart: Option<bool>,
    pub onboarding_done: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct VoiceSettingsPatch {
    pub mode: Option<VoiceMode>,
    pub language: Option<String>,
    pub wake_word_enabled: Option<bool>,
    pub asr_engine: Option<String>,
    pub asr_base_url: Option<Option<String>>,
    pub asr_model: Option<Option<String>>,
    pub asr_api_key_env: Option<Option<String>>,
    pub whisper_binary: Option<Option<String>>,
    pub whisper_model_path: Option<Option<String>>,
    pub tts_engine: Option<String>,
    pub tts_base_url: Option<Option<String>>,
    pub tts_model: Option<Option<String>>,
    pub tts_voice: Option<Option<String>>,
    pub tts_api_key_env: Option<Option<String>>,
    pub speech_rate: Option<f32>,
    pub microphone: Option<Option<String>>,
    pub speak_responses: Option<bool>,
    pub partial_interval_ms: Option<u64>,
    pub end_silence_ms: Option<u32>,
}

fn legacy_settings_version() -> u32 {
    0
}

/// Current config migration version. Version 1 enables the built-in local
/// OpenCode provider for configs created before it was enabled by default.
/// Version 2 turns off pointer-move/takeover cancellation so the assistant
/// can keep working while the person uses the mouse or keyboard.
pub const SETTINGS_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CompanionConfig {
    #[serde(default = "legacy_settings_version")]
    pub settings_version: u32,
    pub execution: ExecutionSettings,
    pub voice: VoiceSettings,
    pub policy: PolicyConfig,
    pub providers: Vec<ProviderConfig>,
}

impl Default for CompanionConfig {
    fn default() -> Self {
        Self {
            settings_version: SETTINGS_VERSION,
            execution: ExecutionSettings::default(),
            voice: VoiceSettings::default(),
            policy: PolicyConfig::default(),
            providers: default_providers(),
        }
    }
}

impl CompanionConfig {
    /// One-time migrations for configs saved by older versions. Returns true
    /// when anything changed and the config should be written back.
    fn migrate_legacy(&mut self) -> bool {
        if self.settings_version >= SETTINGS_VERSION {
            return false;
        }
        // Older builds shipped the local OpenCode provider disabled by default,
        // but models were still discovered from the running service, so chat
        // failed with "provider 'opencode' is disabled". Enable it once here;
        // after the version bump an intentional disable from Settings sticks.
        if let Some(p) = self
            .providers
            .iter_mut()
            .find(|p| p.id == "opencode" && p.kind == ProviderKind::OpenCode)
        {
            p.enabled = true;
        }
        // Version 2: concurrent work is the default. Old configs saved the
        // previous cancellation default (true); reset it once so the new
        // default applies, while future explicit opt-ins still stick.
        self.execution.yield_on_pointer_movement = false;
        self.settings_version = SETTINGS_VERSION;
        true
    }
}

fn default_key_env(kind: ProviderKind) -> Option<&'static str> {
    match kind {
        ProviderKind::OpenAi => Some("OPENAI_API_KEY"),
        ProviderKind::Anthropic => Some("ANTHROPIC_API_KEY"),
        ProviderKind::Google => Some("GOOGLE_API_KEY"),
        ProviderKind::OpenRouter => Some("OPENROUTER_API_KEY"),
        ProviderKind::DeepSeek => Some("DEEPSEEK_API_KEY"),
        ProviderKind::OpenCodeZen => Some("OPENCODE_API_KEY"),
        ProviderKind::OpenCode => Some("OPENCODE_API_KEY"),
        _ => None,
    }
}

/// Provider presets shipped in the config for a fresh installation. Only
/// loopback providers are enabled by default; remote providers require the
/// user to supply credentials and explicitly authorize them.
pub fn default_providers() -> Vec<ProviderConfig> {
    let mut out = Vec::new();
    if let Ok(registry) = ModelRegistry::builtin() {
        for preset in registry.presets() {
            let mut cfg = preset.to_config();
            cfg.api_key_env = default_key_env(preset.kind).map(|s| s.to_string());
            // Ollama and the local OpenCode service are enabled out of the box
            // (OpenCode is auto-discovered and can be tested immediately).
            cfg.enabled = preset.id == "ollama" || preset.id == "opencode";
            cfg.remote_authorized = if preset.local { Some(true) } else { None };
            cfg.default_models = Vec::new();
            out.push(cfg);
        }
    }
    if out.is_empty() {
        out.push(ProviderConfig {
            id: "ollama".into(),
            kind: ProviderKind::Ollama,
            name: "Ollama".into(),
            base_url: Some("http://127.0.0.1:11434/v1".into()),
            api_key_env: None,
            api_key: None,
            enabled: true,
            default_models: Vec::new(),
            local: Some(true),
            default_model: None,
            headers: Default::default(),
            remote_authorized: Some(true),
        });
    }
    out
}

/// Resolve the base directory for config, database and plugins.
pub fn resolve_base_dir(home_override: Option<PathBuf>) -> PathBuf {
    if let Some(dir) = home_override {
        return dir;
    }
    if let Ok(dir) = std::env::var("OPENDIVE_HOME").or_else(|_| std::env::var("COMPANION_HOME")) {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    let base = dirs::data_dir()
        .or_else(dirs::config_dir)
        .unwrap_or_else(|| std::env::temp_dir().join("opendive"));
    base.join("opendive")
}

impl CompanionConfig {
    pub fn load(base_dir: &Path) -> Result<(Self, PathBuf), String> {
        let path = base_dir.join("config.json");
        if path.exists() {
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            let mut config: CompanionConfig = serde_json::from_str(&text)
                .map_err(|e| format!("invalid config {}: {e}", path.display()))?;
            // Ensure the voice fields and policy fill in newer defaults.
            let mut dirty = false;
            if config.execution.hotkey.trim().is_empty() {
                config.execution.hotkey = DEFAULT_HOTKEY.to_string();
                dirty = true;
            }
            if config.migrate_legacy() {
                dirty = true;
            }
            if dirty {
                config.save(&path)?;
            }
            Ok((config, path))
        } else {
            let config = CompanionConfig::default();
            config.save(&path)?;
            Ok((config, path))
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))
    }

    pub fn apply_patch(&mut self, patch: SettingsPatch) -> Result<(), String> {
        if let Some(p) = patch.execution {
            let e = &mut self.execution;
            if let Some(v) = p.profile {
                e.profile = v;
            }
            if let Some(v) = p.default_model {
                e.default_model = v.filter(|s| !s.trim().is_empty());
            }
            if let Some(v) = p.hotkey {
                let v = v.trim().to_string();
                if v.is_empty() {
                    return Err("hotkey cannot be empty".into());
                }
                e.hotkey = v;
            }
            if let Some(v) = p.theme {
                if !matches!(v.as_str(), "system" | "light" | "dark" | "contrast") {
                    return Err(format!("unsupported theme '{v}'"));
                }
                e.theme = v;
            }
            if let Some(v) = p.language {
                if !matches!(v.as_str(), "en" | "es") {
                    return Err(format!("unsupported language '{v}'"));
                }
                e.language = v;
            }
            if let Some(v) = p.cursor_speed {
                e.cursor_speed = v;
            }
            if let Some(v) = p.reduce_motion {
                e.reduce_motion = v;
            }
            if let Some(v) = p.yield_on_pointer_movement {
                e.yield_on_pointer_movement = v;
            }
            if let Some(v) = p.text_scale {
                if !(0.8..=1.6).contains(&v) {
                    return Err("textScale must be between 0.8 and 1.6".into());
                }
                e.text_scale = (v * 100.0).round() / 100.0;
            }
            if let Some(v) = p.ephemeral_by_default {
                e.ephemeral_by_default = v;
            }
            if let Some(v) = p.memory_enabled {
                e.memory_enabled = v;
            }
            if let Some(v) = p.autostart {
                e.autostart = v;
            }
            if let Some(v) = p.onboarding_done {
                e.onboarding_done = v;
            }
        }
        if let Some(p) = patch.voice {
            let v = &mut self.voice;
            if let Some(x) = p.mode {
                v.mode = x;
            }
            if let Some(x) = p.language {
                v.language = x;
            }
            if let Some(x) = p.wake_word_enabled {
                v.wake_word_enabled = x;
            }
            if let Some(x) = p.asr_engine {
                if !matches!(
                    x.as_str(),
                    "none" | "openai_compatible" | "whisper_cli" | "hex" | "echo_local"
                ) {
                    return Err(format!("unsupported ASR engine '{x}'"));
                }
                v.asr_engine = x;
            }
            if let Some(x) = p.asr_base_url {
                v.asr_base_url = x.filter(|s| !s.trim().is_empty());
            }
            if let Some(x) = p.asr_model {
                v.asr_model = x.filter(|s| !s.trim().is_empty());
            }
            if let Some(x) = p.asr_api_key_env {
                v.asr_api_key_env = x.filter(|s| !s.trim().is_empty());
            }
            if let Some(x) = p.whisper_binary {
                v.whisper_binary = x.filter(|s| !s.trim().is_empty());
            }
            if let Some(x) = p.whisper_model_path {
                v.whisper_model_path = x.filter(|s| !s.trim().is_empty());
            }
            if let Some(x) = p.tts_engine {
                if !matches!(
                    x.as_str(),
                    "none"
                        | "windows_sapi"
                        | "openai_compatible"
                        | "say"
                        | "espeak"
                        | "piper"
                        | "echo_local"
                ) {
                    return Err(format!("unsupported TTS engine '{x}'"));
                }
                v.tts_engine = x;
            }
            if let Some(x) = p.tts_base_url {
                v.tts_base_url = x.filter(|s| !s.trim().is_empty());
            }
            if let Some(x) = p.tts_model {
                v.tts_model = x.filter(|s| !s.trim().is_empty());
            }
            if let Some(x) = p.tts_voice {
                v.tts_voice = x.filter(|s| !s.trim().is_empty());
            }
            if let Some(x) = p.tts_api_key_env {
                v.tts_api_key_env = x.filter(|s| !s.trim().is_empty());
            }
            if let Some(x) = p.speech_rate {
                if !(0.25..=3.0).contains(&x) {
                    return Err("speechRate must be between 0.25 and 3.0".into());
                }
                v.speech_rate = x;
            }
            if let Some(x) = p.microphone {
                v.microphone = x.filter(|s| !s.trim().is_empty());
            }
            if let Some(x) = p.speak_responses {
                v.speak_responses = x;
            }
            if let Some(x) = p.end_silence_ms {
                v.end_silence_ms = x.clamp(500, 2200);
            }
            if let Some(x) = p.partial_interval_ms {
                v.partial_interval_ms = x.clamp(100, 5000);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_roundtrips_and_only_enables_local_providers() {
        let dir = tempfile::tempdir().unwrap();
        let (config, path) = CompanionConfig::load(dir.path()).unwrap();
        assert!(path.exists());
        assert_eq!(config.execution.profile, ExecutionProfile::Free);
        for p in &config.providers {
            if p.id == "ollama" || p.id == "opencode" {
                assert!(p.enabled, "provider {} should be enabled by default", p.id);
            } else {
                assert!(
                    !p.enabled,
                    "provider {} should be disabled by default",
                    p.id
                );
            }
        }
        let (reloaded, _) = CompanionConfig::load(dir.path()).unwrap();
        assert_eq!(config, reloaded);
        assert_eq!(config.settings_version, SETTINGS_VERSION);
    }

    #[test]
    fn legacy_disabled_opencode_is_migrated_once_and_respects_later_disables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.json");
        let mut legacy = CompanionConfig {
            settings_version: 0,
            ..Default::default()
        };
        for p in &mut legacy.providers {
            if p.id == "opencode" {
                p.enabled = false;
            }
        }
        legacy.execution.yield_on_pointer_movement = true;
        // Simulate an old config file without the settingsVersion field.
        let mut value = serde_json::to_value(&legacy).unwrap();
        value.as_object_mut().unwrap().remove("settingsVersion");
        std::fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

        let (migrated, _) = CompanionConfig::load(dir.path()).unwrap();
        assert_eq!(migrated.settings_version, SETTINGS_VERSION);
        assert!(
            migrated
                .providers
                .iter()
                .any(|p| p.id == "opencode" && p.enabled),
            "legacy config should enable the built-in OpenCode provider once"
        );
        assert!(
            !migrated.execution.yield_on_pointer_movement,
            "legacy config should stop yielding control on pointer movement once"
        );

        // A disable made after migration must survive the next load.
        let mut disabled = migrated.clone();
        for p in &mut disabled.providers {
            if p.id == "opencode" {
                p.enabled = false;
            }
        }
        // An explicit opt-in after the migration must stick.
        disabled.execution.yield_on_pointer_movement = true;
        disabled.save(&path).unwrap();
        let (reloaded, _) = CompanionConfig::load(dir.path()).unwrap();
        assert!(reloaded
            .providers
            .iter()
            .any(|p| p.id == "opencode" && !p.enabled));
        assert!(reloaded.execution.yield_on_pointer_movement);
    }

    #[test]
    fn patch_validates_and_persists() {
        let mut config = CompanionConfig::default();
        let patch = SettingsPatch {
            execution: Some(ExecutionSettingsPatch {
                profile: Some(ExecutionProfile::Offline),
                theme: Some("dark".into()),
                text_scale: Some(1.15),
                ..Default::default()
            }),
            voice: Some(VoiceSettingsPatch {
                speech_rate: Some(1.25),
                ..Default::default()
            }),
        };
        config.apply_patch(patch).unwrap();
        assert_eq!(config.execution.profile, ExecutionProfile::Offline);
        assert_eq!(config.execution.theme, "dark");
        assert_eq!(config.voice.speech_rate, 1.25);
        let bad = SettingsPatch {
            execution: Some(ExecutionSettingsPatch {
                theme: Some("neon".into()),
                ..Default::default()
            }),
            voice: None,
        };
        assert!(config.apply_patch(bad).is_err());
        let bad_rate = SettingsPatch {
            execution: None,
            voice: Some(VoiceSettingsPatch {
                speech_rate: Some(99.0),
                ..Default::default()
            }),
        };
        assert!(config.apply_patch(bad_rate).is_err());
    }
}
