use serde::{Deserialize, Serialize};

use crate::action::{Action, ActionCategory};
use crate::guide::GuideSession;
use crate::ids::{ConfirmationId, MessageId, ModelRef, SessionId, TaskId};
use crate::permission::{ConfirmationRequest, GrantScope, RiskLevel};
use crate::task::TaskState;
use crate::voice::VoiceEvent;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventEnvelope {
    pub seq: u64,
    pub timestamp_unix_ms: u64,
    pub event: CompanionEvent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CompanionEvent {
    // Chat / sessions
    SessionCreated {
        session_id: SessionId,
        title: String,
        ephemeral: bool,
    },
    SessionUpdated {
        session_id: SessionId,
        title: Option<String>,
    },
    SessionDeleted {
        session_id: SessionId,
    },
    MessageStarted {
        session_id: SessionId,
        message_id: MessageId,
        role: String,
        model: Option<ModelRef>,
    },
    MessageDelta {
        session_id: SessionId,
        message_id: MessageId,
        delta: String,
    },
    MessageCompleted {
        session_id: SessionId,
        message_id: MessageId,
        finish_reason: String,
        content: String,
        usage: Option<crate::chat::TokenUsage>,
    },
    MessageFailed {
        session_id: SessionId,
        message_id: MessageId,
        error: String,
    },
    GenerationCancelled {
        session_id: SessionId,
        generation: u64,
    },

    // Tasks
    TaskCreated {
        task: crate::task::TaskInfo,
    },
    TaskStateChanged {
        task_id: TaskId,
        state: TaskState,
        detail: String,
    },
    TaskActionProposed {
        task_id: TaskId,
        action_id: String,
        action: Action,
        category: ActionCategory,
        risk: RiskLevel,
        summary: String,
    },
    TaskActionResult {
        task_id: TaskId,
        action_id: String,
        ok: bool,
        message: String,
        duration_ms: u64,
    },
    TaskFinished {
        task_id: TaskId,
        state: TaskState,
        summary: String,
    },
    TaskProgress {
        task_id: TaskId,
        step: u32,
        note: String,
    },

    // Permissions
    ConfirmationRequested {
        request: ConfirmationRequest,
    },
    ConfirmationResolved {
        id: ConfirmationId,
        approved: bool,
        scope: Option<GrantScope>,
    },
    PermissionsChanged,

    // Voice
    Voice {
        event: VoiceEvent,
    },

    // Perception / guidance
    ScreenChanged {
        monitor_id: Option<u32>,
        changed_ratio: f32,
        regions: usize,
    },
    GuideUpdated {
        guide: GuideSession,
    },

    // OpenCode / Code Mode
    OpenCodeStatus {
        available: bool,
        base_url: Option<String>,
        detail: String,
    },
    OpenCodeEvent {
        payload: serde_json::Value,
    },

    // System
    Notice {
        level: String,
        message: String,
    },
    EmergencyStop {
        active: bool,
        reason: String,
    },
    SettingsChanged,
    Error {
        scope: String,
        message: String,
    },
}
