use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex, RwLock};

use companion_protocol::{TaskBudget, TaskId, TaskInfo, TaskState, TaskTransition};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::state::{TaskError, TaskMachine};

/// Thread-safe handle to one task. The generation is protected by the same
/// mutex as the state so checking validity and executing an action can be
/// coordinated without races.
pub struct TaskHandle {
    machine: Mutex<TaskMachine>,
    cancellation: CancellationToken,
}

impl std::fmt::Debug for TaskHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TaskHandle")
            .field("cancelled", &self.cancellation.is_cancelled())
            .finish_non_exhaustive()
    }
}

impl TaskHandle {
    fn new(machine: TaskMachine) -> Self {
        Self {
            machine: Mutex::new(machine),
            cancellation: CancellationToken::new(),
        }
    }

    pub async fn id(&self) -> TaskId {
        self.machine.lock().await.id().to_string()
    }

    pub async fn state(&self) -> TaskState {
        self.machine.lock().await.state()
    }

    pub async fn generation(&self) -> u64 {
        self.machine.lock().await.generation()
    }

    pub async fn info(&self) -> TaskInfo {
        self.machine.lock().await.info()
    }

    pub async fn budget(&self) -> TaskBudget {
        self.machine.lock().await.budget().clone()
    }

    pub fn cancellation(&self) -> CancellationToken {
        self.cancellation.clone()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancellation.is_cancelled()
    }

    pub async fn transition(&self, input: TaskTransition) -> Result<TaskState, TaskError> {
        let mut machine = self.machine.lock().await;
        let result = machine.apply(input);
        if result.is_ok() {
            let state = machine.state();
            if matches!(
                state,
                TaskState::Cancelled | TaskState::Interrupted | TaskState::Failed
            ) {
                self.cancellation.cancel();
            }
        }
        result
    }

    pub async fn record_step(&self) -> Result<u32, TaskError> {
        self.machine.lock().await.record_step()
    }

    pub async fn record_action(&self) -> Result<u32, TaskError> {
        self.machine.lock().await.record_action()
    }
}

/// Registry of tasks with one active "live" task at a time.
///
/// Starting a new live objective interrupts and cancels the previous one, and
/// cancelling bumps its generation so in-flight plans become stale.
pub struct TaskRegistry {
    tasks: RwLock<HashMap<TaskId, Arc<TaskHandle>>>,
    active: StdMutex<Option<TaskId>>,
}

impl Default for TaskRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskRegistry {
    pub fn new() -> Self {
        Self {
            tasks: RwLock::new(HashMap::new()),
            active: StdMutex::new(None),
        }
    }

    pub fn create(&self, session_id: &str, objective: &str, budget: TaskBudget) -> Arc<TaskHandle> {
        let machine = TaskMachine::new(session_id, objective, budget);
        let id = machine.id().to_string();
        let handle = Arc::new(TaskHandle::new(machine));
        self.tasks
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, handle.clone());
        handle
    }

    pub fn get(&self, task_id: &str) -> Option<Arc<TaskHandle>> {
        self.tasks
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(task_id)
            .cloned()
    }

    pub fn active(&self) -> Option<Arc<TaskHandle>> {
        let active = self
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()?;
        self.get(&active)
    }

    pub async fn set_active(&self, handle: &Arc<TaskHandle>) {
        let id = handle.id().await;
        *self.active.lock().unwrap_or_else(|e| e.into_inner()) = Some(id);
    }

    /// Interrupt the active task (if any) and start a new active task.
    pub async fn interrupt_and_start(
        &self,
        session_id: &str,
        objective: &str,
        budget: TaskBudget,
        reason: &str,
    ) -> Arc<TaskHandle> {
        if let Some(previous) = self.active() {
            let state = previous.state().await;
            if !state.is_terminal() {
                if state == TaskState::Interrupted {
                    let _ = previous
                        .transition(TaskTransition::Cancel {
                            reason: reason.to_string(),
                        })
                        .await;
                } else {
                    let _ = previous
                        .transition(TaskTransition::Interrupt {
                            reason: reason.to_string(),
                        })
                        .await;
                }
            }
        }
        let handle = self.create(session_id, objective, budget);
        self.set_active(&handle).await;
        handle
    }

    pub async fn cancel(&self, task_id: &str, reason: &str) -> Result<TaskState, TaskError> {
        let handle = self
            .get(task_id)
            .ok_or_else(|| TaskError::NotFound(task_id.to_string()))?;
        let result = handle
            .transition(TaskTransition::Cancel {
                reason: reason.to_string(),
            })
            .await;
        self.active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take_if(|id| id == task_id);
        result
    }

    pub async fn cancel_active(&self, reason: &str) -> Option<(TaskId, u64)> {
        let handle = self.active()?;
        let id = handle.id().await;
        let _ = handle
            .transition(TaskTransition::Cancel {
                reason: reason.to_string(),
            })
            .await;
        let generation = handle.generation().await;
        *self.active.lock().unwrap_or_else(|e| e.into_inner()) = None;
        Some((id, generation))
    }

    /// Validate that an action envelope belongs to the current generation of a
    /// task that is actually executing and not cancelled.
    pub async fn validate_action(
        &self,
        task_id: &str,
        generation: u64,
        expected_state: TaskState,
    ) -> Result<Arc<TaskHandle>, TaskError> {
        let handle = self
            .get(task_id)
            .ok_or_else(|| TaskError::NotFound(task_id.to_string()))?;
        let machine = handle.machine.lock().await;
        // Generation is checked first so obsolete plans are reported as stale
        // even after the task was interrupted or cancelled.
        if machine.generation() != generation {
            return Err(TaskError::StaleGeneration {
                expected: machine.generation(),
                got: generation,
            });
        }
        if handle.is_cancelled() {
            return Err(TaskError::Cancelled(
                "task cancellation token is set".into(),
            ));
        }
        if machine.state().is_terminal() {
            return Err(TaskError::Terminal(machine.state()));
        }
        if machine.state() != expected_state {
            return Err(TaskError::InvalidState(format!(
                "expected {expected_state:?}, task is {:?}",
                machine.state()
            )));
        }
        drop(machine);
        Ok(handle.clone())
    }

    pub async fn list(&self) -> Vec<TaskInfo> {
        let handles: Vec<Arc<TaskHandle>> = self
            .tasks
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        let mut infos = Vec::with_capacity(handles.len());
        for h in handles {
            infos.push(h.info().await);
        }
        infos.sort_by_key(|i| i.created_at_unix_ms);
        infos
    }

    pub async fn clear_terminal(&self) -> usize {
        let handles: Vec<(TaskId, Arc<TaskHandle>)> = self
            .tasks
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut remove = Vec::new();
        for (id, h) in handles {
            if h.state().await.is_terminal() {
                remove.push(id);
            }
        }
        let mut tasks = self.tasks.write().unwrap_or_else(|e| e.into_inner());
        for id in &remove {
            tasks.remove(id);
        }
        remove.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use companion_protocol::TaskBudget;

    #[tokio::test]
    async fn creating_and_transitioning_task_works() {
        let registry = TaskRegistry::new();
        let h = registry.create("ses", "open browser", TaskBudget::default());
        let id = h.id().await;
        assert_eq!(h.state().await, TaskState::Created);
        h.transition(TaskTransition::BeginObservation)
            .await
            .unwrap();
        assert_eq!(h.state().await, TaskState::Observing);
        assert!(registry.get(&id).is_some());
        assert_eq!(registry.list().await.len(), 1);
    }

    #[tokio::test]
    async fn cancel_bumps_generation_and_invalidates_inflight_action() {
        let registry = TaskRegistry::new();
        let h = registry
            .interrupt_and_start("ses", "task one", TaskBudget::default(), "")
            .await;
        let id = h.id().await;
        h.transition(TaskTransition::BeginObservation)
            .await
            .unwrap();
        h.transition(TaskTransition::BeginPlanning).await.unwrap();
        h.transition(TaskTransition::RequestPermission)
            .await
            .unwrap();
        h.transition(TaskTransition::PermissionGranted)
            .await
            .unwrap();
        let gen = h.generation().await;
        assert_eq!(h.state().await, TaskState::Executing);
        assert!(registry
            .validate_action(&id, gen, TaskState::Executing)
            .await
            .is_ok());

        let new_state = registry.cancel(&id, "user pressed stop").await.unwrap();
        assert_eq!(new_state, TaskState::Cancelled);
        let err = registry
            .validate_action(&id, gen, TaskState::Executing)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            TaskError::Cancelled(_) | TaskError::StaleGeneration { .. }
        ));
        assert!(h.is_cancelled());
    }

    #[tokio::test]
    async fn interrupting_before_cancel_yields_stale_generation() {
        let registry = TaskRegistry::new();
        let h = registry.create("ses", "task", TaskBudget::default());
        let id = h.id().await;
        h.transition(TaskTransition::BeginObservation)
            .await
            .unwrap();
        h.transition(TaskTransition::BeginPlanning).await.unwrap();
        h.transition(TaskTransition::BeginExecution).await.unwrap();
        let old_gen = h.generation().await;
        h.transition(TaskTransition::Interrupt {
            reason: "wait, use downloads".into(),
        })
        .await
        .unwrap();
        let err = registry
            .validate_action(&id, old_gen, TaskState::Executing)
            .await
            .unwrap_err();
        assert!(matches!(err, TaskError::StaleGeneration { .. }));
    }

    #[tokio::test]
    async fn new_objective_interrupts_previous_active_task() {
        let registry = TaskRegistry::new();
        let first = registry
            .interrupt_and_start("ses", "find cv in documents", TaskBudget::default(), "")
            .await;
        first
            .transition(TaskTransition::BeginObservation)
            .await
            .unwrap();
        first
            .transition(TaskTransition::BeginPlanning)
            .await
            .unwrap();
        first
            .transition(TaskTransition::BeginExecution)
            .await
            .unwrap();
        let first_id = first.id().await;
        let first_gen = first.generation().await;

        let second = registry
            .interrupt_and_start(
                "ses",
                "search in downloads instead",
                TaskBudget::default(),
                "new objective from user",
            )
            .await;
        assert_eq!(first.state().await, TaskState::Interrupted);
        assert!(first.is_cancelled());
        assert!(first.generation().await > first_gen);
        let stale = registry
            .validate_action(&first_id, first_gen, TaskState::Executing)
            .await
            .unwrap_err();
        assert!(matches!(
            stale,
            TaskError::StaleGeneration { .. } | TaskError::Cancelled(_)
        ));
        assert_eq!(second.state().await, TaskState::Created);
        assert_eq!(registry.active().unwrap().id().await, second.id().await);
        let _ = second.id().await;
    }

    #[tokio::test]
    async fn action_requires_executing_state() {
        let registry = TaskRegistry::new();
        let h = registry.create("ses", "x", TaskBudget::default());
        let id = h.id().await;
        h.transition(TaskTransition::BeginObservation)
            .await
            .unwrap();
        let gen = h.generation().await;
        let err = registry
            .validate_action(&id, gen, TaskState::Executing)
            .await
            .unwrap_err();
        assert!(matches!(err, TaskError::InvalidState(_)));
    }
}
