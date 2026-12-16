# Status

Last updated: 2026-12-16. This file reflects what is **actually verified** in
this repository versus experimental, pending or blocked. Nothing here is a
claim of parity with any commercial product.

Project renamed from "OpenCode Companion" to **OpenDive** on 2026-12-15 to
avoid implying affiliation with OpenCode. OpenCode remains an optional
integration for Code Mode.

## Development branch evidence (2026-12-16)

- **Debian 13 x86-64, headless:** `npm run tauri build -- --debug --bundles deb`
  completed from `apps/desktop`. Package inspection found the native
  `opendive-desktop` binary, its desktop launcher and ALSA, GTK, WebKitGTK and
  tray dependencies. Native `opendive --json doctor` reported Linux headless,
  Offline, no configured providers, no microphone devices and no actions.
- **Companion orb:** opening the mode does not start capture on this branch.
  The simulated browser exercised start/pause, an unacknowledged pause,
  emergency stop while Start is pending, and returning with Escape.
- **Trayless and Wayland fallback:** Rust tests cover the close policy and
  when to skip the X11 shortcut plugin. Isolated EN/ES browser fixtures
  exercised the keyboard Overlay button and saving settings without replacing
  a shortcut on an unsupported session. These are not native desktop results.
  See the [manual desktop checks](docs/development/TESTING.md#manual-trayless-linux-check).
- **Microphone discovery without recording:** the CLI and Offline Doctor
  distinguish a valid empty ALSA configuration from a missing or malformed
  configuration. The simulated desktop can retry a probe without starting
  a capture or discarding a selected microphone. A reported input is not
  proof of recording or permission.
- **Debian metadata:** the Debug bundle built on Debian 13 x86-64 reported
  `open-dive`, `0.1.0` and `amd64`, with the expected dependencies and
  launcher. The staging and verification commands accepted the native bundle
  and rejected a synthetic older package renamed to match. No signing,
  installation or publication was performed.
- **Offline desktop startup:** Rust tests verify that snapshot generation
  never polls the OpenCode and Hex status probes in Offline. A keyboard
  walkthrough of the compiled interface verified no automatic model
  discovery or audio capture, continued use of cached local models and
  explicit model discovery and Hex refresh. The UI walkthrough used a
  simulated bridge, not a native desktop.
- **Explicit OpenCode check in Offline:** CLI tests distinguish blocked
  configuration from a stopped local service. A disposable loopback HTTP
  fixture verified direct status checks and refusal to follow redirects.
  No external endpoint was contacted.
- **Confirmation keyboard focus:** isolated Chromium exercised queued
  confirmations from Chat and Overlay, including an out-of-order reply and a
  disappearing opener. Focus stays on Deny when the next request opens and
  returns to the preceding control or composer after the queue clears.
  Native focus switching and screen readers were not tested.
- **Guide preflight:** native Linux CLI rejected Guide in a headless session
  before looking for a model. Mock-runtime tests confirmed the accessibility-only
  path skips frames, and isolated Chromium showed EN/ES capability warnings
  without invoking capture or asking for permission. No native desktop,
  compositor-specific capture or permission dialog was exercised.
- **Not tested here:** installing the package, opening its GUI on a user's
  desktop, Linux X11/Wayland actions, Windows/macOS packaging on this branch,
  and physical microphone input. The test environment could not open the
  Unix socket needed by its virtual X server. No installer was published.

## Verified in this milestone (automated tests pass on Windows 11)

Run `cargo test --workspace` to reproduce. `cargo clippy --workspace --all-targets -- -D warnings` is clean (0 warnings/errors) and CI enforces it. Highlights:

| Area | State | Evidence |
|---|---|---|
| Shared protocol contracts (`companion-protocol`) | Verified | Unit tests (serde, validation, risk table) |
| Bounded event bus, drop-oldest queues (`companion-events`) | Verified | Unit tests (ordering, lag, drop-oldest, latest-value) |
| Permission engine, grants, confirmations, injection screening, redaction, emergency matcher (`companion-security`) | Verified | 30 unit tests incl. adversarial injection, expiration, one-use digest binding, always-blocked categories |
| Task state machine, generations, cancellation, loop/stall detection (`companion-task`) | Verified | 16 tests incl. stale-generation rejection |
| SQLite storage, search, cascade, export/delete (`companion-storage`) | Verified | 22 integration/unit tests |
| Providers OpenAI-compatible + Anthropic, SSE streaming, tool-call accumulation, cancellation, network policy, registry/router (`companion-models`) | Verified against local mock HTTP servers | Provider/router tests |
| OpenCode **V2** client + chat/Live provider + Code Mode bridge + account linking (incl. full-width `<｜DSML｜invoke>` parser, streaming DSML/XML markup filter for chat) (`companion-opencode` / runtime) | Verified against mock V2 servers + live local service (API and desktop UI) | 16 unit + 6 integration + 5 runtime mock tests (provider chat/tools incl. spaced DSML invoke/parameter parsing, DSML/XML `<function=...>` fallback, flattened JSON arguments and `<tool_result>` stripping, Code Mode connect/lists/prompt/SSE/interrupt, OpenCode account linking/key/activate/remove/OAuth with secret stripping and model refresh); fixed `list_sessions` query to `order=desc` and V2 assistant `content` array parsing; real `opendive --mock live "y búscame el personal de Mido Dev."` against local OpenCode Go DeepSeek parsed JSON + spaced DSML calls, executed `read_accessibility_tree`/`capture_screen`/`open_path`/`list_windows`, and finished with clean prose (no raw markup); live UI Code Mode flow verified earlier; **live account UI verified against local OpenCode V2**: Settings → Models lists stored OpenCode Go credentials (`OpenCode Go`, active `OpenCode Go 2`), Discover exposes Go models, and desktop chat with `opencode/opencode-go/muse-ember-1.1-free` returned "hola-muse-go" (CLI also "ok-go-muse"); anonymous OpenCode free tier still returned "Free usage limit reached"; live Code Mode UI prompt with model switch to `opencode-go/muse-ember-1.1-free` (agent `plan`) streamed "hola-code-muse" after fixing session model/agent binding and `open_code_event` casing; session deleted 204 |
| Action executor: policy, confirmation flow, stale generation/observation/window rejection, postcondition verification, AgentCursor events with target coordinates for click/move/drag/scroll and semantic focus/invoke/value, focused typing and window actions (`element_bounds` / `focused_element_bounds` via UIA) (`companion-computer` / `companion-windows`) | Verified with mock platform + real Windows actions via runtime | 18 tests incl. AgentCursor coordinates before click and semantic invoke/focus/typing target coordinates; real MovePointer run moved the cursor 518,362 -> 780,420 in 167 ms; real Windows UIA focus-bounds read compiles into release build |
| Planner: ES/EN deterministic intents (incl. move_pointer and website/URL aliases such as `metete en infojobs` → `OpenWebsite`), unified desktop-agent routing for all non-attachment chat/overlay/voice input, planner prompt rule requiring tool use instead of refusing browser/computer tasks, single nested `arguments` unwrapping, guide geometry, injection-safe prompt building, full agent loop (tool calls, confirmations, denial honesty, cancellation, loop detection, retries, ask_user voice answer continuation, empty-response retry, semantic pre-execution re-observation, `annotate` overlay tool with element/relative coordinate resolution) | Verified | 27 unit + 13 agent-loop integration tests; real planner run read screen text `MANZANA 42` via OCR and another asked a short question through the HUD; real OpenCode Go DeepSeek emitted 9 `pen` strokes for "dibuja un gato" and `card`+`arrow` for a bubble/arrow request through `annotate` |
| Voice: PCM/VAD (1200 ms end-of-turn hangover), OpenAI-compatible ASR/TTS HTTP mocks, Hex ASR model/language query normalization + retry, SAPI adapter, wake word, emergency-first controller, barge-in, state machine, real mic-level visualizers in status pill/voice strip/orb (`companion-voice` / desktop) | Verified (unit, no hardware) | 79 companion-voice tests + 34 desktop tests (incl. `normalizeMicLevel`); real microphone/speaker paths not exercised automatically |
| Perception: frame diff/regions, observation store, OCR parsing, grounding mock, bounded engine, built-in Windows OCR (`Windows.Media.Ocr` via WinRT) | Verified unit + live on this Windows 11 machine | 37 tests; real `ocr_screen` read 1045 characters in ~107 ms; Notepad text `MANZANA 42` read correctly by planner |
| Plugins: manifest validation, registry, MCP stdio client with Node fixture (`companion-plugins`) | Verified | 33 tests (initialize/list/call/error/timeout/cancel/crash/shutdown) |
| Windows 11 backend (`companion-windows`): UIA tree, window/process/clipboard/file ops, GDI capture, SendInput | Verified for safe live checks on this Windows 11 machine | 15 tests passed, 2 destructive/manual tests ignored (never run automatically) |
| Runtime facade: chat streaming, ephemeral isolation, cancellation, deterministic Live intents, Live confirmation approve/deny, emergency stop, remote authorization, settings persistence, legacy-config migration (version 1 enables built-in OpenCode once), live OpenCode discovery over legacy 4096 URL, save-provider preservation, data deletion, action log, Guide Mode, voice emergency + chat, Hex ASR auto-detection/model query, doctor, preview, OpenCode error handling, OpenCode V2 provider, Hex dictation + spoken question window, Code Mode bridge | Verified | 22 integration tests + 4 runtime unit tests with mock platform + mock LLM/V2/Hex servers; manual ignored `real_voice` test against real Hex 3.8.1 returned a transcript after a 6.4 s capture; live temp-home migration check with the real OpenCode Go model returned `ok-migracion`; live CDP check with Hex 3.8.1 running started continuous voice automatically and persisted `asrEngine=hex` (Hex `POST /transcriptions?model=parakeet_v3` answered HTTP 200; human speech through it still pending) |
| CLI (`opendive`): doctor, chat/ask, live, voice simulate, models, providers, sessions, permissions, config, data, guide, bench latency, bench daily, bench external (OSWorld/WAA action-bridge smoke harness), opencode | Verified with `--mock`/`--json` + automated tests | `bench daily` (mock backend): 10 pass, 0 fail, 2 partial (D8/D13 automated-test references), 2 blocked (D6/D7 need live planner model, free quota exhausted), recorded in `benchmarks/results/2026-12-15-daily-tasks-windows-mock.md`; `bench latency --iterations 500` recorded in `benchmarks/results/2026-12-15-windows-latency-500.md`; `bench external`: 2 pass, 0 fail, 1 blocked (no-trace task) on synthetic OSWorld/WAA-shaped smoke tasks with scripted `computer_13` traces through the Executor + MockPlatform, 7 CLI unit tests, recorded in `benchmarks/results/2026-12-15-external-harness-windows-mock.md` (**protocol smoke only, not an official OSWorld/WindowsAgentArena score**) |
| Desktop app (Tauri v2 + TypeScript): OpenCode-style neutral UI (no yellow), **single Chat surface** (no Chat/Live/Guide/Code nav buttons; action requests typed in Chat route to the desktop agent; Guide/Code panels live under Settings → General → Tools), pointer-cursor brand mark everywhere (old square OpenDive mark removed; app/tray/installer icons regenerated from the cursor SVG), file logs (`<data dir>/opendive.log`, Settings → Doctor shows path + Open folder) and friendlier OpenCode errors, overlay/settings, Enter sends / Shift+Enter newline, send-to-stop for chat and Live tasks, Hex composer mic, Live HUD overlays (agent cursor, caption, ripples, drag trail, floating question next to cursor, voiced answer state), prefilled/testable provider cards, Code Mode live flow, OpenCode/OpenCode Go account panel (link key, device OAuth, switch/remove, refresh models), Minimal Companion orb mode (cursor-mark orb + pause/resume badge, no chat; voice→Live tasks), continuous always-listening toggle + barge-in, top-center floating pill (cursor mark, Listening/reasoning detail, red square Stop; rounded, no shadow), auto-discovered OpenCode Go models in picker, Stop wording, dictation mic finish fix, tray, hotkey, confirmations, i18n EN/ES, themes, accessible labels/focus/contrast | Verified by build, automated tests, CDP-driven desktop runs + screenshots and live DOM + axe-core + UIA accessibility audits on Windows 11 | `npm test` (Node test runner): 33 tests pass (HUD/status core incl. double-Esc kill switch and status reducer + desktop-intent routing + accessibility contrast/ARIA/keyboard/modal focus/dictation regression); `cargo test --manifest-path apps/desktop/src-tauri/Cargo.toml --lib`: 3 Tauri tests pass; live Code Mode UI verified against local OpenCode V2 service; live CDP check on the release build: sidebar shows only Chat, Settings → General → Tools opens Guide/Code, and sending "¿Qué ventanas tengo abiertas?" in Chat executed the deterministic Live task and showed the real window list in the chat transcript; `npm run a11y:audit` (custom DOM checks + vendored axe-core 4.10.2 wcag2a/2aa/21a/21aa) walked Chat, Chat + rendered Markdown/code fixture, Guide, Code, all 7 Settings tabs, a Save toast and the delete-all dialog (open/Escape/focus restore) in light/contrast/dark themes: **81 checks, 0 failures** (0 unnamed, 0 placeholder-only, 0 duplicate ids, 0 contrast errors, 0 axe violations, 0 modal focus errors); UIA tree inspection earlier: 19 interactive controls, 18 focusable, 0 unnamed focusable, UIA InvokePattern on Settings/Chat works; OpenCode account panel controls are labelled via `field()`; top-center status pill verified live via CDP earlier; minimal orb verified live via CDP (bottom-center 962,1010 CSS on 2560×1440@1.25, cursor mark, no shadow, border-radius 50%, auto-listening, click → paused with play badge, click → listening with red square badge) (see `docs/accessibility/AUDIT_2026-12-15.md`) | `tsc` + Vite clean; NSIS installer `OpenDive_0.1.0_x64-setup.exe` (5.68 MiB, unsigned) built; UI launched; settings provider Test showed "OpenCode: Reachable · 47 models"; Enter sent a chat message (Shift+Enter did not) and streamed reply rendered; deterministic Live "lee lo que aparece en pantalla" ran Windows OCR (1045 chars) and showed HUD caption; deterministic "mueve el ratón a 780,420" moved the real cursor (518,362 -> 780,420) and HUD showed cursor at (775.7,417.3), caption, ripple and ✓; real planner ask_user showed the floating question bubble next to the cursor and the real Hex voice window produced a transcript displayed as "You: ..." in the HUD; drag trail / question / listening / answered HUD states also verified visually with screenshots via the event protocol |

## Experimental / verified only partially

- **macOS backend** (`companion-macos`): AppleScript/CLI adapter, capability
  detection, unit tests of builders/parsers pass, compiles everywhere, but
  **not executed on macOS hardware yet**. Accessibility/capture/input may
  require TCC permissions and `cliclick`; marked experimental.
- **Linux backend** (`companion-linux`): X11/Wayland capability detection,
  wmctrl/xdotool/ydotool/wtype/grim parsers and builders tested; **not executed
  on Linux hardware yet**. AT-SPI accessibility tree is **not implemented**
  (returns Unsupported) — visual tools are the fallback.
- **Windows OCR**: built-in `Windows.Media.Ocr` adapter is implemented and ran
  on this Windows 11 machine (Tesseract is still used first when installed).
  Language coverage depends on installed OCR language packs, there is no
  per-word confidence, and non-Windows targets still report `Unsupported`.
  Very small frames may return empty text or a backend decoder error.
- **Voice capture/playback hardware**: implemented with `cpal`/`rodio`/SAPI; not
  exercised by automated tests. Streaming ASR uses chunked re-transcription
  over HTTP/CLI engines, not a native streaming decoder.
- **Hex integration**: composer dictation and Live `ask_user` spoken window
  now use Hex's documented local capture API (`/capabilities`, `/dictations`,
  `/partials`, heartbeat, `/finish`, `/cancel`) with automatic discovery and
  optional auto-start. Verified against Hex 3.8.1 running on this machine: a
  real 6 s capture finished with a transcript (manual ignored test) and the app
  displayed the HUD listening/answer states. Hex partials are not always
  emitted (GPU streaming dependent), Hex has no end-of-turn detector so spoken
  questions use a fixed 6 s window, and ambient microphone audio in the test
  environment produced variable transcripts; the Voice Mode ASR `hex` engine
  setting remains separate/experimental.
- **Visual grounding**: OpenAI-compatible vision grounding adapter + OCR
  short-circuit implemented and tested against mocks; real local VLM
  grounding quality/latency not benchmarked yet.
- **Plugin host/planner exposure**: manifests + MCP client are implemented and
  tested; the planner does not yet expose plugin tools as callable tools
  (Action::CustomTool is policy-classified and requires confirmation).
- **Autostart**: Windows registry Run entry written by the desktop app on
  setting change; not tested across reboot in this milestone.
- **Guide and Live HUD overlays**: created per monitor, click-through,
  transparent, preloaded and always-on-top. Single-monitor (1920x1080) HUD
  cursor/caption/ripple/trail/question states were verified visually; live
  multi-monitor DPI behavior and hover across mixed-DPI monitors are not
  manually verified here (only programmatic per-monitor coordinate handling).
- **Notifications**: tray + emergency notification wired through
  `tauri-plugin-notification`; permissions prompts depend on OS settings.

## Pending / not done

- End-to-end manual validation against real third-party apps and official
  OSWorld / WindowsAgentArena VM runs. The own daily-tasks benchmark is
  automated for deterministic/safety/security/privacy scenarios on the mock
  backend (`opendive bench daily`); its real-model scenarios (D6, D7, live
  Guide D13) and the GUI modal replay of D8 remain pending. The external
  harness (`opendive bench external`) now lowers OSWorld `computer_13`
  actions to typed OpenDive actions and smoke-tests scripted traces through
  the Executor on the mock backend (2 pass / 0 fail / 1 blocked), but real VM
  controllers, live agent traces and official evaluators are not wired yet
  and no external score is claimed.
- OpenCode's anonymous free tier still returns "Free usage limit reached", but
  the linked OpenCode Go account works. Re-tested with
  `opencode/opencode-go/muse-ember-1.1-free`: D6 (move sandbox file, specific
  confirmation approved, file verified moved) and D7 (Firefox → focus →
  Google search URL) completed on the mock backend; live Guide produced
  grounded steps on mock and real Notepad (read-only); a real Code Mode UI
  prompt streamed "hola-code-muse" and the session was deleted (204). Recorded
  in `benchmarks/results/2026-12-15-go-muse-live-multistep.md`. D6 (move
  sandbox file, specific confirmation, verified content) was ALSO executed on
  the real Windows backend in a throwaway `%TEMP%\opendive-d6-real-sandbox`
  (PASS); D7 on a real desktop remains pending (Firefox is not installed and
  the user's active Chrome/Notepad session was not disturbed), as do real
  OSWorld/WindowsAgentArena VM runs.
- Privacy/safety adaptations from Freefall are in place (password fields never
  read in Windows UIA, stronger secret redaction at error boundaries, Esc×2
  kill switch in the focused app window); a global OS keyboard hook for Esc×2
  in other apps is not implemented.
- Continuous always-listening voice / minimal orb: the capture loop, pause/
  resume toggle, barge-in (speech start cancels TTS and in-flight chat), Live
  routing in companion mode and orb UI were verified with unit tests and a live
  CDP/mock-ASR run; real human speech end-to-end (microphone → ASR → spoken
  Live task) was NOT verified here (no human speech/speaker available) and the
  orb auto-detects and launches an installed Hex service (persisting
  `asrEngine = "hex"` and using its selected model/token); otherwise it needs
  an ASR engine configured in Settings → Voice (Hex, whisper.cpp or
  OpenAI-compatible) or it shows an error state. Like Skydive's realtime
  audio/video token streaming (a duplex multimodal model) is not implemented:
  OpenDive uses VAD-segmented capture + ASR + Live Mode task per utterance.
  Pause on physical mouse/keyboard input and raw always-on screen video into
  the planner remain pending.
- Real human speech through the microphone was not available in this
  environment; Hex captured ambient audio in the manual voice test.
- Accessibility: automated token/syntax contrast tests (dark/light/high-contrast),
  an 81-check live DOM + keyboard + vendored axe-core 4.10.2 (wcag2a/2aa/21a/21aa)
  audit across all three themes (including Markdown/code blocks, toast,
  delete-all dialog focus/Escape/restore, and axe scans of all visited states,
  0 violations) and a UIA screen-reader-facing tree/InvokePattern inspection
  are recorded in `docs/accessibility/AUDIT_2026-12-15.md`. Still pending:
  manual listening with Narrator (installed) / NVDA (not installed), OS
  high-contrast + 200% zoom manual pass, and other dialogs/HUD overlay windows
  in the live scanner (automated axe scans are not a WCAG conformance claim).
- Code signing, notarisation, reproducible builds and signed auto-updates (no
  certificates exist here; builds are unsigned).
- Linux/macOS hardware verification and installers validation.
- Model streaming tool-call edge cases beyond mock providers (live provider
  smoke tests with real keys were not run here).
- Voice wake word in streaming path uses transcript-based detection; local
  acoustic wake-word model not integrated.
- OpenCode Code Mode UI flows were exercised against the live local V2 service
  (connect, session list, agents/models, create session, messages, cleanup).
  Sending a model prompt/streaming reply through the Code Mode UI against a
  live model was not re-run because the free-tier quota was exhausted; the
  prompt/SSE/interrupt protocol is covered by the mock V2 runtime test.

## Blocked

- Cloud provider live tests: no authorized API keys were provided; not needed
  for local/offline functionality.
- Signing certificates/notarisation: require owner credentials.