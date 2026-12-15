# Benchmarks

Benchmarks measure **OpenDive's own local primitives and tasks**. They are not
a comparison with any commercial assistant unless explicitly stated, and
results are machine-specific.

## Microbenchmark: local primitives

```bash
opendive bench latency --iterations 500
opendive bench latency --iterations 500 --json
```

Measures, in-process, per-operation latency (P50/P95/P99 in microseconds):

- `intent_parse` — deterministic ES/EN command router
- `permission_authorize` — policy evaluation for a confirmation-required action
- `task_transitions` — state machine transitions
- `injection_scan` — heuristic prompt-injection pattern scan
- `emergency_match` — local voice emergency phrase matcher
- `runtime_open_ms_p50` — opening the runtime with the mock backend (config +
  SQLite schema + registry + plugin scan; excludes model loads)

Example recorded run: `benchmarks/results/2026-12-15-windows-mock.md`.

## Task benchmark: everyday tasks (own suite)

See `benchmarks/daily-tasks.md`. It defines deterministic and planner tasks
with verification criteria. Run them manually or via the CLI/desktop app and
record results with hardware, OS, model, quantization and profile. Do not
report only favourable tasks; failures must be listed.

Automated runner (deterministic/safety/privacy scenarios on the mock backend):

```bash
opendive bench daily
opendive bench daily --json
```

It covers D1-D5, D9-D12 and D14 automatically, reports D8/D13 as partial with
the automated tests that cover their mechanisms, and reports model-dependent
planner tasks (D6, D7, live Guide) as blocked when no planner model/quota is
available. It exits non-zero if any automated scenario fails. Recorded run:
`benchmarks/results/2026-12-15-daily-tasks-windows-mock.md`.

## External benchmarks (planned / not yet run)

- **OSWorld / OSWorld 2.0** — real desktop tasks in VMs; requires adapting
  OpenDive's action API to the benchmark harness (pending).
- **WindowsAgentArena** — Windows VM benchmark; pending.
- **Grounding benchmarks** (ScreenSpot-Pro etc.) — apply to the chosen local
  VLM grounder, not to OpenDive itself.

We do not claim parity with any proprietary product and have not run
comparable external benchmarks yet.