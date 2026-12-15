# External benchmark harness smoke run — 2026-12-15 (Windows 11, mock backend)

- Command: `opendive bench external` (built-in
  `benchmarks/external/smoke-tasks.json`; also verified with
  `--suite windowsagentarena --json`).
- OpenDive 0.1.0 development build (commit after `347597b`), Windows 11 x64,
  `windows x86_64`, Rust stable.
- Backend: **mock** (in-memory deterministic platform, no real desktop or VM
  actions). Adapter: OSWorld `computer_13` JSON actions -> OpenDive typed
  `Action` -> `Executor` with fresh observation per input step and default
  `PermissionEngine` policy.
- **This is a protocol adapter smoke run, not an official OSWorld or
  WindowsAgentArena score.** Task `config` commands, `evaluator` code and raw
  PyAutoGUI strings are never executed; tasks without scripted `agent_actions`
  are reported as `blocked`. Real VM runs need the OSWorld/WAA desktop
  controller, a live agent/planner model and their evaluators.

## Console output

```text
opendive bench external — OpenDive 0.1.0, windows x86_64
suite: osworld | tasks: built-in benchmarks/external/smoke-tasks.json | backend: mock (OSWorld computer_13 actions -> Executor)

id                                   status       ms steps details
osworld-smoke-pointer-keyboard       pass        142    11 11 step(s) lowered and run through Executor; control=DONE; input_events=9
osworld-smoke-current-pointer        pass         45     4 4 step(s) lowered and run through Executor; control=DONE; input_events=3
osworld-style-blocked-no-trace       blocked       0     0 no agent_actions trace in the task file: official OSWorld/WAA tasks need the VM desktop controller and a live agent/planner; task 

summary: 2 pass, 0 fail, 1 blocked (3)
note: protocol smoke on the mock backend; not an official OSWorld/WindowsAgentArena score.
Raw report: opendive bench external --json
```

## What the smoke tasks verified

| Task | Status | Steps | Evidence |
|---|---|---|---|
| `osworld-smoke-pointer-keyboard` | pass | 11 (10 computer_13 actions + WAIT + DONE) | 9 mock input events: MOVE_TO, CLICK left, TYPING, PRESS enter, HOTKEY ctrl+s, DOUBLE_CLICK, RIGHT_CLICK, SCROLL (0,-3), DRAG_TO (pointer-relative from the last click), then WAIT/DONE controls; each input step executed through `Executor` with a fresh screen/window observation |
| `osworld-smoke-current-pointer` | pass | 4 | MOVE_TO (640,360), CLICK without x/y at the tracked pointer (640,360), TYPING "note", DONE; 3 mock input events |
| `osworld-style-blocked-no-trace` | blocked | 0 | OSWorld/WAA-shaped task with `config`/`evaluator` but no `agent_actions`: reported blocked (needs VM controller + live agent); config/evaluator were not executed |

Rust unit tests: `cargo test -p opendive-cli` -> 7 passed (parsing shapes,
lowering all supported computer_13 actions, pointer tracking, rejection of
malformed/unsupported actions and expected-check failures, end-to-end smoke on
the mock Executor).

## Known limits of the harness

- Unsupported OSWorld primitives `MOUSE_DOWN`/`MOUSE_UP`/`KEY_DOWN`/`KEY_UP`
  are rejected (not representable as one atomic OpenDive `Action`).
- `pyautogui` Python-string action space and WAA Navi `computer.*` code blocks
  are not executed (raw code is intentionally never executed).
- Coordinates are passed through as integer pixels (OSWorld `computer_13`
  reference resolution 1920x1080); no DPI normalization is applied in mock.
- No agent/model drives the tasks yet; `agent_actions` traces come from the
  task file. Wiring a live planner or WAA/OSWorld agent to emit those traces,
  plus VM screenshots/evaluators, remains future work.

## Raw report

`benchmarks/results/2026-12-15-external-harness-smoke.json`
(summary: 2 pass, 0 fail, 1 blocked, 3 total).
