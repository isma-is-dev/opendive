//! # Plugin manifests
//!
//! Versioned extension manifest format and validation.
//!
//! A manifest declares which capabilities a plugin needs, how its entry point
//! is launched (currently only [`PluginEntry::StdioMcp`] over stdio) and which
//! tools it exposes. All field names are camelCase on the wire while Rust
//! fields stay snake_case via `#[serde(rename_all = "camelCase")]`.

use std::path::{Path, PathBuf};

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use companion_protocol::RiskLevel;

/// Current manifest schema version. Manifests with any other version are
/// rejected by [`crate::manifest::PluginManifest::validate`].
pub const SCHEMA_VERSION: u32 = 1;

/// Regular expression for valid plugin ids.
const ID_RE: &str = r"^[a-z0-9][a-z0-9._-]{0,63}$";
/// Regular expression for valid tool names.
const TOOL_RE: &str = r"^[a-zA-Z0-9_-]{1,64}$";
/// Regular expression for valid environment variable names (names only, never
/// `KEY=VALUE` pairs).
const ENV_RE: &str = r"^[A-Za-z_][A-Za-z0-9_]*$";
/// Regular expression for a basic semver-ish version (`MAJOR.MINOR.PATCH`).
const VERSION_RE: &str = r"^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$";

fn id_regex() -> &'static regex::Regex {
    static ID: OnceLock<regex::Regex> = OnceLock::new();
    ID.get_or_init(|| regex::Regex::new(ID_RE).expect("valid id regex"))
}

fn tool_regex() -> &'static regex::Regex {
    static TOOL: OnceLock<regex::Regex> = OnceLock::new();
    TOOL.get_or_init(|| regex::Regex::new(TOOL_RE).expect("valid tool regex"))
}

fn env_regex() -> &'static regex::Regex {
    static ENV: OnceLock<regex::Regex> = OnceLock::new();
    ENV.get_or_init(|| regex::Regex::new(ENV_RE).expect("valid env regex"))
}

fn version_regex() -> &'static regex::Regex {
    static VERSION: OnceLock<regex::Regex> = OnceLock::new();
    VERSION.get_or_init(|| regex::Regex::new(VERSION_RE).expect("valid version regex"))
}

/// Capabilities a plugin may request. All default to `false` when absent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PluginPermissions {
    pub filesystem: bool,
    pub network: bool,
    pub clipboard: bool,
    pub screen_capture: bool,
    pub microphone: bool,
    pub shell: bool,
}

impl Default for PluginPermissions {
    fn default() -> Self {
        Self {
            filesystem: false,
            network: false,
            clipboard: false,
            screen_capture: false,
            microphone: false,
            shell: false,
        }
    }
}

/// A tool declared by a plugin manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginToolDecl {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
    pub risk: RiskLevel,
    #[serde(default)]
    pub requires_confirmation: bool,
}

/// How a plugin is launched.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginEntry {
    /// A long-running MCP server spoken over stdio.
    StdioMcp {
        command: String,
        args: Vec<String>,
        #[serde(default)]
        env: Vec<String>,
    },
}

/// A complete plugin manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub schema_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    #[serde(default)]
    pub permissions: PluginPermissions,
    pub entry: PluginEntry,
    #[serde(default)]
    pub tools: Vec<PluginToolDecl>,
}

impl PluginManifest {
    /// Validate structural invariants of a parsed manifest.
    pub fn validate(&self) -> Result<(), PluginError> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(PluginError::InvalidManifest(format!(
                "unsupported schema_version {} (expected {})",
                self.schema_version, SCHEMA_VERSION
            )));
        }

        if !id_regex().is_match(&self.id) {
            return Err(PluginError::InvalidManifest(format!(
                "invalid plugin id '{}': must match {} and contain no path separators or '..'",
                self.id, ID_RE
            )));
        }
        if self.id.contains('\\') || self.id.contains('/') || self.id == ".." {
            return Err(PluginError::InvalidManifest(format!(
                "plugin id '{}' contains a path separator or '..'",
                self.id
            )));
        }

        if self.name.trim().is_empty() {
            return Err(PluginError::InvalidManifest("plugin name is empty".into()));
        }
        if self.description.trim().is_empty() {
            return Err(PluginError::InvalidManifest("plugin description is empty".into()));
        }
        if !version_regex().is_match(&self.version) {
            return Err(PluginError::InvalidManifest(format!(
                "invalid plugin version '{}': expected MAJOR.MINOR.PATCH",
                self.version
            )));
        }

        match &self.entry {
            PluginEntry::StdioMcp { command, env, .. } => {
                if command.trim().is_empty() {
                    return Err(PluginError::InvalidManifest(
                        "plugin entry command is empty".into(),
                    ));
                }
                for entry in env {
                    if !env_regex().is_match(entry) {
                        return Err(PluginError::InvalidManifest(format!(
                            "invalid env var name '{}': must be a bare name like KEY, never KEY=VALUE",
                            entry
                        )));
                    }
                }
            }
        }

        let mut seen_tools = std::collections::HashSet::new();
        for tool in &self.tools {
            if !tool_regex().is_match(&tool.name) {
                return Err(PluginError::InvalidManifest(format!(
                    "invalid tool name '{}': must match {}",
                    tool.name, TOOL_RE
                )));
            }
            if !seen_tools.insert(tool.name.clone()) {
                return Err(PluginError::InvalidManifest(format!(
                    "duplicate tool name '{}'",
                    tool.name
                )));
            }
            if !tool.input_schema.is_object() {
                return Err(PluginError::InvalidManifest(format!(
                    "tool '{}' input_schema must be a JSON object",
                    tool.name
                )));
            }
            // Every RiskLevel is accepted at the manifest layer; the engine
            // enforces confirmations for privileged tools at call time.
            let _ = tool.risk;
        }

        Ok(())
    }
}

/// Errors produced while loading, validating or executing plugins.
#[derive(Debug, Error)]
pub enum PluginError {
    #[error("io error: {0}")]
    Io(String),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("invalid manifest: {0}")]
    InvalidManifest(String),
    #[error("unknown plugin: {0}")]
    UnknownPlugin(String),
    #[error("unknown tool: {0}")]
    UnknownTool(String),
    #[error("spawn error: {0}")]
    Spawn(String),
    #[error("operation timed out: {0}")]
    Timeout(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("process exited: {0}")]
    ProcessExited(String),
    #[error("operation cancelled")]
    Cancelled,
    #[error("unsupported: {0}")]
    Unsupported(String),
}

impl From<std::io::Error> for PluginError {
    fn from(err: std::io::Error) -> Self {
        PluginError::Io(err.to_string())
    }
}

impl From<serde_json::Error> for PluginError {
    fn from(err: serde_json::Error) -> Self {
        PluginError::Parse(err.to_string())
    }
}

/// Load and validate a plugin manifest from a file path.
pub fn load_manifest(path: &Path) -> Result<PluginManifest, PluginError> {
    let bytes = std::fs::read(path).map_err(|e| PluginError::Io(format!("{}: {e}", path.display())))?;
    let manifest: PluginManifest = serde_json::from_slice(&bytes)
        .map_err(|e| PluginError::Parse(format!("{}: {e}", path.display())))?;
    manifest.validate().map_err(|e| {
        PluginError::InvalidManifest(format!("{}: {e}", path.display()))
    })?;
    Ok(manifest)
}

/// Directory that a manifest was discovered in, paired with the manifest.
#[derive(Debug, Clone)]
pub struct DiscoveredManifest {
    pub dir: PathBuf,
    pub manifest: PluginManifest,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn valid_manifest() -> PluginManifest {
        PluginManifest {
            schema_version: SCHEMA_VERSION,
            id: "com.example.demo".into(),
            name: "Demo".into(),
            version: "1.2.3".into(),
            description: "A demo plugin".into(),
            author: Some("Me".into()),
            homepage: Some("https://example.com".into()),
            license: Some("MIT".into()),
            permissions: PluginPermissions::default(),
            entry: PluginEntry::StdioMcp {
                command: "node".into(),
                args: vec!["server.js".into()],
                env: vec!["API_KEY".into()],
            },
            tools: vec![PluginToolDecl {
                name: "echo".into(),
                description: "Echo back text".into(),
                input_schema: json!({"type": "object"}),
                risk: RiskLevel::ReadOnly,
                requires_confirmation: false,
            }],
        }
    }

    #[test]
    fn valid_manifest_passes() {
        assert!(valid_manifest().validate().is_ok());
    }

    #[test]
    fn bad_schema_version_rejected() {
        let mut m = valid_manifest();
        m.schema_version = 2;
        assert!(matches!(
            m.validate(),
            Err(PluginError::InvalidManifest(_))
        ));
    }

    #[test]
    fn bad_ids_rejected() {
        for id in ["Bad", "A B", "../evil", "a/b", "a\\b", "..", "x/..", ""] {
            let mut m = valid_manifest();
            m.id = id.to_string();
            assert!(m.validate().is_err(), "id {id:?} should be invalid");
        }
    }

    #[test]
    fn valid_ids_accepted() {
        for id in ["a", "ab", "my.plugin", "my-plugin", "my_plugin", "a.b_c-1"] {
            let mut m = valid_manifest();
            m.id = id.to_string();
            assert!(m.validate().is_ok(), "id {id:?} should be valid");
        }
    }

    #[test]
    fn empty_name_description_rejected() {
        for field in ["name", "description"] {
            let mut m = valid_manifest();
            match field {
                "name" => m.name = "".into(),
                "description" => m.description = "".into(),
                _ => unreachable!(),
            }
            assert!(m.validate().is_err(), "{field} empty should be invalid");
        }
    }

    #[test]
    fn bad_version_rejected() {
        for version in ["1.2", "v1.2.3", "1.2.3.4", "abc", ""] {
            let mut m = valid_manifest();
            m.version = version.to_string();
            assert!(m.validate().is_err(), "version {version:?} should be invalid");
        }
    }

    #[test]
    fn env_with_equals_rejected() {
        let mut m = valid_manifest();
        if let PluginEntry::StdioMcp { ref mut env, .. } = m.entry {
            env.push("KEY=VALUE".into());
        }
        assert!(m.validate().is_err());
    }

    #[test]
    fn env_value_not_name_rejected() {
        let mut m = valid_manifest();
        if let PluginEntry::StdioMcp { ref mut env, .. } = m.entry {
            env.push("123BAD".into());
        }
        assert!(m.validate().is_err());
    }

    #[test]
    fn empty_command_rejected() {
        let mut m = valid_manifest();
        if let PluginEntry::StdioMcp { ref mut command, .. } = m.entry {
            *command = "".into();
        }
        assert!(m.validate().is_err());
    }

    #[test]
    fn duplicate_tools_rejected() {
        let mut m = valid_manifest();
        m.tools.push(PluginToolDecl {
            name: "echo".into(),
            description: "dup".into(),
            input_schema: json!({"type": "object"}),
            risk: RiskLevel::ReadOnly,
            requires_confirmation: false,
        });
        assert!(matches!(
            m.validate(),
            Err(PluginError::InvalidManifest(_))
        ));
    }

    #[test]
    fn empty_tool_name_rejected() {
        let mut m = valid_manifest();
        m.tools.push(PluginToolDecl {
            name: "".into(),
            description: "x".into(),
            input_schema: json!({"type": "object"}),
            risk: RiskLevel::ReadOnly,
            requires_confirmation: false,
        });
        assert!(m.validate().is_err());
    }

    #[test]
    fn non_object_input_schema_rejected() {
        let mut m = valid_manifest();
        m.tools.push(PluginToolDecl {
            name: "bad".into(),
            description: "x".into(),
            input_schema: json!(["not", "object"]),
            risk: RiskLevel::ReadOnly,
            requires_confirmation: false,
        });
        assert!(matches!(
            m.validate(),
            Err(PluginError::InvalidManifest(_))
        ));
    }

    #[test]
    fn privileged_risk_allowed_at_manifest_layer() {
        let mut m = valid_manifest();
        m.tools.push(PluginToolDecl {
            name: "danger".into(),
            description: "x".into(),
            input_schema: json!({"type": "object"}),
            risk: RiskLevel::Privileged,
            requires_confirmation: false,
        });
        assert!(m.validate().is_ok());
    }

    #[test]
    fn load_manifest_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugin.json");
        let m = valid_manifest();
        std::fs::write(&path, serde_json::to_string(&m).unwrap()).unwrap();
        let loaded = load_manifest(&path).unwrap();
        assert_eq!(loaded.id, m.id);
    }

    #[test]
    fn load_manifest_bad_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plugin.json");
        std::fs::write(&path, "{ not json").unwrap();
        assert!(matches!(
            load_manifest(&path),
            Err(PluginError::Parse(_))
        ));
    }
}
