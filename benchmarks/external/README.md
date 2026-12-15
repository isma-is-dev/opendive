# External benchmark harness (OSWorld / WindowsAgentArena shape)

This folder contains the minimal adapter that lets OpenDive consume task files
in the OSWorld / WindowsAgentArena task JSON shape and replay scripted agent
action traces through OpenDive's own action gateway:

```
OSWorld computer_13 JSON action
  -> bench_external::lower_action (typed lowering + validation)
  -> OpenDive Action
  -> Executor (fresh observation per input step, PermissionEngine, EmergencyStop, timeout)
  -> platform backend (MockPlatform in this harness; no VM/desktop actions)
```

Run it:

```bash
opendive bench external
opendive bench external --json
opendive bench external --suite windowsagentarena --tasks path/to/tasks.json
```

Without `--tasks`, the built-in `smoke-tasks.json` is used. It contains two
**synthetic** smoke tasks with scripted `agent_actions` traces (clearly not
official benchmark tasks) and one OSWorld/WAA-style task without a trace, which
is reported as `blocked`. Exits non-zero if a task fails.

## Input shape

Accepted roots: a JSON array of tasks, a single task object, or
`{"tasks": [...]}`. Each task needs:

- `id` (or `task_id`): non-empty string
- `instruction`: non-empty string
- optional `agent_actions`: array of OSWorld `computer_13`-style action objects
- optional `expected`: smoke assertions (`final_control`: `DONE`|`FAIL`
  default `DONE`, `min_input_events`, `input_contains`)

OSWorld fields such as `snapshot`, `config`, `evaluator`, `source`,
`related_apps` are accepted and ignored. **`config` commands and `evaluator`
code are never executed.** Without `agent_actions`, a task is reported as
`blocked` because it needs the VM desktop controller and a live agent/planner.

## Supported OSWorld computer_13 actions

Case-insensitive names; parameters may be inside `parameters` or flattened on
the action object (`action_type`/`type`/`action` accepted).

| OSWorld action | OpenDive Action | Notes |
|---|---|---|
| `MOVE_TO` x, y | `MovePointer` | Tracks the current pointer position |
| `CLICK` [button] [x, y] [num_clicks] | `Click` | Missing x/y clicks at the tracked pointer; default left, 1 click; `num_clicks` 1..3 |
| `RIGHT_CLICK` [x, y] | `Click` (right, 1) | Uses tracked pointer when x/y omitted |
| `DOUBLE_CLICK` [x, y] | `Click` (left, 2) | Uses tracked pointer when x/y omitted |
| `DRAG_TO` x, y | `Drag` | Source is the tracked pointer; updates it to the destination |
| `SCROLL` dx, dy | `Scroll` | Uses tracked pointer as position when known |
| `TYPING` text | `TypeText` | |
| `PRESS` key | `PressKeys` [key] | |
| `HOTKEY` keys | `PressKeys` keys | Array of strings or whitespace-separated string |
| `WAIT` / `DONE` / `FAIL` | benchmark control step | Not sent to the Executor; `DONE`/`FAIL` end the trace |
| `MOUSE_DOWN`, `MOUSE_UP`, `KEY_DOWN`, `KEY_UP` | rejected | Not representable as one atomic OpenDive Action |
| raw `pyautogui` Python strings / Navi `computer.*` code blocks | rejected | Raw code is never executed |

Coordinates must be finite, non-negative and <= 100000 and are rounded to
integer pixels. Each input action captures a fresh screen frame and active
window before execution, so the Executor's stale-observation check runs exactly
as in the desktop app.

## What this is not

- Not an official OSWorld or WindowsAgentArena run or score. Running the real
  benchmarks requires their VM images/controllers and evaluators, plus a live
  agent/model producing action traces; none of that runs here.
- No model calls: planner/LLM-dependent behavior is still blocked by quota in
  this environment.
- Recorded smoke run: `../results/2026-12-15-external-harness-windows-mock.md`
  and `../results/2026-12-15-external-harness-smoke.json`.

## Next steps for a real external run

1. Feed real agent traces (or wire the live planner) in `computer_13` JSON
   instead of scripted `agent_actions`.
2. Add a platform/controller backend that forwards the typed actions to the
   OSWorld/WAA VM instead of `MockPlatform`.
3. Run the benchmark's own `config` and `evaluator` in the VM outside this
   harness and record pass rates with environment details.
