# ADR-0005: Central permission engine + generation-based task lifecycle

- Status: accepted (2026-12-15)
- Context: Blueprint requires explicit state machines, no stale actions,
  model-independent authorization and confirmations.
- Decision: `companion-security` owns policy, grants, confirmations bound to
  action SHA-256 digests, always-blocked categories and emergency latch.
  `companion-task` owns the validated state machine, generation counters,
  cancellation tokens and progress/loop tracker. `companion-computer` is the
  only execution gateway and re-validates everything. Planning and model code
  never call platform APIs directly.
- Consequences: clear audit trail, testable invariants, slight overhead per
  action (one policy check and optional freshness capture), mitigated by
  deterministic level-0 fast paths.