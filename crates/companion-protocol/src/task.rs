use serde::{Deserialize, Serialize};

use crate::action::Action;
use crate::ids::{Generation, SessionId, TaskId};

/// Explicit task lifecycle. Every transition is validated by the task crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Created,
    Observing,
    Planning,
    AwaitingPermission,
    Executing,
    Verifying,
    Paused,
    Interrupted,
    Completed,
    Failed,
    Cancelled,
}

impl TaskState {
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Created => "Created",
            Self::Observing => "Observing",
            Self::Planning => "Planning",
            Self::AwaitingPermission => "Waiting for permission",
            Self::Executing => "Executing",
            Self::Verifying => "Verifying",
            Self::Paused => "Paused",
            Self::Interrupted => "Interrupted",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }
}

/// Inputs accepted by the task state machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TaskTransition {
    BeginObservation,
    BeginPlanning,
    RequestPermission,
    PermissionGranted,
    PermissionDenied,
    BeginExecution,
    BeginVerification,
    VerificationPassed,
    VerificationFailed { reason: String },
    RequestReplan { reason: String },
    Pause,
    Resume,
    Interrupt { reason: String },
    NewObjective,
    Cancel { reason: String },
    Complete { summary: String },
    Fail { reason: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskBudget {
    pub max_steps: u32,
    pub max_actions: u32,
    pub max_duration_ms: u64,
    pub max_consecutive_failures: u32,
    pub max_repeated_cycles: u32,
    pub action_timeout_ms: u64,
    pub confirmation_timeout_ms: u64,
}

impl Default for TaskBudget {
    fn default() -> Self {
        Self {
            max_steps: 40,
            max_actions: 60,
            max_duration_ms: 300_000,
            max_consecutive_failures: 3,
            max_repeated_cycles: 3,
            action_timeout_ms: 15_000,
            confirmation_timeout_ms: 120_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskInfo {
    pub id: TaskId,
    pub session_id: SessionId,
    pub objective: String,
    pub state: TaskState,
    pub generation: Generation,
    pub created_at_unix_ms: u64,
    pub updated_at_unix_ms: u64,
    pub steps: u32,
    pub actions_executed: u32,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
}

/// Fingerprint of the screen state an action was planned against. The executor
/// refuses to run an action if the screen no longer matches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservationToken {
    pub frame_hash: String,
    pub active_window_id: Option<u64>,
    pub captured_at_unix_ms: u64,
}

/// An action bound to a task and generation. Stale generations are rejected.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionEnvelope {
    pub action_id: String,
    pub task_id: TaskId,
    pub generation: Generation,
    pub issued_at_unix_ms: u64,
    pub action: Action,
    #[serde(default)]
    pub observation: Option<ObservationToken>,
    /// Window this action expects to be operating on. If the foreground window
    /// differs when executed, the action is rejected as stale.
    #[serde(default)]
    pub expected_window_id: Option<u64>,
}
