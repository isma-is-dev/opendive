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

## Live planner checks with OpenCode Go (2026-12-15)

With the linked OpenCode Go account, `opencode/opencode-go/muse-ember-1.1-free`
was used for live checks recorded in
`benchmarks/results/2026-12-15-go-muse-live-multistep.md`:

- D6 (move file in a temp sandbox): specific confirmation requested, approved
  once, file moved and verified — pass on the mock backend.
- D7 (open Firefox and search): open app → focus window → open search URL —
  pass on the mock backend (no real browser touched).
- Live Guide: grounded step on the mock Save button and 3 grounded steps with
  real rectangles on the real Notepad window (read-only).
- Real Code Mode UI prompt: model switched to Muse via
  `POST /api/session/{id}/model`, streamed reply "hola-code-muse", session
  deleted (204).

Anonymous `opencode/*` free-tier models still returned "Free usage limit
reached"; real-desktop D6/D7 and VM runs remain pending.

## External benchmarks (action bridge ready, real VM runs not yet done)

- **OSWorld / OSWorld 2.0** and **WindowsAgentArena** task files use the same
  task shape (id, instruction, config, evaluator); their OSWorld-derived
  `computer_13` action space is now consumed by the minimal harness:

  ```bash
  opendive bench external
  opendive bench external --json
  opendive bench external --suite windowsagentarena --tasks path/to/tasks.json
  ```

  It lowers OSWorld `computer_13` actions (`MOVE_TO`, `CLICK`,
  `RIGHT_CLICK`, `DOUBLE_CLICK`, `DRAG_TO`, `SCROLL`, `TYPING`, `PRESS`,
  `HOTKEY`, plus `WAIT`/`DONE`/`FAIL` controls) into OpenDive's typed
  `Action` values and runs scripted `agent_actions` traces through the
  `Executor` with the `MockPlatform` (fresh observation per input step,
  `PermissionEngine` default policy). `MOUSE_DOWN`/`MOUSE_UP`/`KEY_DOWN`/
  `KEY_UP` and raw PyAutoGUI strings are rejected; task `config` commands and
  `evaluator` code are never executed. Tasks without a scripted trace are
  reported as `blocked`. Details: `benchmarks/external/README.md`.

  Recorded smoke run (synthetic smoke tasks only, **not an official score**):
  `benchmarks/results/2026-12-15-external-harness-windows-mock.md`
  (2 pass, 0 fail, 1 blocked; 7 CLI unit tests).

- **Still pending:** real OSWorld/WindowsAgentArena runs in their VMs (their
  controller/platform backend, live agent/planner traces and official
  evaluators). No score is claimed.
- **Grounding benchmarks** (ScreenSpot-Pro etc.) apply to the chosen local
  VLM grounder, not to OpenDive itself.

We do not claim parity with any proprietary product and have not run an
official external benchmark yet.
