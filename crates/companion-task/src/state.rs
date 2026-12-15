use companion_protocol::{
    new_task_id, now_unix_ms, TaskBudget, TaskInfo, TaskState, TaskTransition,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum TaskError {
    #[error("invalid transition from {from:?} with {input:?}")]
    InvalidTransition { from: TaskState, input: String },
    #[error("task is already in terminal state {0:?}")]
    Terminal(TaskState),
    #[error("task cancelled: {0}")]
    Cancelled(String),
    #[error("task interrupted: {0}")]
    Interrupted(String),
    #[error("stale generation: expected generation {expected}, got {got}")]
    StaleGeneration { expected: u64, got: u64 },
    #[error("task not found: {0}")]
    NotFound(String),
    #[error("action budget exceeded: {0}")]
    BudgetExceeded(String),
    #[error("loop detected: {0}")]
    LoopDetected(String),
    #[error("no progress: {0}")]
    Stalled(String),
    #[error("invalid state for operation: {0}")]
    InvalidState(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StateChange {
    pub from: TaskState,
    pub to: TaskState,
    pub detail: String,
    pub at_unix_ms: u64,
    pub generation: u64,
}

/// Pure task state machine. No I/O, no clocks other than timestamps.
#[derive(Debug, Clone)]
pub struct TaskMachine {
    id: String,
    session_id: String,
    objective: String,
    state: TaskState,
    generation: u64,
    paused_from: Option<TaskState>,
    steps: u32,
    actions_executed: u32,
    last_error: Option<String>,
    summary: Option<String>,
    budget: TaskBudget,
    created_at_unix_ms: u64,
    updated_at_unix_ms: u64,
    history: Vec<StateChange>,
}

impl TaskMachine {
    pub fn new(
        session_id: impl Into<String>,
        objective: impl Into<String>,
        budget: TaskBudget,
    ) -> Self {
        let now = now_unix_ms();
        Self {
            id: new_task_id(),
            session_id: session_id.into(),
            objective: objective.into(),
            state: TaskState::Created,
            generation: 0,
            paused_from: None,
            steps: 0,
            actions_executed: 0,
            last_error: None,
            summary: None,
            budget,
            created_at_unix_ms: now,
            updated_at_unix_ms: now,
            history: Vec::new(),
        }
    }

    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn state(&self) -> TaskState {
        self.state
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn paused_from(&self) -> Option<TaskState> {
        self.paused_from
    }

    pub fn budget(&self) -> &TaskBudget {
        &self.budget
    }

    pub fn history(&self) -> &[StateChange] {
        &self.history
    }

    pub fn info(&self) -> TaskInfo {
        TaskInfo {
            id: self.id.clone(),
            session_id: self.session_id.clone(),
            objective: self.objective.clone(),
            state: self.state,
            generation: self.generation,
            created_at_unix_ms: self.created_at_unix_ms,
            updated_at_unix_ms: self.updated_at_unix_ms,
            steps: self.steps,
            actions_executed: self.actions_executed,
            last_error: self.last_error.clone(),
            summary: self.summary.clone(),
        }
    }

    pub fn record_step(&mut self) -> Result<u32, TaskError> {
        if self.state.is_terminal() {
            return Err(TaskError::Terminal(self.state));
        }
        if self.steps >= self.budget.max_steps {
            return Err(TaskError::BudgetExceeded(format!(
                "step budget of {} exhausted",
                self.budget.max_steps
            )));
        }
        self.steps += 1;
        self.updated_at_unix_ms = now_unix_ms();
        Ok(self.steps)
    }

    pub fn record_action(&mut self) -> Result<u32, TaskError> {
        if self.state.is_terminal() {
            return Err(TaskError::Terminal(self.state));
        }
        if self.actions_executed >= self.budget.max_actions {
            return Err(TaskError::BudgetExceeded(format!(
                "action budget of {} exhausted",
                self.budget.max_actions
            )));
        }
        self.actions_executed += 1;
        self.updated_at_unix_ms = now_unix_ms();
        Ok(self.actions_executed)
    }

    /// Validate and apply a transition. Rejects everything once terminal.
    pub fn apply(&mut self, input: TaskTransition) -> Result<TaskState, TaskError> {
        let from = self.state;
        if from.is_terminal() {
            return Err(TaskError::Terminal(from));
        }

        let (to, detail, bump_generation) = match (&from, &input) {
            // Universal cancellation paths
            (_, TaskTransition::Cancel { reason }) => (TaskState::Cancelled, reason.clone(), true),
            (_, TaskTransition::Interrupt { reason }) => {
                (TaskState::Interrupted, reason.clone(), true)
            }
            (_, TaskTransition::Fail { reason }) => (TaskState::Failed, reason.clone(), false),

            // Created
            (TaskState::Created, TaskTransition::BeginObservation) => {
                (TaskState::Observing, "observation started".into(), false)
            }
            (TaskState::Created, TaskTransition::Pause) => {
                (TaskState::Paused, "paused".into(), false)
            }
            (TaskState::Created, TaskTransition::Complete { summary }) => {
                (TaskState::Completed, summary.clone(), false)
            }

            // Observing
            (TaskState::Observing, TaskTransition::BeginPlanning) => {
                (TaskState::Planning, "planning".into(), false)
            }
            (TaskState::Observing, TaskTransition::BeginObservation) => {
                (TaskState::Observing, "re-observing".into(), false)
            }
            (TaskState::Observing, TaskTransition::Pause) => {
                (TaskState::Paused, "paused".into(), false)
            }
            (TaskState::Observing, TaskTransition::Complete { summary }) => {
                (TaskState::Completed, summary.clone(), false)
            }

            // Planning
            (TaskState::Planning, TaskTransition::RequestPermission) => (
                TaskState::AwaitingPermission,
                "confirmation required".into(),
                false,
            ),
            (TaskState::Planning, TaskTransition::BeginExecution) => {
                (TaskState::Executing, "executing action".into(), false)
            }
            (TaskState::Planning, TaskTransition::BeginObservation) => {
                (TaskState::Observing, "re-observing".into(), false)
            }
            (TaskState::Planning, TaskTransition::Pause) => {
                (TaskState::Paused, "paused".into(), false)
            }
            (TaskState::Planning, TaskTransition::Complete { summary }) => {
                (TaskState::Completed, summary.clone(), false)
            }

            // AwaitingPermission
            (TaskState::AwaitingPermission, TaskTransition::PermissionGranted) => {
                (TaskState::Executing, "permission granted".into(), false)
            }
            (TaskState::AwaitingPermission, TaskTransition::PermissionDenied) => {
                (TaskState::Planning, "permission denied".into(), false)
            }
            (TaskState::AwaitingPermission, TaskTransition::RequestReplan { reason }) => {
                (TaskState::Planning, reason.clone(), false)
            }
            (TaskState::AwaitingPermission, TaskTransition::Pause) => {
                (TaskState::Paused, "paused".into(), false)
            }

            // Executing
            (TaskState::Executing, TaskTransition::BeginVerification) => {
                (TaskState::Verifying, "verifying result".into(), false)
            }

            // Verifying
            (TaskState::Verifying, TaskTransition::VerificationPassed) => {
                (TaskState::Observing, "verification passed".into(), false)
            }
            (TaskState::Verifying, TaskTransition::VerificationFailed { reason }) => (
                TaskState::Planning,
                format!("verification failed: {reason}"),
                false,
            ),
            (TaskState::Verifying, TaskTransition::RequestReplan { reason }) => {
                (TaskState::Planning, reason.clone(), false)
            }
            (TaskState::Verifying, TaskTransition::BeginPlanning) => {
                (TaskState::Planning, "planning".into(), false)
            }

            // Paused
            (TaskState::Paused, TaskTransition::Resume) => {
                let to = self.paused_from.unwrap_or(TaskState::Observing);
                (to, "resumed".into(), false)
            }

            // Interrupted
            (TaskState::Interrupted, TaskTransition::NewObjective) => {
                (TaskState::Observing, "new objective".into(), false)
            }

            _ => {
                return Err(TaskError::InvalidTransition {
                    from,
                    input: format!("{input:?}"),
                });
            }
        };

        let now = now_unix_ms();
        if bump_generation {
            self.generation = self.generation.wrapping_add(1);
        }
        if to == TaskState::Paused {
            self.paused_from = Some(from);
        }
        if from == TaskState::Paused {
            self.paused_from = None;
        }
        if let TaskTransition::Fail { reason } = &input {
            self.last_error = Some(reason.clone());
        }
        if let TaskTransition::Cancel { reason } = &input {
            self.last_error = Some(reason.clone());
        }
        if let TaskTransition::Complete { summary } = &input {
            self.summary = Some(summary.clone());
        }
        self.state = to;
        self.updated_at_unix_ms = now;
        self.history.push(StateChange {
            from,
            to,
            detail: detail.clone(),
            at_unix_ms: now,
            generation: self.generation,
        });
        Ok(to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use companion_protocol::TaskBudget;

    fn machine() -> TaskMachine {
        TaskMachine::new("ses_1", "open notepad", TaskBudget::default())
    }

    #[test]
    fn happy_path_reaches_completed() {
        let mut m = machine();
        assert_eq!(m.state(), TaskState::Created);
        assert_eq!(
            m.apply(TaskTransition::BeginObservation).unwrap(),
            TaskState::Observing
        );
        assert_eq!(
            m.apply(TaskTransition::BeginPlanning).unwrap(),
            TaskState::Planning
        );
        assert_eq!(
            m.apply(TaskTransition::RequestPermission).unwrap(),
            TaskState::AwaitingPermission
        );
        assert_eq!(
            m.apply(TaskTransition::PermissionGranted).unwrap(),
            TaskState::Executing
        );
        assert_eq!(
            m.apply(TaskTransition::BeginVerification).unwrap(),
            TaskState::Verifying
        );
        assert_eq!(
            m.apply(TaskTransition::VerificationPassed).unwrap(),
            TaskState::Observing
        );
        assert_eq!(
            m.apply(TaskTransition::Complete {
                summary: "done".into()
            })
            .unwrap(),
            TaskState::Completed
        );
        assert!(m.state().is_terminal());
        assert_eq!(m.info().summary.as_deref(), Some("done"));
        assert!(m.apply(TaskTransition::BeginObservation).is_err());
    }

    #[test]
    fn invalid_transitions_are_rejected() {
        let mut m = machine();
        let err = m.apply(TaskTransition::BeginExecution).unwrap_err();
        assert!(matches!(err, TaskError::InvalidTransition { .. }));
        assert_eq!(m.state(), TaskState::Created);
        m.apply(TaskTransition::BeginObservation).unwrap();
        assert!(m.apply(TaskTransition::PermissionGranted).is_err());
    }

    #[test]
    fn cancel_and_interrupt_bump_generation_and_are_terminal_only_for_cancel() {
        let mut m = machine();
        m.apply(TaskTransition::BeginObservation).unwrap();
        let g0 = m.generation();
        m.apply(TaskTransition::Interrupt {
            reason: "user spoke".into(),
        })
        .unwrap();
        assert_eq!(m.state(), TaskState::Interrupted);
        assert_eq!(m.generation(), g0 + 1);
        m.apply(TaskTransition::NewObjective).unwrap();
        assert_eq!(m.state(), TaskState::Observing);
        assert_eq!(m.generation(), g0 + 1);
        m.apply(TaskTransition::Cancel {
            reason: "stop".into(),
        })
        .unwrap();
        assert_eq!(m.state(), TaskState::Cancelled);
        assert_eq!(m.generation(), g0 + 2);
        assert!(m.apply(TaskTransition::NewObjective).is_err());
    }

    #[test]
    fn pause_and_resume_restore_previous_state() {
        let mut m = machine();
        m.apply(TaskTransition::BeginObservation).unwrap();
        m.apply(TaskTransition::BeginPlanning).unwrap();
        m.apply(TaskTransition::Pause).unwrap();
        assert_eq!(m.state(), TaskState::Paused);
        assert!(m.apply(TaskTransition::BeginExecution).is_err());
        m.apply(TaskTransition::Resume).unwrap();
        assert_eq!(m.state(), TaskState::Planning);
        assert_eq!(m.paused_from(), None);
    }

    #[test]
    fn verification_failure_replans() {
        let mut m = machine();
        m.apply(TaskTransition::BeginObservation).unwrap();
        m.apply(TaskTransition::BeginPlanning).unwrap();
        m.apply(TaskTransition::BeginExecution).unwrap();
        m.apply(TaskTransition::BeginVerification).unwrap();
        assert_eq!(
            m.apply(TaskTransition::VerificationFailed {
                reason: "dialog appeared".into()
            })
            .unwrap(),
            TaskState::Planning
        );
        assert!(m
            .history()
            .last()
            .unwrap()
            .detail
            .contains("dialog appeared"));
    }

    #[test]
    fn step_and_action_budgets_are_enforced() {
        let mut m = TaskMachine::new(
            "ses",
            "x",
            TaskBudget {
                max_steps: 2,
                max_actions: 1,
                ..Default::default()
            },
        );
        m.apply(TaskTransition::BeginObservation).unwrap();
        assert_eq!(m.record_step().unwrap(), 1);
        assert_eq!(m.record_step().unwrap(), 2);
        assert!(matches!(m.record_step(), Err(TaskError::BudgetExceeded(_))));
        assert_eq!(m.record_action().unwrap(), 1);
        assert!(matches!(
            m.record_action(),
            Err(TaskError::BudgetExceeded(_))
        ));
    }
}
