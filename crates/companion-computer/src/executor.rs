use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use companion_events::EventBus;
use companion_platform::{PlatformBackend, PlatformError};
use companion_protocol::{
    now_unix_ms, Action, ActionCategory, ActionEnvelope, Authorization, CaptureRequest,
    CompanionEvent, ConfirmationRequest, ObservationToken, RiskLevel, TaskId,
};
use companion_security::{EmergencyStop, PermissionEngine};
use companion_task::{TaskError, TaskRegistry};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio_util::sync::CancellationToken;
use tracing::debug;

// Keep the public surface tied to the protocol/security crates without pulling
// their internals into this module.
use companion_security::AuthContext;

#[derive(Debug, Error)]
pub enum ExecutorError {
    #[error("platform error: {0}")]
    Platform(String),
    #[error("invalid action: {0}")]
    InvalidAction(String),
}

/// Current deterministic context of the desktop, used for freshness checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentContext {
    pub active_window_id: Option<u64>,
    pub frame_hash: Option<String>,
    pub captured_at_unix_ms: u64,
}

/// Supplies the current desktop context. The default implementation talks to
/// the platform backend; tests can inject a scripted provider.
#[async_trait]
pub trait FreshnessProvider: Send + Sync {
    async fn current(&self, include_frame_hash: bool) -> Result<CurrentContext, ExecutorError>;
}

/// Default freshness provider backed by the platform backend. It only captures
/// the screen when a frame hash is actually required for verification.
pub struct PlatformFreshnessProvider {
    backend: Arc<dyn PlatformBackend>,
}

impl PlatformFreshnessProvider {
    pub fn new(backend: Arc<dyn PlatformBackend>) -> Self {
        Self { backend }
    }
}

#[async_trait]
impl FreshnessProvider for PlatformFreshnessProvider {
    async fn current(&self, include_frame_hash: bool) -> Result<CurrentContext, ExecutorError> {
        let active = self
            .backend
            .active_window()
            .await
            .map_err(|e| ExecutorError::Platform(e.to_string()))?;
        let mut frame_hash = None;
        if include_frame_hash {
            let frame = self
                .backend
                .capture_screen(&CaptureRequest {
                    monitor: active.as_ref().and_then(|w| w.monitor_id),
                    ..Default::default()
                })
                .await
                .map_err(|e| ExecutorError::Platform(format!("cannot verify screen state: {e}")))?;
            frame_hash = Some(frame.content_hash);
        }
        Ok(CurrentContext {
            active_window_id: active.map(|w| w.id),
            frame_hash,
            captured_at_unix_ms: now_unix_ms(),
        })
    }
}

/// Optional OCR bridge so the executor can implement `OcrScreen` without
/// depending on a concrete OCR engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenTextBlock {
    pub text: String,
    pub rect: companion_protocol::Rect,
    #[serde(default)]
    pub confidence: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenText {
    pub text: String,
    pub blocks: Vec<ScreenTextBlock>,
    pub engine: String,
    pub duration_ms: u64,
}

#[async_trait]
pub trait ScreenTextReader: Send + Sync {
    async fn read(&self, frame: &companion_protocol::ScreenFrame) -> Result<ScreenText, String>;

    fn visual_locator_enabled(&self) -> bool {
        false
    }

    async fn locate_visual(
        &self,
        _frame: &companion_protocol::ScreenFrame,
        _target: &str,
    ) -> Result<companion_protocol::Rect, String> {
        Err("local visual locator is not enabled".into())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExecutionStatus {
    Completed,
    Denied { reason: String },
    ConfirmationRequired { reason: String },
    StaleGeneration { reason: String },
    StaleObservation { reason: String },
    ContextChanged { reason: String },
    Unsupported { reason: String },
    Failed { reason: String },
    Cancelled { reason: String },
}

impl ExecutionStatus {
    pub fn is_completed(&self) -> bool {
        matches!(self, Self::Completed)
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Denied { .. } => "denied",
            Self::ConfirmationRequired { .. } => "confirmation_required",
            Self::StaleGeneration { .. } => "stale_generation",
            Self::StaleObservation { .. } => "stale_observation",
            Self::ContextChanged { .. } => "context_changed",
            Self::Unsupported { .. } => "unsupported",
            Self::Failed { .. } => "failed",
            Self::Cancelled { .. } => "cancelled",
        }
    }
}

/// Result of one execution attempt. `ok` is true only when the action was
/// authorized, executed and its deterministic postconditions passed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecuteOutcome {
    pub action_id: String,
    pub task_id: TaskId,
    pub generation: u64,
    pub action: Action,
    pub category: ActionCategory,
    pub risk: RiskLevel,
    pub ok: bool,
    pub status: ExecutionStatus,
    pub message: String,
    #[serde(default)]
    pub data: serde_json::Value,
    pub duration_ms: u64,
    #[serde(default)]
    pub confirmation: Option<ConfirmationRequest>,
    #[serde(default)]
    pub observation_after: Option<ObservationToken>,
    pub executed: bool,
}

#[derive(Debug, Clone)]
pub struct ExecuteOptions {
    pub timeout_ms: u64,
    pub cancel: Option<CancellationToken>,
    /// Short deliberate pause before modifying actions so the Live Mode HUD
    /// (agent cursor) is visible and followable. 0 disables pacing (tests).
    pub pacing_ms: u64,
    /// Opt-in: cancel an action when the person moves the pointer or types
    /// during the pacing delay. Off by default so the agent can work while
    /// the user keeps using the desktop.
    pub yield_on_input: bool,
}

impl Default for ExecuteOptions {
    fn default() -> Self {
        Self {
            timeout_ms: 15_000,
            cancel: None,
            pacing_ms: 0,
            yield_on_input: false,
        }
    }
}

/// Human-visible cursor metadata for an action: (kind, x, y, to_x, to_y).
fn cursor_info(
    action: &Action,
) -> (
    &'static str,
    Option<i32>,
    Option<i32>,
    Option<i32>,
    Option<i32>,
) {
    match action {
        Action::Click { x, y, .. } => ("click", Some(*x), Some(*y), None, None),
        Action::MovePointer { x, y } => ("move", Some(*x), Some(*y), None, None),
        Action::Drag {
            from_x,
            from_y,
            to_x,
            to_y,
        } => (
            "drag",
            Some(*from_x),
            Some(*from_y),
            Some(*to_x),
            Some(*to_y),
        ),
        Action::TypeText { .. } => ("type", None, None, None, None),
        Action::PressKeys { .. } => ("keys", None, None, None, None),
        Action::Scroll { x, y, .. } => ("scroll", *x, *y, None, None),
        Action::InvokeElement { .. }
        | Action::SetElementValue { .. }
        | Action::FocusElement { .. } => ("element", None, None, None, None),
        Action::OpenApplication { .. } => ("open_app", None, None, None, None),
        Action::OpenPath { .. } => ("open_path", None, None, None, None),
        Action::FocusWindow { .. } => ("focus_window", None, None, None, None),
        Action::MoveWindow { .. } => ("move_window", None, None, None, None),
        Action::MinimizeWindow { .. }
        | Action::MaximizeWindow { .. }
        | Action::CloseWindow { .. } => ("window", None, None, None, None),
        Action::CaptureScreen { .. } | Action::OcrScreen { .. } | Action::LocateVisual { .. } => {
            ("observe", None, None, None, None)
        }
        Action::ReadAccessibilityTree { .. } => ("read_ui", None, None, None, None),
        Action::SearchFiles { .. } => ("search", None, None, None, None),
        Action::WriteClipboard { .. } => ("clipboard", None, None, None, None),
        Action::Speak { .. } => ("speak", None, None, None, None),
        Action::Guide { .. } => ("guide", None, None, None, None),
        _ => ("action", None, None, None, None),
    }
}

async fn window_bounds_for(
    backend: &Arc<dyn PlatformBackend>,
    window_id: u64,
) -> Option<companion_protocol::Rect> {
    backend
        .windows()
        .await
        .ok()?
        .into_iter()
        .find(|w| w.id == window_id)
        .map(|w| w.bounds)
}

async fn active_window_bounds(
    backend: &Arc<dyn PlatformBackend>,
) -> Option<companion_protocol::Rect> {
    backend
        .active_window()
        .await
        .ok()
        .flatten()
        .map(|w| w.bounds)
}

/// Best-effort physical screen point the visible agent cursor should point to
/// when an action has no explicit coordinates (semantic focus/invoke/value,
/// typing into the focused control, or window focusing). Without this the HUD
/// pins the cursor at the monitor centre and never moves for semantic actions.
async fn resolve_cursor_target(
    backend: &Arc<dyn PlatformBackend>,
    action: &Action,
) -> Option<(i32, i32)> {
    let rect = match action {
        Action::InvokeElement {
            window_id,
            runtime_id,
        }
        | Action::SetElementValue {
            window_id,
            runtime_id,
            ..
        }
        | Action::FocusElement {
            window_id,
            runtime_id,
        } => match backend
            .element_bounds(*window_id, runtime_id)
            .await
            .ok()
            .flatten()
        {
            Some(rect) => Some(rect),
            None => window_bounds_for(backend, *window_id).await,
        },
        Action::TypeText { .. } | Action::PressKeys { .. } => {
            match backend.focused_element_bounds().await.ok().flatten() {
                Some(rect) => Some(rect),
                None => active_window_bounds(backend).await,
            }
        }
        Action::Scroll { x, y, .. } if x.is_none() || y.is_none() => {
            match backend.focused_element_bounds().await.ok().flatten() {
                Some(rect) => Some(rect),
                None => active_window_bounds(backend).await,
            }
        }
        Action::FocusWindow { window_id }
        | Action::MoveWindow { window_id, .. }
        | Action::MinimizeWindow { window_id }
        | Action::MaximizeWindow { window_id }
        | Action::CloseWindow { window_id } => window_bounds_for(backend, *window_id).await,
        _ => None,
    }?;
    if rect.area() > 0 {
        Some(rect.center())
    } else {
        None
    }
}

/// Actions that interact with mutable UI state and therefore require the
/// observation context to still be fresh.
pub fn requires_fresh_context(action: &Action) -> bool {
    matches!(
        action.category(),
        ActionCategory::Click
            | ActionCategory::MovePointer
            | ActionCategory::TypeText
            | ActionCategory::PressKeys
            | ActionCategory::Scroll
            | ActionCategory::Drag
            | ActionCategory::InvokeElement
            | ActionCategory::SetElementValue
            | ActionCategory::FocusElement
    )
}

/// A visual highlight is not an input action. Reject changed target pixels
/// before displaying it, while tolerating unrelated desktop animations.
fn unchanged_target_patch(
    before: &companion_protocol::ScreenFrame,
    after: &companion_protocol::ScreenFrame,
    point: &companion_protocol::Rect,
) -> bool {
    if before.width != after.width
        || before.height != after.height
        || before.origin_x != after.origin_x
        || before.origin_y != after.origin_y
        || before.monitor_id != after.monitor_id
        || before.window_id != after.window_id
    {
        return false;
    }
    let x = i64::from(point.x) - i64::from(before.origin_x);
    let y = i64::from(point.y) - i64::from(before.origin_y);
    if x < 0 || y < 0 || x >= i64::from(before.width) || y >= i64::from(before.height) {
        return false;
    }
    let x = x as u32;
    let y = y as u32;
    for py in y.saturating_sub(12)..=(y.saturating_add(12)).min(before.height - 1) {
        for px in x.saturating_sub(12)..=(x.saturating_add(12)).min(before.width - 1) {
            let Some(pixel) = before.pixel(px, py) else {
                return false;
            };
            if after.pixel(px, py) != Some(pixel) {
                return false;
            }
        }
    }
    true
}

/// The single execution gateway for computer-use actions.
pub struct Executor {
    backend: Arc<dyn PlatformBackend>,
    permissions: Arc<PermissionEngine>,
    emergency: EmergencyStop,
    tasks: Option<Arc<TaskRegistry>>,
    freshness: Arc<dyn FreshnessProvider>,
    events: Option<EventBus>,
    screen_reader: Option<Arc<dyn ScreenTextReader>>,
}

impl Executor {
    pub fn new(
        backend: Arc<dyn PlatformBackend>,
        permissions: Arc<PermissionEngine>,
        emergency: EmergencyStop,
    ) -> Self {
        let freshness = Arc::new(PlatformFreshnessProvider::new(backend.clone()));
        Self {
            backend,
            permissions,
            emergency,
            tasks: None,
            freshness,
            events: None,
            screen_reader: None,
        }
    }

    pub fn with_task_registry(mut self, tasks: Arc<TaskRegistry>) -> Self {
        self.tasks = Some(tasks);
        self
    }

    pub fn with_freshness(mut self, freshness: Arc<dyn FreshnessProvider>) -> Self {
        self.freshness = freshness;
        self
    }

    pub fn with_events(mut self, events: EventBus) -> Self {
        self.events = Some(events);
        self
    }

    pub fn with_screen_reader(mut self, reader: Arc<dyn ScreenTextReader>) -> Self {
        self.screen_reader = Some(reader);
        self
    }

    pub fn visual_locator_enabled(&self) -> bool {
        self.screen_reader
            .as_ref()
            .is_some_and(|reader| reader.visual_locator_enabled())
    }

    pub fn backend(&self) -> &Arc<dyn PlatformBackend> {
        &self.backend
    }

    pub fn permissions(&self) -> &Arc<PermissionEngine> {
        &self.permissions
    }

    /// Execute an action envelope. This is the only place actions run; it is
    /// safe to call concurrently (the platform backend serializes device input
    /// where required).
    pub async fn execute(
        &self,
        ctx: &AuthContext,
        envelope: &ActionEnvelope,
        options: ExecuteOptions,
    ) -> ExecuteOutcome {
        let started = Instant::now();
        let elapsed = || started.elapsed().as_millis() as u64;
        let action = &envelope.action;
        let category = action.category();
        let risk = action.risk();

        let finish = |status: ExecutionStatus,
                      ok: bool,
                      message: String,
                      data: serde_json::Value,
                      executed: bool,
                      confirmation: Option<ConfirmationRequest>,
                      observation_after: Option<ObservationToken>| {
            let duration_ms = elapsed();
            let outcome = ExecuteOutcome {
                action_id: envelope.action_id.clone(),
                task_id: envelope.task_id.clone(),
                generation: envelope.generation,
                action: action.clone(),
                category,
                risk,
                ok,
                status,
                message,
                data,
                duration_ms,
                confirmation,
                observation_after,
                executed,
            };
            self.announce(&outcome);
            outcome
        };

        // 1. Emergency latch: checked first, independently of any model.
        if self.emergency.is_triggered() {
            let reason = self
                .emergency
                .reason()
                .unwrap_or_else(|| "emergency stop active".into());
            return finish(
                ExecutionStatus::Cancelled {
                    reason: reason.clone(),
                },
                false,
                format!("cancelled before execution: {reason}"),
                serde_json::Value::Null,
                false,
                None,
                None,
            );
        }

        // 2. Structural validation.
        if let Err(err) = action.validate() {
            return finish(
                ExecutionStatus::Denied {
                    reason: format!("invalid action: {err}"),
                },
                false,
                format!("invalid action: {err}"),
                serde_json::Value::Null,
                false,
                None,
                None,
            );
        }

        self.announce_proposed(envelope);

        // 3. Generation/task validation.
        if let Some(registry) = &self.tasks {
            match registry
                .validate_action(
                    &envelope.task_id,
                    envelope.generation,
                    companion_protocol::TaskState::Executing,
                )
                .await
            {
                Ok(_) => {}
                Err(TaskError::StaleGeneration { expected, got }) => {
                    let reason = format!(
                        "stale generation: task is at {expected}, action was issued for {got}"
                    );
                    return finish(
                        ExecutionStatus::StaleGeneration {
                            reason: reason.clone(),
                        },
                        false,
                        reason,
                        serde_json::Value::Null,
                        false,
                        None,
                        None,
                    );
                }
                Err(TaskError::Cancelled(reason) | TaskError::Interrupted(reason)) => {
                    return finish(
                        ExecutionStatus::Cancelled {
                            reason: reason.clone(),
                        },
                        false,
                        format!("task is no longer active: {reason}"),
                        serde_json::Value::Null,
                        false,
                        None,
                        None,
                    );
                }
                Err(TaskError::Terminal(state)) => {
                    let reason = format!("task is already finished ({state:?})");
                    return finish(
                        ExecutionStatus::StaleGeneration {
                            reason: reason.clone(),
                        },
                        false,
                        reason,
                        serde_json::Value::Null,
                        false,
                        None,
                        None,
                    );
                }
                Err(err) => {
                    return finish(
                        ExecutionStatus::StaleGeneration {
                            reason: err.to_string(),
                        },
                        false,
                        err.to_string(),
                        serde_json::Value::Null,
                        false,
                        None,
                        None,
                    );
                }
            }
        }

        // 4. Freshness: never act on stale observations.
        if requires_fresh_context(action) {
            let need_hash = envelope.observation.is_some();
            match self.freshness.current(need_hash).await {
                Ok(current) => {
                    if let Some(token) = &envelope.observation {
                        let matches = current
                            .frame_hash
                            .as_deref()
                            .map(|hash| hash == token.frame_hash.as_str())
                            .unwrap_or(false);
                        if !matches {
                            let reason = if current.frame_hash.is_some() {
                                "the screen changed since this action was planned; re-observe before acting".to_string()
                            } else {
                                "screen state could not be verified".to_string()
                            };
                            return finish(
                                ExecutionStatus::StaleObservation {
                                    reason: reason.clone(),
                                },
                                false,
                                reason,
                                serde_json::Value::Null,
                                false,
                                None,
                                None,
                            );
                        }
                    }
                    if let Some(expected) = envelope.expected_window_id {
                        if current.active_window_id != Some(expected) {
                            let reason = format!(
                                "foreground window changed: expected {}, now {:?}; re-observe before acting",
                                expected, current.active_window_id
                            );
                            return finish(
                                ExecutionStatus::ContextChanged {
                                    reason: reason.clone(),
                                },
                                false,
                                reason,
                                serde_json::Value::Null,
                                false,
                                None,
                                None,
                            );
                        }
                    }
                }
                Err(err) => {
                    let reason = format!("cannot verify desktop state: {err}");
                    return finish(
                        ExecutionStatus::StaleObservation {
                            reason: reason.clone(),
                        },
                        false,
                        reason,
                        serde_json::Value::Null,
                        false,
                        None,
                        None,
                    );
                }
            }
        }

        // 5. Permission engine is authoritative.
        match self.permissions.authorize(ctx, action) {
            Authorization::Allow { .. } => {}
            Authorization::Confirm { reason } => {
                let confirmation = self.permissions.create_confirmation(ctx, action).ok();
                self.permissions_announce(confirmation.as_ref());
                let message = format!("confirmation required: {reason}");
                return finish(
                    ExecutionStatus::ConfirmationRequired { reason },
                    false,
                    message,
                    serde_json::Value::Null,
                    false,
                    confirmation,
                    None,
                );
            }
            Authorization::Deny { reason } => {
                return finish(
                    ExecutionStatus::Denied {
                        reason: reason.clone(),
                    },
                    false,
                    format!("denied by policy: {reason}"),
                    serde_json::Value::Null,
                    false,
                    None,
                    None,
                );
            }
        }

        // 6. Built-in executability.
        if !action.is_builtin_executable() {
            let reason = format!(
                "'{}' is classified and policy-checked but has no built-in executor; use a dedicated tool or extension with an explicit confirmation",
                category.as_str()
            );
            return finish(
                ExecutionStatus::Unsupported {
                    reason: reason.clone(),
                },
                false,
                reason,
                serde_json::Value::Null,
                false,
                None,
                None,
            );
        }

        // Sample only after authorization, so an approval click never
        // counts as taking over. Unsupported backends return Ok(None).
        let initial_input =
            if options.yield_on_input && requires_fresh_context(action) && options.pacing_ms > 0 {
                self.backend.input_activity()
            } else {
                Ok(None)
            };

        // 6b. Publish the visible agent cursor / action caption and give the
        // user a moment to follow modifying actions on the Live HUD.
        let (kind, mut cx, mut cy, tx, ty) = cursor_info(action);
        if (cx.is_none() || cy.is_none()) && self.events.is_some() {
            if let Ok(Some((x, y))) = tokio::time::timeout(
                std::time::Duration::from_millis(80),
                resolve_cursor_target(&self.backend, action),
            )
            .await
            {
                cx = Some(x);
                cy = Some(y);
            }
        }
        // Resolving a UIA target can outlive a cancellation. A late cursor
        // would otherwise bring the HUD back after the user pressed Stop.
        if self.emergency.is_triggered()
            || options.cancel.as_ref().is_some_and(|c| c.is_cancelled())
        {
            let reason = "cancelled before cursor placement".to_string();
            return finish(
                ExecutionStatus::Cancelled {
                    reason: reason.clone(),
                },
                false,
                reason,
                serde_json::Value::Null,
                false,
                None,
                None,
            );
        }
        let pacing_ms = if action.risk() == RiskLevel::ReadOnly {
            0
        } else {
            options.pacing_ms.min(2_000)
        };
        if let Some(bus) = &self.events {
            bus.publish(CompanionEvent::AgentCursor {
                active: true,
                task_id: Some(envelope.task_id.clone()),
                pacing_ms,
                kind: kind.to_string(),
                label: action.summary(),
                x: cx,
                y: cy,
                to_x: tx,
                to_y: ty,
                action_id: Some(envelope.action_id.clone()),
            });
        }
        if pacing_ms > 0 {
            let delay = std::time::Duration::from_millis(pacing_ms);
            match &options.cancel {
                Some(cancel) => {
                    let _ = tokio::time::timeout(delay, cancel.cancelled()).await;
                }
                None => tokio::time::sleep(delay).await,
            }
            if options
                .cancel
                .as_ref()
                .map(|c| c.is_cancelled())
                .unwrap_or(false)
                || self.emergency.is_triggered()
            {
                let reason = "cancelled before execution".to_string();
                return finish(
                    ExecutionStatus::Cancelled {
                        reason: reason.clone(),
                    },
                    false,
                    reason,
                    serde_json::Value::Null,
                    false,
                    None,
                    None,
                );
            }
        }

        // Focus may have changed during HUD positioning or action pacing.
        if requires_fresh_context(action) {
            if let Some(expected) = envelope.expected_window_id {
                let active = self.backend.active_window().await.ok().flatten();
                if active.map(|w| w.id) != Some(expected) {
                    let reason = "foreground changed before input".to_string();
                    return finish(
                        ExecutionStatus::ContextChanged {
                            reason: reason.clone(),
                        },
                        false,
                        reason,
                        serde_json::Value::Null,
                        false,
                        None,
                        None,
                    );
                }
            }
        }

        // The HUD is click-through. During its lead time we inject no input,
        // so a changed OS tick on an observed action invalidates the plan.
        // Direct keyboard commands may still see the launch key being released.
        let interrupted = if options.yield_on_input {
            match initial_input {
                Ok(None) => false,
                Err(_) => true,
                Ok(Some(before)) => match self.backend.input_activity() {
                    Ok(Some(now)) => {
                        let dx = f64::from(now.pointer.0) - f64::from(before.pointer.0);
                        let dy = f64::from(now.pointer.1) - f64::from(before.pointer.1);
                        dx.hypot(dy) > 12.0
                            || (envelope.observation.is_some()
                                && now.last_input_tick != before.last_input_tick)
                    }
                    _ => true,
                },
            }
        } else {
            false
        };
        if interrupted {
            let reason = "Desktop input changed before the action. Give a new command.".to_string();
            return finish(
                ExecutionStatus::ContextChanged {
                    reason: reason.clone(),
                },
                false,
                reason,
                serde_json::Value::Null,
                false,
                None,
                None,
            );
        }

        // 7. Execute with timeout, cancellation and emergency pre-emption.
        let timeout = std::time::Duration::from_millis(options.timeout_ms.max(1));
        let cancel = options.cancel.clone().unwrap_or_default();
        let mut emergency_rx = self.emergency.subscribe();
        let fut = self.run_backend(action);

        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => Err(ExecError::Cancelled("cancelled by user or newer objective".into())),
            _ = async {
                loop {
                    if *emergency_rx.borrow() { break; }
                    if emergency_rx.changed().await.is_err() { std::future::pending::<()>().await; }
                }
            } => Err(ExecError::Cancelled("emergency stop triggered".into())),
            res = tokio::time::timeout(timeout, fut) => match res {
                Ok(inner) => inner,
                Err(_) => Err(ExecError::Timeout(options.timeout_ms)),
            }
        };

        let (data, message, executed) = match result {
            Ok((data, message)) => (data, message, true),
            Err(ExecError::Cancelled(reason)) => {
                return finish(
                    ExecutionStatus::Cancelled {
                        reason: reason.clone(),
                    },
                    false,
                    reason,
                    serde_json::Value::Null,
                    false,
                    None,
                    None,
                );
            }
            Err(ExecError::Timeout(ms)) => {
                return finish(
                    ExecutionStatus::Failed {
                        reason: format!("action timed out after {ms} ms"),
                    },
                    false,
                    format!("action timed out after {ms} ms"),
                    serde_json::Value::Null,
                    false,
                    None,
                    None,
                );
            }
            Err(ExecError::Unsupported(reason)) => {
                return finish(
                    ExecutionStatus::Unsupported {
                        reason: reason.clone(),
                    },
                    false,
                    reason,
                    serde_json::Value::Null,
                    false,
                    None,
                    None,
                );
            }
            Err(ExecError::ContextChanged(reason)) => {
                // A pointer move or part of a drag/text insertion may have
                // already happened. Never retry this action automatically.
                return finish(
                    ExecutionStatus::ContextChanged {
                        reason: reason.clone(),
                    },
                    false,
                    reason,
                    serde_json::Value::Null,
                    true,
                    None,
                    None,
                );
            }
            Err(ExecError::Platform(reason)) => {
                return finish(
                    ExecutionStatus::Failed {
                        reason: reason.clone(),
                    },
                    false,
                    format!("platform error: {reason}"),
                    serde_json::Value::Null,
                    true,
                    None,
                    None,
                );
            }
            Err(ExecError::Verification(reason)) => {
                // The backend action ran but its postcondition failed.
                let observation_after = self.observe_after(envelope).await;
                return finish(
                    ExecutionStatus::Failed {
                        reason: format!("verification failed: {reason}"),
                    },
                    false,
                    format!("action executed but verification failed: {reason}"),
                    serde_json::Value::Null,
                    true,
                    None,
                    observation_after,
                );
            }
        };

        // 8. Postconditions and fresh observation token for the next step.
        let observation_after = self.observe_after(envelope).await;
        // A key chord or a window change may have moved focus. Show the
        // actual destination, keeping pointer actions at their input point.
        if let Some(bus) = &self.events {
            let focus = async {
                match action {
                    Action::MoveWindow { window_id, .. } | Action::MaximizeWindow { window_id } => {
                        window_bounds_for(&self.backend, *window_id).await
                    }
                    Action::PressKeys { .. }
                    | Action::FocusWindow { .. }
                    | Action::FocusElement { .. }
                    | Action::InvokeElement { .. }
                    | Action::OpenApplication { .. }
                    | Action::OpenPath { .. }
                    | Action::MinimizeWindow { .. }
                    | Action::CloseWindow { .. } => {
                        match self.backend.focused_element_bounds().await.ok().flatten() {
                            Some(bounds) if bounds.area() > 0 => Some(bounds),
                            _ => active_window_bounds(&self.backend).await,
                        }
                    }
                    _ => None,
                }
            };
            if let Ok(Some(bounds)) =
                tokio::time::timeout(std::time::Duration::from_millis(80), focus).await
            {
                let (x, y) = bounds.center();
                if bounds.area() > 0
                    && (Some(x), Some(y)) != (cx, cy)
                    && !self.emergency.is_triggered()
                    && !options.cancel.as_ref().is_some_and(|c| c.is_cancelled())
                {
                    bus.publish(CompanionEvent::AgentCursor {
                        active: true,
                        task_id: Some(envelope.task_id.clone()),
                        pacing_ms: 0,
                        kind: kind.to_string(),
                        label: action.summary(),
                        x: Some(x),
                        y: Some(y),
                        to_x: None,
                        to_y: None,
                        action_id: Some(envelope.action_id.clone()),
                    });
                }
            }
        }
        finish(
            ExecutionStatus::Completed,
            true,
            message,
            data,
            executed,
            None,
            observation_after,
        )
    }

    async fn observe_after(&self, envelope: &ActionEnvelope) -> Option<ObservationToken> {
        // Locally routed navigation is bound to the foreground window, not
        // a screenshot. The next chord rechecks focus and never uses pixels
        // from the previous keypress. Do not capture a whole display here.
        if envelope.observation.is_none()
            && envelope.expected_window_id.is_some()
            && matches!(&envelope.action, Action::PressKeys { .. })
        {
            return None;
        }
        if !requires_fresh_context(&envelope.action) {
            // For other actions, only compute a token cheaply when there is a
            // task registry/event consumer that needs state; active window is
            // cheap, frame hash would require a capture we skip here.
            let active = self
                .backend
                .active_window()
                .await
                .ok()
                .flatten()
                .map(|w| w.id);
            let hash = envelope
                .observation
                .as_ref()
                .map(|t| t.frame_hash.clone())
                .unwrap_or_default();
            return Some(ObservationToken {
                frame_hash: hash,
                active_window_id: active,
                captured_at_unix_ms: now_unix_ms(),
            });
        }
        match self.freshness.current(true).await {
            Ok(ctx) => Some(ObservationToken {
                frame_hash: ctx.frame_hash.unwrap_or_default(),
                active_window_id: ctx.active_window_id,
                captured_at_unix_ms: ctx.captured_at_unix_ms,
            }),
            Err(_) => None,
        }
    }

    fn announce_proposed(&self, envelope: &ActionEnvelope) {
        if let Some(bus) = &self.events {
            bus.publish(CompanionEvent::TaskActionProposed {
                task_id: envelope.task_id.clone(),
                action_id: envelope.action_id.clone(),
                action: envelope.action.clone(),
                category: envelope.action.category(),
                risk: envelope.action.risk(),
                summary: envelope.action.summary(),
            });
        }
    }

    fn permissions_announce(&self, request: Option<&ConfirmationRequest>) {
        if let (Some(bus), Some(request)) = (&self.events, request) {
            bus.publish(CompanionEvent::ConfirmationRequested {
                request: request.clone(),
            });
        }
    }

    fn announce(&self, outcome: &ExecuteOutcome) {
        if let Some(bus) = &self.events {
            bus.publish(CompanionEvent::TaskActionResult {
                task_id: outcome.task_id.clone(),
                action_id: outcome.action_id.clone(),
                ok: outcome.ok,
                message: outcome.message.clone(),
                duration_ms: outcome.duration_ms,
            });
        }
        debug!(
            action = %outcome.category,
            status = outcome.status.label(),
            ok = outcome.ok,
            "action execution finished"
        );
    }

    /// Dispatch a built-in action to the platform backend.
    async fn run_backend(&self, action: &Action) -> Result<(serde_json::Value, String), ExecError> {
        let map_platform = |e: PlatformError| match e {
            PlatformError::Unsupported(msg) => ExecError::Unsupported(msg),
            PlatformError::Stale(msg) => ExecError::ContextChanged(msg),
            other => ExecError::Platform(other.to_string()),
        };
        let result = match action {
            Action::OpenApplication { name, args } => {
                let r = self
                    .backend
                    .open_application(name, args)
                    .await
                    .map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                (r.data, r.message)
            }
            Action::OpenPath { path } => {
                let r = self.backend.open_path(path).await.map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                (r.data, r.message)
            }
            Action::ListWindows => {
                let windows = self.backend.windows().await.map_err(map_platform)?;
                let data = serde_json::to_value(&windows).unwrap_or_default();
                (data, format!("{} open windows", windows.len()))
            }
            Action::ListProcesses => {
                let processes = self.backend.processes().await.map_err(map_platform)?;
                let data = serde_json::to_value(&processes).unwrap_or_default();
                (data, format!("{} running processes", processes.len()))
            }
            Action::FocusWindow { window_id } => {
                let r = self
                    .backend
                    .focus_window(*window_id)
                    .await
                    .map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                // Verify the postcondition: the target window is foreground.
                // Windows can briefly report no foreground window while the
                // focus transition settles, so retry before failing.
                let mut now_active = None;
                for attempt in 0..6 {
                    now_active = self
                        .freshness
                        .current(false)
                        .await
                        .map_err(|e| ExecError::Verification(e.to_string()))?
                        .active_window_id;
                    if now_active == Some(*window_id) {
                        break;
                    }
                    if attempt < 5 {
                        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                    }
                }
                if now_active != Some(*window_id) {
                    return Err(ExecError::Verification(format!(
                        "window {window_id} did not become the foreground window (active: {now_active:?})"
                    )));
                }
                (r.data, r.message)
            }
            Action::MoveWindow {
                window_id,
                x,
                y,
                width,
                height,
            } => {
                let r = self
                    .backend
                    .move_window(*window_id, *x, *y, *width, *height)
                    .await
                    .map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                (r.data, r.message)
            }
            Action::MinimizeWindow { window_id } => {
                let r = self
                    .backend
                    .minimize_window(*window_id)
                    .await
                    .map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                (r.data, r.message)
            }
            Action::MaximizeWindow { window_id } => {
                let r = self
                    .backend
                    .maximize_window(*window_id)
                    .await
                    .map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                (r.data, r.message)
            }
            Action::CloseWindow { window_id } => {
                let r = self
                    .backend
                    .close_window(*window_id)
                    .await
                    .map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                (r.data, r.message)
            }
            Action::SearchFiles {
                query,
                directory,
                limit,
            } => {
                let hits = self
                    .backend
                    .search_files(query, directory.as_deref(), *limit)
                    .await
                    .map_err(map_platform)?;
                let count = hits.len();
                (
                    serde_json::to_value(&hits).unwrap_or_default(),
                    format!("{count} matching files"),
                )
            }
            Action::ReadSystemInfo => {
                let info = self.backend.system_info().await.map_err(map_platform)?;
                (
                    serde_json::to_value(&info).unwrap_or_default(),
                    "system information collected".into(),
                )
            }
            Action::ReadClipboard => {
                let text = self.backend.read_clipboard().await.map_err(map_platform)?;
                (
                    serde_json::json!({ "text": text, "chars": text.chars().count() }),
                    format!("clipboard contains {} characters", text.chars().count()),
                )
            }
            Action::WriteClipboard { text } => {
                let r = self
                    .backend
                    .write_clipboard(text)
                    .await
                    .map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                (r.data, r.message)
            }
            Action::MoveFile { from, to } => {
                let r = self
                    .backend
                    .move_file(from, to)
                    .await
                    .map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                // Postcondition: source must be gone and destination present.
                let source_gone = !std::path::Path::new(from).exists();
                let dest_present = std::path::Path::new(to).exists();
                if !source_gone || !dest_present {
                    return Err(ExecError::Verification(format!(
                        "file move could not be verified (source gone: {source_gone}, destination present: {dest_present})"
                    )));
                }
                (r.data, r.message)
            }
            Action::DeleteFile { path, permanent } => {
                let r = self
                    .backend
                    .delete_file(path, *permanent)
                    .await
                    .map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                if std::path::Path::new(path).exists() {
                    return Err(ExecError::Verification(format!(
                        "'{path}' still exists after the delete operation"
                    )));
                }
                (r.data, r.message)
            }
            Action::ReadAccessibilityTree {
                window_id,
                max_depth,
                max_nodes,
            } => {
                let tree = self
                    .backend
                    .accessibility_tree(
                        *window_id,
                        &companion_protocol::AxTreeOptions {
                            max_depth: *max_depth,
                            max_nodes: *max_nodes,
                        },
                    )
                    .await
                    .map_err(map_platform)?;
                let summary = tree.to_summary(200);
                (
                    serde_json::json!({
                        "windowId": tree.window_id,
                        "title": tree.title,
                        "truncated": tree.truncated,
                        "nodeCount": tree.nodes.len(),
                        "summary": summary,
                        "nodes": tree.nodes,
                    }),
                    format!("accessibility tree with {} nodes", tree.nodes.len()),
                )
            }
            Action::InvokeElement {
                window_id,
                runtime_id,
            } => {
                let r = self
                    .backend
                    .invoke_element(*window_id, runtime_id)
                    .await
                    .map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                (r.data, r.message)
            }
            Action::SetElementValue {
                window_id,
                runtime_id,
                value,
            } => {
                let r = self
                    .backend
                    .set_element_value(*window_id, runtime_id, value)
                    .await
                    .map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                (r.data, r.message)
            }
            Action::FocusElement {
                window_id,
                runtime_id,
            } => {
                let r = self
                    .backend
                    .focus_element(*window_id, runtime_id)
                    .await
                    .map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                (r.data, r.message)
            }
            Action::CaptureScreen {
                monitor,
                window_id,
                region,
            } => {
                let frame = self
                    .backend
                    .capture_screen(&CaptureRequest {
                        monitor: *monitor,
                        window_id: *window_id,
                        region: *region,
                    })
                    .await
                    .map_err(map_platform)?;
                (
                    serde_json::json!({
                        "width": frame.width,
                        "height": frame.height,
                        "scaleFactor": frame.scale_factor,
                        "monitorId": frame.monitor_id,
                        "windowId": frame.window_id,
                        "originX": frame.origin_x,
                        "originY": frame.origin_y,
                        "contentHash": frame.content_hash,
                        "capturedAtUnixMs": frame.captured_at_unix_ms,
                    }),
                    format!("captured {}x{} frame", frame.width, frame.height),
                )
            }
            Action::OcrScreen {
                monitor,
                window_id,
                region,
            } => {
                let reader = self.screen_reader.as_ref().ok_or_else(|| {
                    ExecError::Unsupported(
                        "no OCR engine configured; install Tesseract or enable Windows OCR".into(),
                    )
                })?;
                let frame = self
                    .backend
                    .capture_screen(&CaptureRequest {
                        monitor: *monitor,
                        window_id: *window_id,
                        region: *region,
                    })
                    .await
                    .map_err(map_platform)?;
                let text = reader.read(&frame).await.map_err(ExecError::Platform)?;
                let count = text.blocks.len();
                (
                    serde_json::to_value(&text).unwrap_or_default(),
                    format!(
                        "OCR extracted {} characters in {count} blocks",
                        text.text.chars().count()
                    ),
                )
            }
            Action::LocateVisual { target } => {
                let reader = self
                    .screen_reader
                    .as_ref()
                    .filter(|r| r.visual_locator_enabled())
                    .ok_or_else(|| {
                        ExecError::Unsupported("local visual locator is not enabled".into())
                    })?;
                let bus = self.events.as_ref().ok_or_else(|| {
                    ExecError::Unsupported("visual guidance requires an overlay event bus".into())
                })?;
                let active = self.backend.active_window().await.map_err(map_platform)?;
                let window_id = active.as_ref().map(|window| window.id);
                let request = CaptureRequest {
                    window_id,
                    ..Default::default()
                };
                let before = self
                    .backend
                    .capture_screen(&request)
                    .await
                    .map_err(map_platform)?;
                let point = reader
                    .locate_visual(&before, target)
                    .await
                    .map_err(ExecError::Platform)?;
                if !reader.visual_locator_enabled() {
                    return Err(ExecError::Cancelled(
                        "local visual locator was disabled".into(),
                    ));
                }
                // Check the foreground and nearby pixels again after inference.
                let current_window = self.backend.active_window().await.map_err(map_platform)?;
                let after = self
                    .backend
                    .capture_screen(&request)
                    .await
                    .map_err(map_platform)?;
                if current_window.as_ref().map(|window| window.id) != window_id
                    || !unchanged_target_patch(&before, &after, &point)
                {
                    return Err(ExecError::Verification(
                        "visual target changed while being located".into(),
                    ));
                }
                // Coordinates are deliberately not returned to the planner. The
                // user can see the estimated point, but there is no click tool
                // bound to this unverified prediction.
                bus.publish(CompanionEvent::ScreenAnnotation {
                    annotation: Some(companion_protocol::ScreenAnnotation {
                        id: companion_protocol::new_id("visual-highlight"),
                        shape: "circle".into(),
                        points: vec![companion_protocol::AnnotationPoint::new(
                            f64::from(point.x),
                            f64::from(point.y),
                        )],
                        radius: Some(19.0),
                        text: None,
                        label: None,
                        color: Some("#9dbefe".into()),
                        stroke_width: Some(3.0),
                        keep: false,
                        created_at_unix_ms: now_unix_ms(),
                    }),
                    remove_id: None,
                    clear: false,
                });
                (
                    serde_json::json!({ "highlighted": true, "source": "local_visual_model", "estimated": true }),
                    "Estimated target highlighted for the user; no input was executed".into(),
                )
            }
            Action::Click {
                x,
                y,
                button,
                count,
            } => {
                let r = self
                    .backend
                    .click(*x, *y, *button, *count)
                    .await
                    .map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                (r.data, r.message)
            }
            Action::MovePointer { x, y } => {
                let r = self
                    .backend
                    .move_pointer(*x, *y)
                    .await
                    .map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                (r.data, r.message)
            }
            Action::TypeText { text } => {
                let r = self.backend.type_text(text).await.map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                (r.data, r.message)
            }
            Action::PressKeys { keys } => {
                let r = self.backend.press_keys(keys).await.map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                (r.data, r.message)
            }
            Action::Scroll {
                x,
                y,
                delta_x,
                delta_y,
            } => {
                let r = self
                    .backend
                    .scroll(*x, *y, *delta_x, *delta_y)
                    .await
                    .map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                (r.data, r.message)
            }
            Action::Drag {
                from_x,
                from_y,
                to_x,
                to_y,
            } => {
                let r = self
                    .backend
                    .drag(*from_x, *from_y, *to_x, *to_y)
                    .await
                    .map_err(map_platform)?;
                if !r.ok {
                    return Err(ExecError::Platform(r.message));
                }
                (r.data, r.message)
            }
            Action::Speak { .. } | Action::Guide { .. } => {
                return Err(ExecError::Unsupported(
                    "speech and guidance are handled by the voice and guide subsystems".into(),
                ));
            }
            other => {
                return Err(ExecError::Unsupported(format!(
                    "action '{}' has no built-in executor",
                    other.category().as_str()
                )));
            }
        };
        Ok(result)
    }
}

enum ExecError {
    ContextChanged(String),
    Platform(String),
    Unsupported(String),
    Verification(String),
    Timeout(u64),
    Cancelled(String),
}
