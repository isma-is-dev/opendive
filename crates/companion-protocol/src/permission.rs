use serde::{Deserialize, Serialize};

use crate::action::{Action, ActionCategory};
use crate::ids::{ConfirmationId, SessionId, TaskId};

/// Risk classification, ordered from least to most impactful.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    ReadOnly,
    Low,
    Modifying,
    Sensitive,
    Destructive,
    Privileged,
}

impl RiskLevel {
    pub fn label(&self) -> &'static str {
        match self {
            Self::ReadOnly => "read-only",
            Self::Low => "low risk",
            Self::Modifying => "modifying",
            Self::Sensitive => "sensitive",
            Self::Destructive => "destructive",
            Self::Privileged => "privileged",
        }
    }
}

/// Scope of a permission grant. The narrowest matching scope wins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum GrantScope {
    Once,
    Task { task_id: TaskId },
    Session { session_id: SessionId },
    Global,
    Application { name: String },
    Directory { path: String },
}

impl GrantScope {
    pub fn label(&self) -> String {
        match self {
            Self::Once => "once".into(),
            Self::Task { task_id } => format!("task {task_id}"),
            Self::Session { session_id } => format!("session {session_id}"),
            Self::Global => "always".into(),
            Self::Application { name } => format!("application {name}"),
            Self::Directory { path } => format!("directory {path}"),
        }
    }
}

/// A permission grant held by the engine. Grants are created only by the user
/// through the confirmation flow, never by a model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionGrant {
    pub id: String,
    pub categories: Vec<ActionCategory>,
    pub scope: GrantScope,
    pub risk_max: RiskLevel,
    pub created_at_unix_ms: u64,
    pub expires_at_unix_ms: Option<u64>,
    #[serde(default)]
    pub single_use: bool,
    #[serde(default)]
    pub note: Option<String>,
    /// When set, the grant authorizes only the exact action with this digest.
    #[serde(default)]
    pub action_digest: Option<String>,
}

/// Specific confirmation request shown to the user.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmationRequest {
    pub id: ConfirmationId,
    pub session_id: SessionId,
    pub task_id: Option<TaskId>,
    pub action: Action,
    pub category: ActionCategory,
    pub risk: RiskLevel,
    pub summary: String,
    pub consequences: String,
    pub created_at_unix_ms: u64,
    pub expires_at_unix_ms: u64,
    /// Digest binding the confirmation to the exact proposed action.
    pub action_digest: String,
}

/// Result of evaluating policy for a single action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Authorization {
    Allow { reason: String },
    Confirm { reason: String },
    Deny { reason: String },
}
