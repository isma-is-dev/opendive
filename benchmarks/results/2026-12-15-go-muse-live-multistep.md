# Live planner checks with the linked OpenCode Go account — 2026-12-15 (Windows 11)

- Model: `opencode/opencode-go/muse-ember-1.1-free` (free model through the user's
  linked OpenCode Go account in the local OpenCode V2 service; configured as
  `default-model` in a throwaway `OPENDIVE_HOME`).
- Build: development `opendive` CLI + release desktop app after commit
  `17c08d0` plus the Code Mode/dictation/cursor fixes in this iteration.
- Confidential/anonymous OpenCode free tier (`opencode/*`) was NOT used; all
  planner calls below went through the linked Go account.

## 1. D6 — Organise a file (live planner, mock backend, confirmation flow)

Objective: move a file inside a temp sandbox using `move_file`, via
`opendive --mock live "Mueve el archivo .../origen/informe.txt a .../destino/informe.txt ..."`.

Observed output (abridged):

```text
task ... started (planner model: opencode/opencode-go/muse-ember-1.1-free)
PERMISSION REQUIRED: Move '...\origen\informe.txt' to '...\destino\informe.txt'
Consequences: '...\origen\informe.txt' will be moved to '...\destino\informe.txt'.
Risk: modifying — allow once? [y]es / [n]o / [s]ession / [a]lways
> approved
action proposed: Move '...\origen\informe.txt' to '...\destino\informe.txt' [Modifying]
  ✓ moved '...\origen\informe.txt' to '...\destino\informe.txt' (170 ms)
finished: Completed — Archivo informe.txt movido correctamente a la carpeta de destino.
```

Sandbox verification after the run: `fromExists: false`, `toExists: true`,
content `informe de prueba`. **Result: PASS on mock backend** (specific
confirmation requested, approved once, file moved and verified). Real desktop
folder organisation remains pending.

## 2. D7 — Open Firefox and search the web (live planner, mock backend)

Objective: "Abre Firefox y busca en Google información sobre el proyecto
OpenDive ..." via `opendive --mock live`.

```text
task ... started (planner model: opencode/opencode-go/muse-ember-1.1-free)
action proposed: Open application 'firefox' [Low]
  ✓ opened mock application 'firefox' (171 ms)
action proposed: Focus window 1000 [Low]
  ✓ focused window 1000 (162 ms)
action proposed: Open 'https://www.google.com/search?q=proyecto+OpenDive' [Low]
  ✓ opened path 'https://www.google.com/search?q=proyecto+OpenDive' (171 ms)
finished: Completed — Abrí Firefox y busqué proyecto OpenDive en Google.
```

No confirmations were needed for these low-risk steps. **Result: PASS on mock
backend** (multi-step plan across open app → focus window → open search URL).
Real Firefox/browser session remains pending (mock backend opened a mock app).

## 3. Live Guide (Go Muse)

- Mock backend: `opendive --mock --json guide "Cómo guardar un archivo en Notepad"`
  returned 1 step grounded on the mock Save button:
  `text: "Haz clic en el botón Save para guardar el archivo"`,
  `rect: 820,110 60x28`, `windowId: 100`, `runtimeId: "42,11"`.
- Real backend (read-only; no actions): `opendive --json guide "Cómo guardar un
  archivo en Notepad"` returned 3 Spanish steps with real rectangles on the
  open Notepad window (`windowId: 1378410`, `monitorId: 298060701`, e.g.
  `3427,501 946x678` dim_outside and `3450,525 90x30` highlight).
  **Result: PASS** (live model + real screen/AX observation; stale/rebinding
  behavior still covered by unit tests).

## 4. Real prompt in Code Mode UI (desktop)

- Fixes required and applied during this check:
  - OpenCode V2 binds the model/agent to the session; the prompt body is not
    enough. `opencode_prompt` now calls `POST /api/session/{id}/model` and
    `POST /api/session/{id}/agent` before prompting (`set_session_model` /
    `set_session_agent` in `companion-opencode`).
  - The Code view agent <select> sent display names ("Plan") instead of ids
    ("plan"); fixed to send `agent.id`.
  - The protocol serializes `OpenCodeEvent` / `OpenCodeStatus` as
    `open_code_event` / `open_code_status`; the desktop event switch now
    accepts both spellings, so `session.text.delta` actually reaches the Code
    stream.
- Desktop run (release `.exe`, CDP): Connect to local OpenCode V2 → **+ New
  session** (`ses_d85642948ffeN5wE4Z9AFnM26x`) → model
  `opencode-go/muse-ember-1.1-free`, agent `plan` → prompt "Reply with exactly:
  hola-code-muse. Do not use any tools." Code stream rendered:

```text
USER
Reply with exactly: hola-code-muse. Do not use any tools.
ASSISTANT
hola-code-muse
```

  Cleanup: `DELETE /api/session/{id}` → **204**, subsequent GET → **404**.
- Follow-up API check with the same session model/agent switch: assistant
  message reported `model: {id: "muse-ember-1.1-free", providerID: "opencode-go"}`,
  `agent: "plan"`, text `model-check-ok`; session deleted 204.
- **Result: PASS** (real Go model, real Code Mode UI stream, session cleaned up).

## D6 - Real Windows backend (sandboxed move, confirmation flow)

Run after `f9edbe5` with the real Windows platform backend (not mock), on a
throwaway sandbox `%TEMP%\opendive-d6-real-sandbox`:

- Setup: `origen\factura.txt` containing `factura de prueba` (18 bytes),
  empty `destino\`.
- Objective (live planner with `opencode/opencode-go/muse-ember-1.1-free`):
  move `factura.txt` from `origen` to `destino`.
- The planner proposed `move_file`; the policy requested a **specific
  confirmation** (one-time grant bound to the exact action digest); it was
  approved once through the confirmation flow.
- Verified after completion: `destino\factura.txt` exists with the same
  content `factura de prueba`, and `origen` is empty.
- **Result: PASS on the real Windows filesystem** (sandbox only; no user files
  were touched).

## Follow-up verification - unified composer and web aliases

- Deterministic `opendive --mock live "metete en infojobs"` now resolves
  `DirectIntent::OpenWebsite` and executes `open_path`
  `https://www.infojobs.net/` without calling a model (no more
  `ShellExecuteW failed for 'infojobs'`).
- `opendive --mock live "abre infojobs y busca ofertas"` with the real Go Muse
  planner proposed `open_path https://www.infojobs.net/` (mock backend opened
  it) and then honestly reported that the mock browser showed no verifiable
  offers. The OpenCode provider now also parses DSML/XML `<function=...>`
  tool calls as a fallback and strips leaked `<tool_result>` markup.
- Desktop UI (release build, live CDP): sidebar exposes a single **Chat**
  surface; Settings -> General -> Tools exposes the optional Guide and Code
  panels. Sending "¿Qué ventanas tengo abiertas?" in Chat executed the
  deterministic Live task, appended both user and assistant messages in the
  chat, and showed the real window list.

## Still pending (honest)

- D7 on a real desktop/VM (Firefox is not installed on this machine and the
  user's active Chrome/Notepad session was not disturbed), live planner
  multi-step latency/quality metrics, and real OSWorld/WindowsAgentArena VM
  runs.
- Anonymous OpenCode free-tier models still return "Free usage limit reached";
  linked OpenCode Go works.
