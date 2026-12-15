# Benchmarks

- `opendive bench latency --iterations 500 [--json]` - reproducible local
  latency microbenchmarks (see `docs/development/BENCHMARKS.md`).
- `opendive bench daily [--json]` - runs the deterministic, safety, security
  and privacy scenarios of `daily-tasks.md` on the mock backend and reports
  model-dependent scenarios as partial/blocked when no planner model quota is
  available. Exits non-zero if any automated scenario fails.
- `opendive bench external [--suite osworld|windowsagentarena] [--tasks file] [--json]` -
  minimal action-bridge harness for OSWorld/WindowsAgentArena-shaped task JSON
  and scripted OSWorld `computer_13` `agent_actions` traces; lowers them to
  OpenDive typed actions and runs them through the Executor on the mock backend.
  It is a protocol smoke harness, **not** an official benchmark score; tasks
  without a trace are reported as blocked. See `external/README.md`.
- `daily-tasks.md` - OpenDive's own suite of everyday tasks with verification
  criteria.
- `external/` - external benchmark harness docs and smoke tasks.
- `results/` - recorded results with environment details.
