# Changelog

All notable changes to OpenDive are documented here. Format loosely follows
Keep a Changelog; versioning follows SemVer once 1.0 is reached.

## [Unreleased] — computer interaction, OpenCode provider, Hex and automated benchmarks

### Added

- **On-screen annotations, drawings and speech bubbles (`annotate` tool):**
  the planner can now draw non-destructively directly on the transparent Live
  HUD overlay instead of opening Paint or another app. New `annotate` planner
  tool + `ScreenAnnotation` protocol event support `box`, `highlight`,
  `circle`, `ellipse`, `line`, `arrow`, freehand `stroke`/`pen`/`marker`,
  `label`, `card` (OpenDive speech-bubble card), `text`, `erase` and
  `clear`; shapes/arrows/labels/cards can target a real UI element with
  `window_id`+`runtime_id` from `read_accessibility_tree` (resolved through
  the new backend `element_bounds`), or use physical pixels / optional
  `relative=true` 0..1000 coordinates for sketches. HUD windows render SVG
  shapes with per-annotation colours, arrowheads, labels and clamped DOM
  cards/text in every monitor's local coordinates, batch-expire transient
  annotations 12 s after the last stroke (so multi-stroke sketches stay
  together), keep `keep=true` drawings until cleared, and clear on new task
  or emergency stop. The planner prompt explicitly forbids opening Paint for
  drawings and directs questions to `ask_user` and phrases to `card`.
  Verified with the real OpenCode Go DeepSeek model through
  `opendive --mock live "dibuja un gato en la pantalla con el lápiz"`
  (emitted 9 `pen` strokes) and a bubble+arrow request (emitted `card` and
  `arrow`). Covered by 27 planner unit tests, 13 agent-loop tests,
  annotation resolver tests and 36 desktop tests.
- **OpenCode V2 provider** (`companion-opencode/src/provider.rs`): stream chat
  and Live planner requests through the local OpenCode service using free
  models. Each request creates a temporary session **bound to the requested
  model** (including variants such as `#max`) with **all OpenCode-native tools
  denied**, bridges OpenDive planner tools through a strict JSON protocol,
  streams deltas and deletes the session afterwards. Adds a fallback parser
  for DSML/XML `<function=...><parameter=...>` tool calls and strips leaked
  `<tool_result>` markup so raw tool syntax never reaches users or planner
  summaries.
- **Single assistant surface:** the sidebar exposes only Chat; every text or
  voice message (with no attachments) is routed to the desktop agent
  (deterministic intents first, then the tool-calling planner) so the same
  surface can answer and act; plain streaming chat is the fallback when no
  tool-capable model is available. Guide
  Mode and Code Mode panels remain under Settings → General → Tools. Website
  aliases (infojobs, google, youtube, github, linkedin, ...) and explicit
  URLs map to `DirectIntent::OpenWebsite` → `OpenPath` instead of launching a
  bare executable name.
- **Vendored axe-core 4.10.2 accessibility audit:** `npm run a11y:audit` now
  runs axe WCAG 2 A/AA + 2.1 A/AA alongside the custom DOM/contrast checks in
  all three themes (81 checks, 0 failures on the release build); license noted
  in `THIRD_PARTY_NOTICES.md`.
- **Live HUD overlays** per monitor (transparent, click-through, always-on-top,
  preloaded): visible agent cursor that glides to actions, click/arrival
  ripples, dashed drag trails, action caption with ✓/✗ result, multi-monitor
  coordinate mapping and automatic hiding on task end/emergency.
- **Spoken ask_user in Live Mode:** planner asks a short question via
  `ask_user`, the HUD draws a floating question bubble next to the cursor and
  OpenDive captures a short voice answer with Hex (6 s window, partials when
  available), or accepts a typed answer through `answer_live_question`, then
  continues the same task with the answer.
- **Minimal top-center working pill (Skydive-style):** a small transparent
  always-on-top window on the primary monitor shows an OpenDive brand mark,
  a green/blue/amber pulse, a one-word state (**Listening** / **Thinking** /
  **Working**, localized ES/EN), the current reasoning/action detail (live
  streamed text tail, model name while waiting, task action summary/progress
  note/guide step) and a **red square stop button** that cancels the active
  chat stream, Live task, Guide, voice or dictation without latching the
  emergency stop. Floating pill with full pill/squircle rounding, a small top
  margin, **no drop shadow**, click-through while idle (interactive only while
  visible) and reduced-motion support. New pure status reducer
  (`reduceStatusEvent`/`deriveStatus`/`clampStatusDetail`), Tauri commands
  `status_bar_visible` / `status_stop`, capability window `statusbar`, and
  tests. Verified live via CDP against the built app: centered at the top
  (screenX 794 CSS at 2560x1440@1.25, y 8 CSS), appears as "Thinking" with
  model/streamed detail during a real OpenCode Go reply, hides immediately
  after completion, and the red stop button cancels an in-flight reply.
- **Chat composer focus styling:** the chat text box no longer shows a
  highlighted border/ring on focus (`:focus-within` highlight removed and
  `.composer textarea:focus-visible` outline cleared; focus rings remain on
  other inputs/controls).
- **Minimal Companion orb (Skydive-style extreme minimalism):** a new
  transparent, always-on-top primary-monitor window at bottom center shows
  only a circular orb with the pointer-cursor mark and one badge control (red
  square to pause, green play to resume); no chat UI. Enter from the sidebar
  button, tray menu `Companion mode (minimal)` or `Ctrl+Shift+M`. On entry the
  main window and top status pill hide, the orb auto-starts continuous
  always-listening voice (`VoiceMode::HandsFree`) and every spoken
  instruction becomes a Live Mode desktop task (sees the screen, clicks,
  types, opens apps) instead of a chat reply. Right-click the orb or click the
  tray icon to exit back to the main window. The orb has no shadow, an
  animated listening/working ring, cursor mark in accessible button with
  localized title/aria-label, and respects reduced motion. New Tauri commands
  `companion_enter` / `companion_resume` / `companion_pause` /
  `companion_exit`; capability window `orb`.
- **Always-listening voice (continuous mode) and barge-in:** new accessible
  toggle in the chat composer and overlay (`Ctrl+Shift+V`) starts/stops
  `VoiceMode::HandsFree`. The capture loop no longer blocks on ASR/chat: a new
  speech start immediately cancels TTS and any in-flight chat reply, cancels
  the previous turn, and keeps listening; a newer final utterance cancels the
  previous reply and supersedes it. Partial and final transcripts show in the
  voice strip and the top-center pill, which stays in Listening while the
  continuous session is active until Stop/idle. Added runtime unit test with
  `ScriptedAsr`: in companion mode a spoken "Abre notepad" routes to Live Mode
  and opens Notepad on the mock platform without any chat model call.
- **Live Go-model validation (D6, D7, Guide, Code Mode):** with the linked
  OpenCode Go account and `opencode/opencode-go/muse-ember-1.1-free`:
  D6 (move a sandboxed file with a specific confirmation, approved once, file
  verified moved) and D7 (open Firefox → focus window → open Google search URL)
  completed on the mock backend; live Guide produced grounded steps on the mock
  Save button and on the real Notepad window (read-only); a real Code Mode UI
  prompt streamed "hola-code-muse" and the temporary session was deleted (204).
  Recorded in `benchmarks/results/2026-12-15-go-muse-live-multistep.md`.
- **Code Mode fixes from the live run:** OpenCode V2 binds model and agent to
  the session, so `opencode_prompt` now calls `POST /api/session/{id}/model`
  and `/agent` before prompting (`set_session_model` / `set_session_agent`);
  the Code view agent selector sends agent ids (`plan`) instead of display
  names; the desktop event switch accepts the wire names
  `open_code_event` / `open_code_status` so streamed
  `session.text.delta` events reach the Code stream.
- **Automatic OpenCode model discovery:** `opencode_connect` now updates the
  registered OpenCode provider to the connected server (custom URL/password or
  discovered service) and `refresh_models` refreshes the OpenCode catalog from
  the live client, so linked OpenCode Go free models (Muse Ember, SubQ Savant,
  Beam Contributor, …) appear in the chat/Live model picker automatically
  without pressing Discover (verified: 58 model options on a fresh profile,
  including `opencode/opencode-go/muse-ember-1.1-free`).
- **Dictation finish fix:** after Hex capture started, `dictation.busy` stayed
  true and the mic click handler returned early, so "click the mic to finish"
  never stopped capture. The busy flag is cleared when the capture becomes
  active (also on the Hex active event), so the second click finishes,
  applies the transcript and resets.
- **UI polish:** the overlay bar and the top-center working pill now use a
  pointer-cursor mark (blue, two-tone) instead of the square brand checkbox;
  the working pill keeps its floating pill shape with a small top margin,
  full pill/squircle rounding and no shadow; all user-facing "Emergency stop"
  wording in the app/menu/notification/toast is now just "Stop" ("Stop" also
  in Spanish for consistency); the chat composer textarea hides its focus
  border/ring as requested.
- **CLI `live` exit fix:** `opendive live` now exits promptly when a task
  finishes instead of waiting on Tokio's blocking stdin reader when stdin is
  piped/still open.
- **OpenCode account linking in Settings → Models:** new "OpenCode /
  OpenCode Go account" panel backed by the local OpenCode V2 service. Lists
  linked accounts (metadata only — never key/access/refresh secrets), lets you
  link OpenCode Go with an API key (`POST /api/integration/opencode-go/connect/key`),
  switch the active credential, remove a credential (with accessible
  confirmation dialog), and sign in with an OpenCode account through the device
  OAuth flow (start/poll/cancel). Linking or switching refreshes only the
  OpenCode model catalog from the connected service, so OpenCode Go free
  models such as `opencode/opencode-go/muse-ember-1.1-free` appear in the
  model selector and Code Mode. New client/runtime/Tauri methods
  (`opencode_accounts`, `opencode_connect_key`, `opencode_activate_credential`,
  `opencode_remove_credential`, `opencode_start_oauth`, `opencode_oauth_status`,
  `opencode_cancel_oauth`). Verified live against the local OpenCode V2
  service: stored OpenCode Go accounts and active credential shown, Discover
  loaded the Go catalog, and the desktop chat with
  `opencode/opencode-go/muse-ember-1.1-free` replied "hola-muse-go"
  (CLI probe also returned "ok-go-muse"). Mock runtime test covers key
  linking, secret stripping, activation, removal, ownership checks and OAuth
  completion/refresh.
- **Safety/privacy ideas adapted from Freefall (MIT):** Windows UIA tree
  reads now detect `IsPassword` fields and never read or expose their values
  (and do not advertise the value pattern); `redact_secrets` gained
  Authorization-scheme, query-string key, API-key header, JWT and short
  `sk-` rules plus `redact_with_values` / `redact_secrets_and_env`, applied to
  UI (`err_str`), CLI and OpenCode error messages so echoed keys are scrubbed;
  pressing **Esc twice within one second** in the main/overlay window triggers
  the emergency stop and cancels Live/Guide/voice/dictation (in-app focused
  window only — no global OS keyboard hook yet). Regression tests added.
- **External benchmark harness (`opendive bench external`)**: minimal
  OSWorld / WindowsAgentArena action bridge. Parses OSWorld/WAA-shaped task
  JSON (array, single task or `{"tasks": [...]}`) and lowers OSWorld
  `computer_13` JSON actions (`MOVE_TO`, `CLICK`, `RIGHT_CLICK`,
  `DOUBLE_CLICK`, `DRAG_TO`, `SCROLL`, `TYPING`, `PRESS`, `HOTKEY`, plus
  `WAIT`/`DONE`/`FAIL` controls) into OpenDive typed `Action`s, tracking the
  current pointer for omitted x/y and pointer-relative drags. Scripted
  `agent_actions` traces run through the `Executor` with the `MockPlatform`
  (fresh observation per input step, default permission policy); unsupported
  press/release primitives and raw PyAutoGUI strings are rejected, and task
  `config`/`evaluator` code is never executed. Tasks without a trace report
  `blocked`. Adds `benchmarks/external/` (README + synthetic smoke tasks),
  recorded smoke run (2 pass, 0 fail, 1 blocked), 7 CLI unit tests and a CI
  step. Protocol smoke only — not an official OSWorld/WindowsAgentArena score.
- **Hex dictation in the composer/overlay** (partials into the composer,
  auto-start of an installed but closed Hex, scoped dictation events, status
  card in Settings -> Voice).
- **Built-in Windows OCR** (`Windows.Media.Ocr` via WinRT in
  `companion-perception`), used automatically when Tesseract is absent.
- **Deterministic move-pointer intent** in ES/EN ("mueve el ratón a X,Y").
- **Planner robustness:** semantic re-observation right before modifying
  actions, retry on transient stale mismatches while semantic state is
  unchanged, empty-response nudge retry, assistant tool calls preserved in
  flattened OpenCode transcripts, spoken `ask_user` continuation.
- **Provider editing and model discovery:** ProviderStatus carries non-secret
  base URL / key env / default model / remote authorization fields; provider
  cards are prefilled and testable; saving preserves stored inline keys,
  headers and default models; the first free OpenCode model is preselected
  when no default is configured.
- **OpenCode-style neutral UI:** near-black surfaces, hairline borders, Inter +
  mono type, restrained blue accent (no yellow), SVG icons, Enter sends /
  Shift+Enter newline, send-to-stop button, background model discovery, EN/ES
  i18n.
- **Automated everyday-tasks benchmark:** `opendive bench daily [--json]` runs
  D1-D5, D9-D12 and D14 of `benchmarks/daily-tasks.md` on the mock backend
  (recorded run: 10 pass, 0 fail, 2 partial, 2 blocked), exits non-zero on
  failures and is wired into CI; raw results recorded under
  `benchmarks/results/2026-12-15-daily-tasks-windows-mock.md` and
  `benchmarks/results/2026-12-15-windows-latency-500.md`.
- **HUD/Tauri automated tests:** extracted DOM-free `liveHudCore.ts` helpers
  with 11 Node tests (monitor/DPI mapping, monitor ownership, cursor
  transforms, question anchor/clamping, dictation status, result matching,
  Enter/IME send, dictation text merge), plus 3 Rust tests for the Tauri HUD
  event flags, per-monitor HUD URL and `live-*` capability.
- Docs: `docs/user-guide/USAGE_SUMMARY.md` (English + Spanish), README,
  GETTING_STARTED, PRIVACY, BENCHMARKS and STATUS updated.
- **Code Mode live-server fixes:** `OpenCodeClient::list_sessions` now sends
  the V2-valid `order=desc` query (the live server rejects `order=updated`
  with HTTP 400), V2 assistant messages with a `content` array (reasoning +
  text blocks) are parsed into message text, the Code view loads the initial
  OpenCode status from the snapshot, and partial session/agent/model load
  errors no longer discard a successful connection. Added a runtime mock V2
  test covering connect/auth, sessions, messages, agents, models, providers,
  prompt body mapping, SSE event forwarding and interrupt.
- **Accessibility: Markdown/code contrast, dialogs and expanded live audit:**
  the live audit now injects real `marked` + `highlight.js` Markdown/code
  output, clicks Save to audit a toast, and opens the delete-all dialog to audit
  dialog semantics, focus inside, Escape close and focus restoration; it also
  verifies every clicked Settings tab and nav button actually became active.
  Found and fixed 22 light-theme code-block contrast failures (dark hljs
  palette on the light code background) with an AA light palette, and added
  modal focus capture/Tab trap/Escape close/focus restore. 45 checks across
  light/contrast/dark themes pass; 2 new accessibility tests (23 total).
- **Accessibility themes + UIA inspection:** added reproducible
  `apps/desktop/scripts/a11y-audit.mjs` (`npm run a11y:audit`), which switches
  the real app through light, high-contrast and dark themes and audits every
  view and Settings tab (33 checks, 0 unnamed controls/placeholder-only
  fields/duplicate ids/contrast failures, opacity-aware). Removed opacity
  dimming from disabled provider cards to preserve text contrast. UIA tree
  inspection of the WebView2 window found 18 focusable controls with 0 unnamed
  and verified UIA InvokePattern on Settings/Chat; Narrator is installed,
  NVDA is not, and human screen-reader listening remains pending.
- **Accessibility automated audit:** added 10 Node tests for WCAG AA contrast
  in dark/light/high-contrast themes, badge composites, focus accent, reduced
  motion, landmarks, live regions, dialogs and label association; fixed
  low-contrast tokens, added active-row contrast overrides, explicit
  `:focus-visible` outlines for inputs/selects, associated `field()` labels
  and aria-labels in Code view. Live CDP DOM + keyboard audit found 0 issues
  across all main views and 7 Settings tabs; report in
  `docs/accessibility/AUDIT_2026-12-15.md`.

### Fixed

- **Live HUD agent cursor stayed at the monitor centre:** semantic actions
  (`focus_element`, `invoke_element`, `set_element_value`), keyboard actions
  (`type_text`, `press_keys`), coordinate-less scrolls and window actions
  (`focus_window`, `move_window`, minimize/maximize/close) published
  `agent_cursor` events without coordinates, so the overlay pinned the cursor
  at the monitor centre and never moved. `PlatformBackend` now exposes
  best-effort `element_bounds` and `focused_element_bounds` (implemented on
  Windows via UIA `CurrentBoundingRectangle`/`GetFocusedElement` and on the
  mock backend from its accessibility tree), and the executor resolves the
  target element/focused control/window rect centre before publishing
  `AgentCursor`. The HUD cursor now follows the focused element/field the
  agent is typing into or invoking instead of staying centred.
- **Unified assistant routing (no more "I can't control the browser"):**
  every non-attachment message in the chat, overlay and voice paths is now
  offered to the desktop agent first (`start_live`: deterministic intents or
  the tool-calling planner) instead of only messages that matched a narrow
  frontend/backend action heuristic; plain streaming chat is only the fallback
  when no tool-capable model is available. The planner system prompt now
  states explicitly that it has desktop tools and must operate the browser
  (inspect windows/accessibility, focus the address or search field, type,
  press keys, verify) instead of refusing, and old assistant refusal messages
  are filtered out of the recent-session context fed back to the planner.
- **Spaced DSML markers / flattened JSON tool args:** DeepSeek on the live
  OpenCode service emits `<｜DSML｜ calls>`, `<｜DSML｜ invoke name="...">`,
  `<｜DSML｜ parameter ...>` and `</｜DSML｜ invoke>` with whitespace between
  the marker and the keyword, which the previous parser and markup filter did
  not recognize, so raw tool markup leaked into the task summary and no tool
  ran. DSML markers are now canonicalized (whitespace/case/bar-width
  tolerant) before parsing, stripping and streaming filtering; parameter
  objects nested under a single `arguments` key are unwrapped; and flattened
  JSON calls such as `{"tool":"finish_task","success":false,"summary":"..."}`
  keep their top-level arguments. Verified with a real
  `opendive --mock live "y búscame el personal de Mido Dev."` run against the
  local OpenCode Go DeepSeek model: it parsed both JSON and spaced DSML tool
  calls, executed `read_accessibility_tree`, `capture_screen`, `open_path`
  and `list_windows`, and finished with a clean prose summary (no DSML).
- **Voice phrase cutoff fix:** the energy VAD hangover was 400 ms, so
  natural pauses split a single sentence into several tiny segments ("Genial.",
  "was coming.", "Mido Dev.") and triggered the planner immediately. The
  default end-of-turn silence is now 1200 ms, so continuous voice waits for a
  finished phrase (push-to-talk still finalizes on release). Audio-level events
  are published more frequently (every 2 capture frames).
- **Real microphone-reactive listening UI:** replaced the fake CSS bar wave and
  expanding orb pulse with real audio-level visualizers driven by
  `voice.audio_level` events: the top capsule shows five level bars (only in
  Listening mode instead of the old pulsing dot), the chat voice strip bars
  follow the mic RMS, and the minimal orb ring/mark softly scale and brighten
  with the real microphone level (`normalizeMicLevel` in `liveHudCore.ts`).
  Reduced-motion disables the transitions/animations.
- **Raw DSML/tool commands printed in chat:** DeepSeek/OpenCode models can emit
  full-width DSML (`<｜DSML｜calls><｜DSML｜invoke name="...">...</｜DSML｜invoke></｜DSML｜calls>`)
  or XML tool markup even in plain chat. The provider now parses full-width
  DSML invokes/parameters as tool calls in Live/planner mode, strips all
  DSML/XML blocks from planner prose, and runs a streaming `MarkupFilter` in
  chat mode so raw tool markup never reaches the UI (normal text still streams).
- **Bare website/URL follow-ups:** `LinkedIn`, `infojobs.net` or a pasted URL
  now resolve deterministically to `OpenWebsite` (frontend and backend), so a
  short reply to "¿qué link abro?" opens the site instead of falling into chat
  and answering that no desktop tool is active.
- **Continuous interaction session:** companion/orb voice keeps the same voice
  session across utterances (instead of `start_live(None, ...)` creating a new
  chat per phrase), and `start_live` passes the recent conversation context to
  the planner so follow-ups/corrections keep continuity.
- **"provider 'opencode' is disabled" / network error on chat:** old configs
  saved the built-in OpenCode provider disabled while still discovering its
  models, and the legacy `http://127.0.0.1:4096/v1` placeholder overrode the
  discovered local service port. Config version 1 now migrates legacy configs
  once (enabling OpenCode; later intentional disables stick), `build_opencode_client`
  prefers `OPENCODE_SERVER_URL` / live service discovery over the legacy 4096
  default, successful model refresh re-syncs the runtime provider client, and
  user-facing errors explain how to fix a disabled OpenCode provider or an
  unreachable local service instead of showing the raw backend string.
- **Hex speech recognition auto-detection:** when Hex is installed and no ASR
  engine was configured, starting continuous voice now launches/waits for Hex,
  persists `asrEngine = "hex"`, discovers its `local-api.json` endpoint/token,
  selected model (`?model=parakeet_v3`) and language, and sends
  `POST /transcriptions` correctly (previously it defaulted to port 7777 with
  no token/model, so Hex was incompatible and continuous voice showed "choose
  Hex, whisper.cpp or an OpenAI-compatible ASR"). The ASR error text now
  mentions Hex auto-detection. Locale tags such as `en-US`/`es-ES` are reduced
  to Hex's primary language codes (`en`/`es`), and if Hex still answers
  `unsupported-model` for a language/model combination the request is retried
  without the language hint (with a clear error if the model itself is
  rejected).
- **Logs & UI cleanup:** the desktop app writes tracing logs to
  `<data dir>/opendive.log` (capped at ~2 MB) and Settings → Doctor shows the
  path with an "Open folder" button. The redundant Chat nav button is gone, the
  old square OpenDive brand mark was replaced by the pointer-cursor mark in
  the sidebar/welcome (and the app/tray/installer icons were regenerated from
  the cursor SVG).
- Chat no longer refuses desktop requests ("No puedo manejar tu navegador desde
  este modo"): action requests route to the Live agent, `CHAT_SYSTEM_PROMPT`
  no longer tells the model to redirect to Live/Guide Mode, and non-companion
  voice action requests also run through the desktop agent.
- "abre infojobs" / "metete en infojobs" no longer fail with
  `ShellExecuteW failed for 'infojobs' (code 2, Win32 error 2)`; known website
  aliases and URLs open through `open_path`.
- Live planner models that emitted DeepSeek/DSML XML tool calls
  (`<tool_call><function=open_path>...</function></tool_call>`) no longer show
  a false "Completed" summary with raw XML/`<tool_result>` markup; the calls
  are parsed and executed, and leaked markup is stripped.
- Session rows no longer nest an interactive delete button inside a
  `role="button"` container (axe `nested-interactive`), and the Settings →
  Models scrollable list is focusable (axe `scrollable-region-focusable`).
- Event JSON fields are camelCase (`rename_all_fields = "camelCase"`), fixing
  frontend handling of streaming, task, confirmation, voice and OpenCode
  events that previously used snake_case on the wire.
- Live Mode no longer picks an unreachable local model; it probes providers in
  rank order and uses the first reachable tool-capable model.
- Loading a newly created session no longer clears the live streaming state.
- Saving provider settings from the UI no longer wipes stored inline API keys.
- OpenCode V2 provider no longer lets the remote model invoke OpenCode's own
  shell/file/browser tools (denied per temporary session) and no longer ignores
  the selected model (bound at session creation).
- Resolved all workspace clippy findings; removed unused workspace/crate
  dependencies and made member crates inherit `authors`/`rust-version`. CI
  now enforces `cargo clippy --workspace --all-targets -- -D warnings`, runs
  `npm test`, Tauri lib tests and `bench daily`.

## [0.1.0] — 2026-12-15 (unreleased development milestone)

### Added

- Renamed project to **OpenDive** (formerly provisional "OpenCode Companion")
  to keep a clearly independent identity.
- Rust workspace: protocol, events, security, storage, task, models, opencode,
  computer executor, platform trait, Windows backend, macOS/Linux experimental
  adapters, voice, perception, plugins, planner, runtime.
- Permission engine with risk classification, specific confirmations bound to
  action digests, scoped grants, always-blocked categories and expiry.
- Local emergency stop (hotkey/tray/button/voice) independent of any model;
  task generations and stale-observation guards.
- SQLite storage for sessions, messages, settings, action log, optional memory.
- Model providers (OpenAI-compatible SSE + native Anthropic), registry,
  capability routing, Offline/Free/Private cloud/Hybrid profiles, network
  policy gate, secret redaction.
- OpenCode **V2** client (HTTP/SSE) with service discovery and CLI fallback for
  Code Mode.
- Planner: deterministic ES/EN intent router, injection-safe prompt wrapping,
  full tool-calling agent loop with confirmations, honest failure reporting,
  loop/stall detection, budgets.
- Voice Mode: adaptive-energy VAD, PCM/WAV, OpenAI-compatible ASR/TTS, whisper
  CLI, Hex adapter, Windows SAPI, playback with barge-in, wake word, local
  emergency phrases.
- Perception: frame hashing/diff regions, observation store, Tesseract OCR
  adapter, OpenAI-compatible visual grounding, bounded perception engine.
- Plugins: versioned manifests, registry, MCP stdio client (timeouts,
  cancellation, crash detection).
- Guide Mode geometry: element-anchored annotations, rebinding on window/monitor
  changes, clamping, stale detection.
- CLI `opendive` (doctor, chat, ask, live, voice, models, providers, sessions,
  permissions, config, data, guide, bench latency, opencode).
- Desktop app (Tauri v2 + TypeScript): chat with streaming/Markdown/code/
  attachments/search/ephemeral chats, global overlay (`Alt+Space` configurable),
  Live Mode with confirmation dialogs and action timeline, Guide Mode with
  per-monitor click-through overlays, Code Mode, Settings (models, voice,
  permissions, data/privacy, accessibility, doctor), tray, notifications, EN/ES,
  light/dark/high-contrast themes, reduced motion, text scaling.
- Documentation: README, user guide, threat model, privacy, security,
  accessibility, extension guide, testing, benchmarks, ADRs, OpenCode proposal,
  and verified research notes with sources.
- CI workflows for formatting, clippy, tests, frontend build, cargo audit,
  secret scanning, SBOM and unsigned release artifacts.

### Known limitations

See `STATUS.md` for verified vs experimental/pending items.