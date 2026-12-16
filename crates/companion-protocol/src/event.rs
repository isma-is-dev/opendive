use serde::{Deserialize, Serialize};

use crate::action::{Action, ActionCategory};
use crate::annotation::ScreenAnnotation;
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
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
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
    /// Live composer dictation through the local Hex service.
    Dictation {
        active: bool,
        #[serde(default)]
        partial: String,
        #[serde(default)]
        final_text: Option<String>,
        #[serde(default)]
        error: Option<String>,
        /// Who owns this dictation session: `composer` (mic button) or
        /// `question` (a spoken answer to the Live planner's question).
        #[serde(default)]
        scope: Option<String>,
    },
    /// Visible agent cursor / action caption for Live Mode (Skydive-style HUD).
    AgentCursor {
        active: bool,
        #[serde(default)]
        task_id: Option<TaskId>,
        /// Available travel time before input. Zero for observation and focus updates.
        #[serde(default)]
        pacing_ms: u64,
        #[serde(default)]
        kind: String,
        #[serde(default)]
        label: String,
        #[serde(default)]
        x: Option<i32>,
        #[serde(default)]
        y: Option<i32>,
        #[serde(default)]
        to_x: Option<i32>,
        #[serde(default)]
        to_y: Option<i32>,
        #[serde(default)]
        action_id: Option<String>,
    },

    /// Add, erase or clear non-destructive drawings/phrases on the screen
    /// overlay (highlights, arrows, freehand ink, labels, speech bubbles).
    ScreenAnnotation {
        #[serde(default)]
        annotation: Option<ScreenAnnotation>,
        #[serde(default)]
        remove_id: Option<String>,
        #[serde(default)]
        clear: bool,
    },

    /// Spoken clarification from the Live planner: rendered as a floating
    /// question next to the agent cursor while OpenDive waits for a short
    /// voice (or typed) answer.
    AgentQuestion {
        active: bool,
        question_id: String,
        question: String,
        #[serde(default)]
        x: Option<i32>,
        #[serde(default)]
        y: Option<i32>,
        #[serde(default)]
        answer: Option<String>,
        #[serde(default)]
        error: Option<String>,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_json_uses_camel_case_fields() {
        let e = CompanionEvent::Dictation {
            active: true,
            partial: "hola".into(),
            final_text: Some("hola".into()),
            error: None,
            scope: Some("composer".into()),
        };
        let v = serde_json::to_value(&e).unwrap();
        println!("json={}", v);
        assert_eq!(v["type"], "dictation");
        assert_eq!(v["finalText"], "hola");
        assert!(v.get("final_text").is_none());
    }
}
