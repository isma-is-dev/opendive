# Status

Last updated: 2026-12-15. This file reflects what is **actually verified** in
this repository versus experimental, pending or blocked. Nothing here is a
claim of parity with any commercial product.

Project renamed from "OpenCode Companion" to **OpenDive** on 2026-12-15 to
avoid implying affiliation with OpenCode. OpenCode remains an optional
integration for Code Mode.

## Verified in this milestone (automated tests pass on Windows 11)

Run `cargo test --workspace` to reproduce. Highlights:

| Area | State | Evidence |
|---|---|---|
| Shared protocol contracts (`companion-protocol`) | Verified | Unit tests (serde, validation, risk table) |
| Bounded event bus, drop-oldest queues (`companion-events`) | Verified | Unit tests (ordering, lag, drop-oldest, latest-value) |
| Permission engine, grants, confirmations, injection screening, redaction, emergency matcher (`companion-security`) | Verified | 30 unit tests incl. adversarial injection, expiration, one-use digest binding, always-blocked categories |
| Task state machine, generations, cancellation, loop/stall detection (`companion-task`) | Verified | 16 tests incl. stale-generation rejection |
| SQLite storage, search, cascade, export/delete (`companion-storage`) | Verified | 22 integration/unit tests |
| Providers OpenAI-compatible + Anthropic, SSE streaming, tool-call accumulation, cancellation, network policy, registry/router (`companion-models`) | Verified against local mock HTTP servers | Provider/router tests |
| OpenCode **V2** client (`companion-opencode`) | Verified against a mock V2 server + local status probe | 11 tests; status against the locally installed OpenCode service works |
| Action executor: policy, confirmation flow, stale generation/observation/window rejection, postcondition verification (`companion-computer`) | Verified with mock platform | 16 tests |
| Planner: ES/EN deterministic intents, guide geometry, injection-safe prompt building, full agent loop (tool calls, confirmations, denial honesty, cancellation, loop detection, retries) | Verified | 19 unit + 12 agent-loop integration tests |
| Voice: PCM/VAD, OpenAI-compatible ASR/TTS HTTP mocks, SAPI adapter, wake word, emergency-first controller, barge-in, state machine (`companion-voice`) | Verified (unit, no hardware) | 77 tests; real microphone/speaker paths not exercised automatically |
| Perception: frame diff/regions, observation store, OCR parsing, grounding mock, bounded engine (`companion-perception`) | Verified (unit, mock frame source) | 37 tests |
| Plugins: manifest validation, registry, MCP stdio client with Node fixture (`companion-plugins`) | Verified | 33 tests (initialize/list/call/error/timeout/cancel/crash/shutdown) |
| Windows 11 backend (`companion-windows`): UIA tree, window/process/clipboard/file ops, GDI capture, SendInput | Verified for safe live checks on this Windows 11 machine | 15 tests passed, 2 destructive/manual tests ignored (never run automatically) |
| Runtime facade: chat streaming, ephemeral isolation, cancellation, deterministic Live intents, Live confirmation approve/deny, emergency stop, remote authorization, settings persistence, data deletion, action log, Guide Mode, voice emergency + chat, doctor, preview, OpenCode error handling | Verified | 16 integration tests with mock platform + mock LLM HTTP server (`companion-runtime/tests/runtime.rs`) |
| CLI (`opendive`): doctor, chat/ask, live, voice simulate, models, providers, sessions, permissions, config, data, guide, bench latency, opencode | Verified manually with `--mock` and `--json`; bench runs | Commands tested in this milestone |
| Desktop app (Tauri v2 + TypeScript): chat, overlay, live, guide, code, settings (models/voice/permissions/data/accessibility/doctor), tray, global hotkey, confirmations, i18n EN/ES, themes | Frontend builds clean (`tsc` + Vite, 312 kB JS / 26 kB CSS); Tauri crate compiles; **release build produced an NSIS installer** `OpenDive_0.1.0_x64-setup.exe` (5.45 MiB, unsigned); release binary launched and stayed running with main window "OpenDive" (working set ~33 MB idle, no models loaded), embedded UI rendered and visually reviewed (welcome screen, sidebar, profile badge, composer, model footer) | `npm run build`, `npm run tauri build`, smoke launch + screenshot; full interactive flows with a configured real model still pending manual validation |

## Experimental / verified only partially

- **macOS backend** (`companion-macos`): AppleScript/CLI adapter, capability
  detection, unit tests of builders/parsers pass, compiles everywhere, but
  **not executed on macOS hardware yet**. Accessibility/capture/input may
  require TCC permissions and `cliclick`; marked experimental.
- **Linux backend** (`companion-linux`): X11/Wayland capability detection,
  wmctrl/xdotool/ydotool/wtype/grim parsers and builders tested; **not executed
  on Linux hardware yet**. AT-SPI accessibility tree is **not implemented**
  (returns Unsupported) — visual tools are the fallback.
- **Windows OCR**: returns `Unsupported` honestly; use Tesseract CLI (detected)
  or a vision-capable model for grounding.
- **Voice capture/playback hardware**: implemented with `cpal`/`rodio`/SAPI; not
  exercised by automated tests. Streaming ASR uses chunked re-transcription
  over HTTP/CLI engines, not a native streaming decoder.
- **Hex integration**: adapter for Hex's documented local `/transcriptions`
  service exists; end-to-end with a running Hex install not verified here.
- **Visual grounding**: OpenAI-compatible vision grounding adapter + OCR
  short-circuit implemented and tested against mocks; real local VLM
  grounding quality/latency not benchmarked yet.
- **Plugin host/planner exposure**: manifests + MCP client are implemented and
  tested; the planner does not yet expose plugin tools as callable tools
  (Action::CustomTool is policy-classified and requires confirmation).
- **Autostart**: Windows registry Run entry written by the desktop app on
  setting change; not tested across reboot in this milestone.
- **Guide overlay windows**: created per monitor, click-through, transparent;
  frontend logic tested only via build/type-check; live multi-monitor DPI
  behavior not manually verified here.
- **Notifications**: tray + emergency notification wired through
  `tauri-plugin-notification`; permissions prompts depend on OS settings.

## Pending / not done

- End-to-end manual validation against real third-party apps, virtual machines,
  OSWorld / WindowsAgentArena; own daily-tasks benchmark execution.
- Full accessibility audit with NVDA/Narrator and automated axe/WCAG checks.
- Code signing, notarisation, reproducible builds and signed auto-updates (no
  certificates exist here; builds are unsigned).
- Linux/macOS hardware verification and installers validation.
- Model streaming tool-call edge cases beyond mock providers (live provider
  smoke tests with real keys were not run here).
- Voice wake word in streaming path uses transcript-based detection; local
  acoustic wake-word model not integrated.
- OpenCode Code Mode UI flows against a live server beyond status checks were
  not manually exercised in the app (client protocol verified with mocks and
  local service status).

## Blocked

- Cloud provider live tests: no authorized API keys were provided; not needed
  for local/offline functionality.
- Signing certificates/notarisation: require owner credentials.