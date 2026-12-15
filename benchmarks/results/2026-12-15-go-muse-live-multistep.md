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

## Still pending (honest)

- D6/D7 on a real desktop/VM (above used the deterministic mock platform to
  avoid touching the user's real Downloads/browser), live planner multi-step
  latency/quality metrics, and real OSWorld/WindowsAgentArena VM runs.
- Anonymous OpenCode free-tier models still return "Free usage limit reached";
  linked OpenCode Go works.
