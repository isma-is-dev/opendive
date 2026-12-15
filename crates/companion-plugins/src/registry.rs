//! # Plugin registry
//!
//! Loads validated plugin manifests from disk, indexes them by id and exposes
//! helpers for validating tool calls, converting them to companion-protocol
//! actions and publishing OpenAI-style function specifications.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::manifest::{load_manifest, PluginManifest, PluginToolDecl, SCHEMA_VERSION};
use crate::PluginError;
use companion_protocol::action::Action;

/// A directory that a manifest was discovered in, paired with the manifest.
pub type DiscoveredManifest = crate::manifest::DiscoveredManifest;

/// Index of loaded plugin manifests, keyed by plugin id.
#[derive(Debug, Clone, Default)]
pub struct PluginRegistry {
    plugins: BTreeMap<String, PluginManifest>,
}

impl PluginRegistry {
    /// Scan `dir`'s immediate subdirectories for `plugin.json` manifests.
    ///
    /// Each immediate subdirectory of `dir` is expected to contain a single
    /// `plugin.json` file. Successfully loaded manifests are inserted into the
    /// registry; failures are returned alongside so a single bad plugin does not
    /// prevent loading the rest. Duplicate ids across the directory are
    /// rejected (the first one wins and later duplicates are reported as
    /// errors).
    pub fn load_dir(dir: &Path) -> (Self, Vec<(PathBuf, PluginError)>) {
        let mut plugins = BTreeMap::new();
        let mut errors = Vec::new();

        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) => {
                return (
                    Self { plugins },
                    vec![(dir.to_path_buf(), PluginError::Io(e.to_string()))],
                );
            }
        };

        let mut subdirs: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        subdirs.sort();

        for subdir in subdirs {
            let manifest_path = subdir.join("plugin.json");
            if !manifest_path.is_file() {
                continue;
            }
            match load_manifest(&manifest_path) {
                Ok(manifest) => {
                    if plugins.contains_key(&manifest.id) {
                        errors.push((
                            manifest_path.clone(),
                            PluginError::InvalidManifest(format!(
                                "duplicate plugin id '{}'",
                                manifest.id
                            )),
                        ));
                        continue;
                    }
                    plugins.insert(manifest.id.clone(), manifest);
                }
                Err(e) => errors.push((manifest_path.clone(), e)),
            }
        }

        (Self { plugins }, errors)
    }

    /// Build a registry from already-parsed manifests.
    ///
    /// Rejects duplicate plugin ids. Each manifest is validated first.
    pub fn from_manifests(manifests: Vec<PluginManifest>) -> Result<Self, PluginError> {
        let mut plugins = BTreeMap::new();
        for manifest in manifests {
            manifest.validate()?;
            if plugins.contains_key(&manifest.id) {
                return Err(PluginError::InvalidManifest(format!(
                    "duplicate plugin id '{}'",
                    manifest.id
                )));
            }
            plugins.insert(manifest.id.clone(), manifest);
        }
        Ok(Self { plugins })
    }

    /// All manifests sorted by id.
    pub fn list(&self) -> Vec<&PluginManifest> {
        self.plugins.values().collect()
    }

    /// Look up a manifest by id.
    pub fn get(&self, id: &str) -> Option<&PluginManifest> {
        self.plugins.get(id)
    }

    /// Validate that `plugin` declares `tool` and return its declaration.
    pub fn validate_tool_call(
        &self,
        plugin: &str,
        tool: &str,
    ) -> Result<&PluginToolDecl, PluginError> {
        let manifest = self
            .plugins
            .get(plugin)
            .ok_or_else(|| PluginError::UnknownPlugin(plugin.to_string()))?;
        manifest
            .tools
            .iter()
            .find(|t| t.name == tool)
            .ok_or_else(|| PluginError::UnknownTool(tool.to_string()))
    }

    /// Convert a declared plugin tool call into an [`Action::CustomTool`].
    ///
    /// Only tools declared in the manifest are accepted; unknown tools are
    /// rejected with [`PluginError::UnknownTool`].
    pub fn to_action(
        &self,
        plugin: &str,
        tool: &str,
        arguments: Value,
    ) -> Result<Action, PluginError> {
        let decl = self.validate_tool_call(plugin, tool)?;
        let _ = decl; // declaration validated above
        Ok(Action::CustomTool {
            plugin: plugin.to_string(),
            tool: tool.to_string(),
            arguments,
        })
    }

    /// Build OpenAI-compatible function specs for every declared tool.
    ///
    /// Each spec is `{ type: "function", function: { name, description,
    /// parameters } }` where `name` is `plugin__{plugin}__{tool}` with dots
    /// and dashes in both plugin id and tool name sanitised to underscores.
    pub fn openai_tool_specs(&self) -> Vec<Value> {
        self.plugins
            .iter()
            .flat_map(|(plugin, manifest)| {
                manifest.tools.iter().map(move |tool| {
                    let name = format!(
                        "plugin__{}__{}",
                        sanitize(plugin),
                        sanitize(&tool.name)
                    );
                    serde_json::json!({
                        "type": "function",
                        "function": {
                            "name": name,
                            "description": tool.description,
                            "parameters": tool.input_schema,
                        },
                    })
                })
            })
            .collect()
    }

    /// Parse a qualified tool name `plugin__{plugin}__{tool}` back into its
    /// `(plugin, tool)` components.
    ///
    /// Because sanitisation (`.`, `-` → `_`) is lossy, this is best-effort:
    /// it splits on `__` and searches the registry for the first plugin/tool
    /// whose sanitised form matches. Returns `None` if the name does not match
    /// the `plugin__*` shape or no plugin/tool matches.
    pub fn parse_qualified_tool(&self, name: &str) -> Option<(&str, &str)> {
        let mut parts = name.splitn(3, "__");
        let prefix = parts.next()?;
        if prefix != "plugin" {
            return None;
        }
        let plugin_sanitized = parts.next()?;
        let tool_sanitized = parts.next()?;

        for (plugin, manifest) in &self.plugins {
            if sanitize(plugin) != plugin_sanitized {
                continue;
            }
            for tool in &manifest.tools {
                if sanitize(&tool.name) == tool_sanitized {
                    return Some((plugin.as_str(), tool.name.as_str()));
                }
            }
        }
        None
    }

    /// Number of registered plugins.
    pub fn len(&self) -> usize {
        self.plugins.len()
    }

    /// Whether the registry is empty.
    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }
}

/// Replace `.` and `-` with `_` so a name is safe as an OpenAI function name.
fn sanitize(name: &str) -> String {
    name.replace('.', "_").replace('-', "_")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn manifest_with(id: &str, tools: &[(&str, &str)]) -> PluginManifest {
        PluginManifest {
            schema_version: super::SCHEMA_VERSION,
            id: id.to_string(),
            name: id.to_string(),
            version: "1.0.0".to_string(),
            description: format!("manifest {id}"),
            author: None,
            homepage: None,
            license: None,
            permissions: Default::default(),
            entry: crate::manifest::PluginEntry::StdioMcp {
                command: "node".into(),
                args: vec![],
                env: vec![],
            },
            tools: tools
                .iter()
                .map(|(name, desc)| PluginToolDecl {
                    name: name.to_string(),
                    description: desc.to_string(),
                    input_schema: json!({"type": "object"}),
                    risk: companion_protocol::RiskLevel::ReadOnly,
                    requires_confirmation: false,
                })
                .collect(),
        }
    }

    #[test]
    fn from_manifests_rejects_duplicate_ids() {
        let m1 = manifest_with("dup", &[]);
        let m2 = manifest_with("dup", &[]);
        assert!(matches!(
            PluginRegistry::from_manifests(vec![m1, m2]),
            Err(PluginError::InvalidManifest(_))
        ));
    }

    #[test]
    fn from_manifests_validates_manifests() {
        let mut bad = manifest_with("bad", &[]);
        bad.id = "Bad Id".into();
        assert!(matches!(
            PluginRegistry::from_manifests(vec![bad]),
            Err(PluginError::InvalidManifest(_))
        ));
    }

    #[test]
    fn list_sorted_by_id() {
        let reg = PluginRegistry::from_manifests(vec![
            manifest_with("zebra", &[]),
            manifest_with("alpha", &[]),
            manifest_with("mid", &[]),
        ])
        .unwrap();
        let ids: Vec<&str> = reg.list().iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, vec!["alpha", "mid", "zebra"]);
    }

    #[test]
    fn get_and_validate_tool_call() {
        let reg = PluginRegistry::from_manifests(vec![manifest_with(
            "p",
            &[("echo", "echo tool")],
        )])
        .unwrap();
        let decl = reg.validate_tool_call("p", "echo").unwrap();
        assert_eq!(decl.name, "echo");
        assert!(reg.validate_tool_call("p", "nope").is_err());
        assert!(reg.validate_tool_call("nope", "echo").is_err());
    }

    #[test]
    fn to_action_rejects_unknown_tool() {
        let reg = PluginRegistry::from_manifests(vec![manifest_with(
            "p",
            &[("echo", "echo tool")],
        )])
        .unwrap();
        assert!(matches!(
            reg.to_action("p", "nope", json!({})),
            Err(PluginError::UnknownTool(_))
        ));
        let action = reg.to_action("p", "echo", json!({"text": "hi"})).unwrap();
        assert!(matches!(
            action,
            Action::CustomTool { plugin, tool, .. }
                if plugin == "p" && tool == "echo"
        ));
    }

    #[test]
    fn openai_tool_specs_shape() {
        let reg = PluginRegistry::from_manifests(vec![manifest_with(
            "my.plugin",
            &[("echo-tool", "echo desc")],
        )])
        .unwrap();
        let specs = reg.openai_tool_specs();
        assert_eq!(specs.len(), 1);
        let spec = &specs[0];
        assert_eq!(spec["type"], "function");
        assert_eq!(spec["function"]["name"], "plugin__my_plugin__echo_tool");
        assert_eq!(spec["function"]["description"], "echo desc");
        assert!(spec["function"]["parameters"].is_object());
    }

    #[test]
    fn parse_qualified_tool_round_trip() {
        let reg = PluginRegistry::from_manifests(vec![manifest_with(
            "my.plugin",
            &[("echo-tool", "echo desc")],
        )])
        .unwrap();
        assert_eq!(
            reg.parse_qualified_tool("plugin__my_plugin__echo_tool"),
            Some(("my.plugin", "echo-tool"))
        );
        assert_eq!(reg.parse_qualified_tool("not_qualified"), None);
        assert_eq!(reg.parse_qualified_tool("plugin__only_one_part"), None);
    }

    #[test]
    fn load_dir_with_temp_dirs() {
        let root = tempfile::tempdir().unwrap();

        // Good plugin.
        let good = root.path().join("good");
        std::fs::create_dir_all(&good).unwrap();
        std::fs::write(
            good.join("plugin.json"),
            serde_json::to_string(&manifest_with("good", &[])).unwrap(),
        )
        .unwrap();

        // Bad JSON.
        let bad = root.path().join("bad");
        std::fs::create_dir_all(&bad).unwrap();
        std::fs::write(bad.join("plugin.json"), "{ not json").unwrap();

        // Subdirectory without a manifest is ignored.
        std::fs::create_dir_all(root.path().join("nometa")).unwrap();

        let (reg, errors) = PluginRegistry::load_dir(root.path());
        assert_eq!(reg.list().len(), 1);
        assert_eq!(reg.list()[0].id, "good");
        assert_eq!(errors.len(), 1);
        assert!(matches!(errors[0].1, PluginError::Parse(_)));
    }

    #[test]
    fn load_dir_rejects_duplicate_ids() {
        let root = tempfile::tempdir().unwrap();
        let m = manifest_with("dup", &[]);
        let json = serde_json::to_string(&m).unwrap();
        for name in ["a", "b"] {
            let d = root.path().join(name);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("plugin.json"), &json).unwrap();
        }
        let (reg, errors) = PluginRegistry::load_dir(root.path());
        assert_eq!(reg.list().len(), 1);
        assert_eq!(errors.len(), 1);
    }
}
