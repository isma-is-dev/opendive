use std::collections::HashMap;
use std::time::{Duration, Instant};

use companion_protocol::TaskBudget;

use crate::state::TaskError;

/// Tracks step/action budgets, consecutive failures and repeated cycles.
///
/// The fingerprint passed to [`ProgressTracker::record_action`] should combine
/// the observation state and the action attempted. If the same cycle repeats
/// without progress the tracker reports a loop; if failures accumulate without
/// any progress it reports a stall. A model never gets to declare progress on
/// its own: the executor/verifier decides whether an action progressed.
#[derive(Debug)]
pub struct ProgressTracker {
    max_steps: u32,
    max_actions: u32,
    max_duration: Duration,
    max_consecutive_failures: u32,
    max_repeated_cycles: u32,
    started: Instant,
    steps: u32,
    actions: u32,
    consecutive_failures: u32,
    cycles: HashMap<String, u32>,
}

impl ProgressTracker {
    pub fn new(budget: &TaskBudget) -> Self {
        Self {
            max_steps: budget.max_steps,
            max_actions: budget.max_actions,
            max_duration: Duration::from_millis(budget.max_duration_ms),
            max_consecutive_failures: budget.max_consecutive_failures.max(1),
            max_repeated_cycles: budget.max_repeated_cycles.max(2),
            started: Instant::now(),
            steps: 0,
            actions: 0,
            consecutive_failures: 0,
            cycles: HashMap::new(),
        }
    }

    pub fn from_budget(budget: &TaskBudget) -> Self {
        Self::new(budget)
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn steps(&self) -> u32 {
        self.steps
    }

    pub fn actions(&self) -> u32 {
        self.actions
    }

    /// Returns a reason if the task has exceeded its time budget.
    pub fn time_exceeded(&self) -> Option<String> {
        if self.elapsed() > self.max_duration {
            Some(format!(
                "task exceeded time budget of {} ms",
                self.max_duration.as_millis()
            ))
        } else {
            None
        }
    }

    /// Record a planning/observation step and enforce the step budget.
    pub fn record_step(&mut self) -> Result<u32, TaskError> {
        if let Some(reason) = self.time_exceeded() {
            return Err(TaskError::BudgetExceeded(reason));
        }
        if self.steps >= self.max_steps {
            return Err(TaskError::BudgetExceeded(format!(
                "step budget of {} exhausted",
                self.max_steps
            )));
        }
        self.steps += 1;
        Ok(self.steps)
    }

    /// Record an executed action. `progressed` must only be true when the
    /// verifier observed a meaningful change towards the objective.
    pub fn record_action(&mut self, fingerprint: &str, progressed: bool) -> Result<u32, TaskError> {
        if let Some(reason) = self.time_exceeded() {
            return Err(TaskError::BudgetExceeded(reason));
        }
        if self.actions >= self.max_actions {
            return Err(TaskError::BudgetExceeded(format!(
                "action budget of {} exhausted",
                self.max_actions
            )));
        }
        self.actions += 1;
        if progressed {
            self.consecutive_failures = 0;
            self.cycles.clear();
            return Ok(self.actions);
        }
        self.consecutive_failures += 1;
        let count = self.cycles.entry(fingerprint.to_string()).or_insert(0);
        *count += 1;
        if *count >= self.max_repeated_cycles {
            return Err(TaskError::LoopDetected(format!(
                "the same action in the same state repeated {count} times without progress"
            )));
        }
        if self.consecutive_failures >= self.max_consecutive_failures {
            return Err(TaskError::Stalled(format!(
                "{} consecutive actions did not make progress",
                self.consecutive_failures
            )));
        }
        Ok(self.actions)
    }

    /// Record progress observed outside an action (e.g. user intervened).
    pub fn record_progress(&mut self) {
        self.consecutive_failures = 0;
        self.cycles.clear();
    }

    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget() -> TaskBudget {
        TaskBudget {
            max_steps: 3,
            max_actions: 10,
            max_duration_ms: 60_000,
            max_consecutive_failures: 4,
            max_repeated_cycles: 3,
            action_timeout_ms: 5_000,
            confirmation_timeout_ms: 5_000,
        }
    }

    #[test]
    fn step_budget_is_enforced() {
        let mut p = ProgressTracker::new(&budget());
        assert_eq!(p.record_step().unwrap(), 1);
        assert_eq!(p.record_step().unwrap(), 2);
        assert_eq!(p.record_step().unwrap(), 3);
        assert!(matches!(p.record_step(), Err(TaskError::BudgetExceeded(_))));
    }

    #[test]
    fn repeated_identical_cycle_is_detected_as_loop() {
        let mut p = ProgressTracker::new(&budget());
        let fp = "obs1:click(10,20)";
        assert!(p.record_action(fp, false).is_ok());
        assert!(p.record_action(fp, false).is_ok());
        let err = p.record_action(fp, false).unwrap_err();
        assert!(matches!(err, TaskError::LoopDetected(_)));
    }

    #[test]
    fn progress_resets_failure_and_loop_state() {
        let mut p = ProgressTracker::new(&budget());
        p.record_action("a", false).unwrap();
        p.record_action("a", false).unwrap();
        p.record_action("a", true).unwrap();
        assert_eq!(p.consecutive_failures(), 0);
        p.record_action("a", false).unwrap();
        p.record_action("a", false).unwrap();
        assert!(p.record_action("a", true).is_ok());
    }

    #[test]
    fn consecutive_failures_with_different_actions_stall() {
        let mut p = ProgressTracker::new(&budget());
        p.record_action("a", false).unwrap();
        p.record_action("b", false).unwrap();
        p.record_action("c", false).unwrap();
        let err = p.record_action("d", false).unwrap_err();
        assert!(matches!(err, TaskError::Stalled(_)));
    }

    #[test]
    fn time_budget_is_enforced() {
        let mut b = budget();
        b.max_duration_ms = 0;
        let mut p = ProgressTracker::new(&b);
        std::thread::sleep(Duration::from_millis(2));
        assert!(matches!(
            p.record_action("x", true),
            Err(TaskError::BudgetExceeded(_))
        ));
    }
}
