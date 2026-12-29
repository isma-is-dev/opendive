# OpenDive usage summary / Resumen de uso

This page explains how to use the features added in the OpenDive 0.1.0 milestone
and what was actually verified on Windows 11. Public docs are in English; a
Spanish summary follows at the end.

## 1. Chat and Enter to send

- Open **Chat**, type a message and press **Enter** to send. **Shift+Enter**
  inserts a new line. The composer button becomes a **Stop** button while a
  reply streams and cancels the generation when clicked.
- Pick the model in the composer or in Settings -> Models. When no default is
  set, OpenDive preselects the first free `opencode/*` model it knows.
- The interface uses a quiet neutral dark theme (light, dark, high-contrast
  and reduced-motion options are in Settings -> Accessibility), with file,
  microphone, model and send/stop controls in a single composer bar.
- **One surface:** there is no separate Chat/Live/Guide/Code mode switch in the
  sidebar. Action requests such as "abre infojobs", "metete en infojobs" or
  "¿Qué ventanas tengo abiertas?" are routed automatically to the desktop agent
  (deterministic intents first, then the tool-calling planner); ordinary
  questions stay in streaming chat. If no tool-capable model is available the
  request falls back to an honest chat reply instead of refusing to act.
  Website names such as infojobs, google, youtube, github and linkedin open
  their canonical URL in the default browser. The optional Guide Mode and Code
  Mode panels remain available from **Settings -> General -> Tools**, and the
  minimal orb remains available from the brand button, tray or
  `Ctrl+Shift+M`.

## 2. Providers: OpenCode local service

- The **OpenCode** provider is enabled out of the box. Click **Test** in
  Settings -> Models to discover the local OpenCode V2 service
  (`service.json` in your OpenCode state folder, `OPENCODE_SERVER_URL`, or
  `http://127.0.0.1:4096`). It lists live models and free variants.
- Provider cards now show and edit the real configuration (base URL, API key
  environment variable, optional inline key, default model, enabled and remote
  authorization). Leaving the API key field blank keeps the stored key.
- **OpenCode / OpenCode Go account (Settings → Models):** the "OpenCode /
  OpenCode Go account" panel reads linked accounts from the local OpenCode
  service (credential metadata only; keys are never shown or stored by
  OpenDive). Paste an OpenCode Go API key (from opencode.ai/console) and click
  **Link OpenCode Go**, or use **Sign in with OpenCode** for the device OAuth
  flow. You can switch the active credential (**Use**) or remove one
  (**Remove**). After linking, **Discover** loads OpenCode Go models such as
  `opencode/opencode-go/muse-ember-1.1-free` into the model selector and Code
  Mode.
- On startup OpenDive automatically refreshes the OpenCode catalog from the
  local service, so linked OpenCode Go models (including
  `opencode/opencode-go/muse-ember-1.1-free`) appear in the chat model
  selector without pressing Discover. In Code Mode the selected model and
  agent are switched on the session (`POST /api/session/{id}/model` / `agent`)
  before the prompt is sent, and streamed assistant text appears in the Code
  stream.
- Every OpenDive request through OpenCode creates a **temporary session bound
  to the chosen model and with all OpenCode-native tools denied**
  (`permissions: deny * *`), forwards text deltas, bridges OpenDive's own Live
  planner tools through a strict JSON protocol, and deletes the session when
  finished. In the Offline profile models marked remote are refused.
- Free-tier quota belongs to OpenCode. If you see "Free usage limit reached",
  switch to another model/provider or wait for the quota to reset.

## 2b. Voice and activity capsule

The small top-center capsule is click-through when idle. **Listening** uses the
microphone level reported by the runtime. **Transcribing**, **Thinking**,
**Speaking** and **Working** show the current phase instead of animating a fake
waveform. A hands-free session can remain armed between turns. Use the voice
toggle to end that session. The phase label alone is not a microphone switch.

**Permission needed** replaces the detail with a **Review** button. It opens
the main window, not a grant. Read the proposed action and its consequences.
The dialog focuses **Deny**; Escape denies the displayed request. A transcript
or a chat response cannot select a permission. The approval button names the
selected scope. Privileged actions only allow a single use.

The red square stops the active chat reply, Live task, Guide, voice and
dictation through the runtime. With the capsule focused, Escape invokes the
same control. A failed bridge call leaves Stop available for another attempt.
This is different from the emergency latch in the main window (double Escape).

Emergency stop also disarms capture and cancels pending permissions. Clearing
the emergency does **not** turn the microphone back on. Start a new voice
session or dictation explicitly. A late reply from the cancelled turn must
not replace your new draft.

In the main window and overlay, the dictation preview is provisional. The
final transcript replaces the preview once. If you type over the preview
while transcription is still running, your manual edit takes precedence.

## 2c. Minimal Companion orb (no chat, just a ball with a cursor)

Open **Companion mode (minimal)** with the waveform button next to the
OpenDive brand, the tray menu item, or `Ctrl+Shift+M`. The chat window and
top status pill hide; only a circular orb with a pointer cursor sits at the
bottom center of the primary screen (transparent, always on top, no shadow).

- The orb **starts listening continuously** on entry. Spoken instructions are
  routed to **Live Mode** (it sees the screen and can click, type, open apps
  and run deterministic commands) instead of going to a chat.
- Click the orb to **pause** listening and cancel running actions (red square
  badge → green play badge); click again to **resume**. Partial/final
  transcripts and working state are reflected by the orb ring (blue listening,
  amber working, dim paused, red error).
- Exit with **right-click on the orb**, the tray icon/menu ("Companion mode"),
  or choose Show OpenDive.
- **Speech recognition:** if Hex is installed, OpenDive detects it
  automatically on the first continuous-voice start, launches/waits for Hex,
  saves `asrEngine = "hex"` and uses its local API token, selected model and
  language. Otherwise configure Hex, whisper.cpp or an OpenAI-compatible ASR in
  Settings → Voice; with no engine available the orb/chat shows a clear error.
- **Logs:** provider, voice and OpenCode errors are written to
  `<data dir>/opendive.log` (max ~2 MB); Settings → Doctor shows the path and
  an **Open folder** button.

## 2d. Continuous voice (always listening) in chat/overlay

The waveform button in the chat composer (and overlay) or `Ctrl+Shift+V`
toggles `VoiceMode::HandsFree`. It keeps listening without push-to-talk,
shows current transcripts and voice phases in the voice strip and capsule,
and supports **barge-in**: start speaking at any
time to cancel the current spoken reply (TTS) and any in-flight reply; a newer
utterance supersedes the previous one. Stop with the red Stop button, the
toggle, or an emergency phrase ("para", "detente", "cancela", "stop"). This
uses VAD-segmented capture + an ASR engine; it is not a duplex realtime audio
model like Skydive's raw audio/video streaming.

## 3. Live Mode: floating cursor, screen analysis and spoken questions

Start a task in **Live**. Example short objectives:

- `lee lo que aparece en pantalla` (deterministic, no model required)
- `mueve el ratón a 780,420` / `move the pointer to 780,420` (deterministic)
- `Hazme una pregunta corta para saber mi color favorito y dime qué respondí`
  (planner + `ask_user` + voice answer)

What you should see:

- **Floating agent cursor (HUD):** transparent, click-through overlay windows
  are kept loaded per monitor. Before each action the executor publishes the
  action kind, caption, coordinates and target. The HUD glides the cursor to
  the action, shows a ripple on clicks/arrivals, draws a dashed trail for drags,
  shows an action caption (`OpenDive  move  Move pointer to (780,420)  Live`)
  and appends ✓/✗ when the action result arrives. After focus changes the HUD requests updated
  bounds from the OS. With no target it shows the caption alone. The final
  destination remains visible briefly after completion. This is a per-action
  indication and does not continuously track the mouse.
- **Screen analysis:** the planner always receives active window metadata, the
  UI Automation tree summary and the open-window list. `ocr_screen` uses
  Tesseract if installed, otherwise the built-in Windows OCR
  (`Windows.Media.Ocr`). Verified on this machine: "lee lo que aparece en
  pantalla" extracted >1000 characters in ~110 ms; a planner run read the
  Notepad text `MANZANA 42` correctly.
- **Floating questions.** When the planner calls `ask_user`, the HUD shows
  the question beside the cursor. Open the main window or overlay and answer
  with the keyboard; the overlay's separate reply field keeps your draft.
  Typed replies remain possible for up to 90 seconds, including without Hex.
  To answer aloud, choose **Use microphone** for that question; only then does
  Hex start a short capture (six seconds at most), and typing supersedes the
  capture. A missing microphone or Hex failure does not stop keyboard replies.
  The response is bound to the displayed question so a delayed reply cannot
  answer the next one.
- **Screen changes.** Semantic actions can refresh a stale token if the window
  and accessibility context match. In `/vision`, actions that require fresh
  context stay bound to the exact pixels shown to the model. Before a modifying
  action the planner re-observes; if the semantic state changed (not just a
  caret, cursor or clock animation), the action is rejected as stale and the
  model has to re-plan.

## 4. Composer microphone with Hex

Click the microphone button in the chat composer or the overlay. If Hex is
installed and closed, OpenDive starts it and waits for its local API; partial
text updates the composer as you speak and the final transcript is inserted
when you click the microphone again (the second click now always finishes
capture). Pressing Enter while dictating cancels the capture after sending. The
microphone is also shown in Settings -> Voice with its live status
(running/installed/version).

## 5. Keyboard shortcuts

- `Enter` send message (composer and overlay), `Shift+Enter` new line.
- `Alt+Space` toggle overlay. In the overlay, `Ctrl+M` toggles Hex dictation
  and `Ctrl+Enter` sends a Live task after hiding the overlay. During
  dictation, finish recording before sending.
- `Ctrl+K` search chats, `Ctrl+N` new chat.
- `Ctrl+Shift+E` Stop, `Ctrl+Shift+L` Live view, `Ctrl+Shift+V` toggle
  continuous always-listening voice, `Ctrl+Shift+M` enter minimal Companion orb mode.
- **Esc twice within one second** (main or overlay window focused) triggers
  Stop and cancels Live/Guide/voice/dictation. A single Esc keeps its normal
  behaviour (close modal, finish dictation, stop the overlay task or hide an idle overlay).
- Privacy: Windows accessibility tree reads never return password/secure field
  values; error messages are scrubbed of API keys/tokens (including echoed
  Authorization headers, query keys and JWTs).

## 6. Earlier Windows 11 verification

The following results predate the current launcher, voice and visual changes.

- Full Rust workspace tests pass (`cargo test --workspace`), including new
  tests for OpenCode V2 model binding + denied tools, JSON tool bridging,
  Hex dictation over a mock local API, save-provider merge, AgentCursor events,
  ask_user spoken-answer continuation, camelCase event JSON, Windows OCR blank
  frame handling and deterministic move-pointer parsing.
- Release NSIS installer built and launched; frontend `tsc` + Vite build
  clean.
- OpenCode Go account linking verified live in the desktop app against the
  local OpenCode V2 service: Settings → Models shows the stored OpenCode Go
  credentials, Discover loads the Go catalog and the free model
  `opencode/opencode-go/muse-ember-1.1-free` replied "hola-muse-go" in chat.
- Safety/privacy adaptations from Freefall (MIT): password fields never read in
  Windows UIA, stronger secret redaction at Tauri/CLI/OpenCode error boundaries
  and the Esc×2 kill switch; covered by unit tests (`cargo test --workspace`,
  `npm test` 24 pass) and recorded in `THIRD_PARTY_NOTICES.md`.
- Real desktop checks: deterministic `mueve el ratón a 780,420` moved the real
  cursor from 518,362 to 780,420 in 167 ms while the HUD showed the cursor at
  the target with the move caption, ripple and ✓; `lee lo que aparece en
  pantalla` ran Windows OCR on the real screen; the HUD question bubble was
  shown by the real planner flow; the real Hex spoken-answer window (6.4 s)
  returned a transcript in a manual ignored test
  (`cargo test -p companion-runtime --test real_voice -- --ignored --nocapture`).
- Visual HUD states (click ripple, drag trail, caption, question, listening
  partial, answered state) were also captured with screenshots using the same
  event protocol.

### Known limits observed during testing

- OpenCode's free tier returned "Free usage limit reached" after extended
  model-driven testing; further model multi-step runs pause until the quota
  resets or another provider is configured.
- Hex's capture API has no end-of-turn detector; spoken questions use a fixed
  short 6 s listening window. In the test environment the microphone picked up
  ambient speech, so transcripts depended on what was audible; Hex partials
  were not always emitted (they depend on GPU streaming), and the final
  transcript comes from `finish`.
- Multi-monitor behaviour is implemented per monitor but was only exercised
  on a single 1920x1080 display here.

## 7. Code Mode UI against a live OpenCode V2 server

Open **Code**; the status badge loads from the current snapshot and updates
when you click **Connect** (empty URL discovers the local OpenCode service and
reads its password from `service.json`/`OPENCODE_PASSWORD`). The view lists
OpenCode sessions, agents and models, lets you create a session and send a
prompt while streaming `session.text.delta` / tool events from `/api/event`.
Verified against a live local OpenCode V2 service: Connect → reachable with
100 sessions, 8 agents and 48 models; create session via button; empty message
list; cleanup delete HTTP 204. Prompt/SSE/interrupt protocol is covered by the
mock V2 runtime test; a live model prompt in Code Mode remains quota-limited.

## 8. Accessibility checks

- `npm test` runs 12 accessibility checks: contrast tokens for dark, light and
  high-contrast themes (4.5:1 text, 3:1 focus accent), light-theme code
  syntax colours, status badge composites, reduced motion, landmarks, live
  regions, dialog semantics/focus management and label association.
- `npm run a11y:audit` (app running with WebView2 remote debugging)
  checks Chat, Live, Guide, Code and all 7 Settings tabs in **light, contrast
  and dark** themes, plus rendered Markdown/code blocks, a Save toast and the
  delete-all dialog (dialog semantics, focus inside, Escape close, focus
  restore): **45 checks, 0 failures** (0 unnamed controls, 0 placeholder-only
  fields, 0 duplicate ids, 0 contrast failures, 0 modal focus failures). Tab
  traversal shows visible `:focus-visible` outlines.
- UIA screen-reader-facing inspection: 19 interactive controls, 18 focusable,
  0 unnamed focusable; UIA `InvokePattern` on Settings and Chat works.
- Report, fixes and remaining manual limits (Narrator/NVDA listening, OS
  high-contrast/200% zoom pass): `docs/accessibility/AUDIT_2026-12-15.md`.


---

## Resumen de uso (Español)

- **Chat:** escribe y pulsa **Intro** para enviar (Mayús+Intro para nueva
  línea). Durante la respuesta el botón de enviar se convierte en **Stop**.
  Los modelos gratuitos de OpenCode se descubren solos y se preseleccionan si
  no hay modelo por defecto.
- **Proveedor OpenCode:** en Ajustes -> Modelos pulsa **Test** en OpenCode para
  ver los modelos disponibles (47 en la prueba local). Cada petición crea una
  sesión temporal con el modelo elegido y **todos los tools nativos de OpenCode
  denegados** (no puede ejecutar shell/archivos por detrás de OpenDive), puentea
  las herramientas del planificador mediante JSON y borra la sesión al acabar.
  Si aparece «Free usage limit reached», cambia de modelo/proveedor o espera al
  reinicio de la cuota gratuita.
- **Live Mode:** pulsa Live y escribe un objetivo corto. El **cursor flotante**
  aparece sobre el escritorio (ventanas transparentes click-through por
  monitor), se desliza hasta cada acción, deja un pulso en clics, un rastro
  discontinuo en arrastres y un rótulo con el resultado ✓/✗.
- **Análisis de pantalla:** el planificador recibe ventana activa, árbol de
  accesibilidad y lista de ventanas; `ocr_screen` usa Tesseract o el OCR
  integrado de Windows. Probado en real: «lee lo que aparece en pantalla»
  extrajo más de 1000 caracteres en ~110 ms y un plan leyo «MANZANA 42» de
  Notepad.
- **Preguntas del agente.** Abre el panel y escribe en el campo de respuesta.
  Con la escucha continua activada puedes responder en voz alta. Si usas Hex
  por separado, la grabación dura hasta diez segundos. La pregunta admite
  respuestas escritas durante un minuto, incluso sin micrófono.
- **Micrófono del compositor con Hex:** pulsa el micrófono en el chat o en el
  overlay; si Hex está instalado pero cerrado, OpenDive lo arranca, escribe
  parciales en el compositor e inserta la transcripción final al volver a
  pulsar el micrófono. En Ajustes -> Voz se ve el estado de Hex.
- **Comandos deterministas nuevos:** «mueve el ratón a 780,420» movió el cursor
  real de 518,362 a 780,420 en 167 ms con cursor flotante, rótulo, pulso y ✓;
  «lee lo que aparece en pantalla» ejecutó OCR real.
- **Límites honestos:** la cuota gratuita de OpenCode se agotó durante las
  pruebas largas con modelo; el micrófono del entorno captó voz de fondo en las
  pruebas; Hex no emite parciales siempre y no tiene detección de fin de turno
  en la versión que se probó. El multimonitor está implementado pero solo
  se probó con una pantalla de 1920x1080.
