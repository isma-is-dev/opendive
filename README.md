# OpenDive

**Any model. Any desktop. Your voice. Your rules.**

OpenDive is an open source (MIT), local-first desktop assistant that
lets you talk to and control your computer with natural language — typed or
spoken — while using **any model**: free models, local models (Ollama,
llama.cpp, LM Studio, vLLM) or your own paid provider. It is an independent,
provider-agnostic alternative to proprietary desktop computer-use features,
and it integrates with [OpenCode](https://github.com/anomalyco/opencode) for
programming tasks.

> **Status:** active development. See [STATUS.md](STATUS.md) for what is
> verified, experimental, pending or blocked. We do not claim parity with any
> proprietary product and we never hide limitations.

OpenDive is an independent community project. It is **not**
affiliated with, sponsored by or endorsed by OpenAI or the OpenCode
maintainers.

## What it does

- **Desktop app + global overlay** (`Alt+Space` on Windows): a compact floating
  chat that opens over any app, accepts text, drag-and-drop files, dictation
  and screenshots, remembers multiple monitors/DPI, can be pinned, expanded to
  a full window and closed without losing the session.
- **Model-agnostic chat:** streaming conversations, persistent history and
  search, ephemeral chats, Markdown/code/tables, attachments, model/provider
  pickers, profiles (Offline / Free / Private cloud / Hybrid), and a model
  registry with capability-aware routing.
- **Live Mode (computer use):** deterministic native actions first (open apps,
  windows, file search, system info, move the mouse pointer, read the screen),
  then **semantic** accessibility-tree actions (Windows UI Automation: invoke
  buttons, set fields), and only as a last resort **visual** actions
  (screenshot, built-in Windows OCR, coordinate grounding). While a task runs,
  a transparent click-through **HUD** draws a visible agent cursor, an action
  caption with the outcome, click ripples and drag trails on the right monitor.
  When the planner needs a clarification it shows a **floating question next
  to the cursor**. Reply by keyboard in the app or overlay, or choose **Use
  microphone** for that question to answer with Hex. Asking a question does
  not activate the microphone.
  Every action goes through policy, specific confirmations and freshness
  checks; stale clicks are rejected and semantically-unchanged screens are
  re-observed right before execution so slow models still work.
- **Voice Mode:** local voice activity detection, streaming partial
  transcripts, push-to-talk and hands-free modes, spoken responses with
  barge-in, and a **local emergency stop** ("para", "detente", "cancela",
  "stop", "cancel", ...) that works without any LLM.
- **Guide Mode:** visual annotations (highlight, arrows, circles, dimming)
  over your apps that follow elements when windows move or monitors change.
- **Code Mode:** delegate to a running OpenCode V2 server (`opencode serve`)
  with sessions, agents, models, permission replies and live event streaming.
- **Extensions:** versioned JSON manifests backed by MCP stdio servers; tools
  require confirmation by default and can never bypass the permission engine.

## Platforms

| Platform | State |
|---|---|
| Windows 11 (x64) | Primary verified platform: UI Automation, GDI capture, SendInput, SAPI TTS, tray/overlay |
| macOS | Experimental adapter (open apps/urls via `open`, scripted window ops, capability detection); **not verified** on hardware in this milestone |
| Linux X11 / Wayland | Experimental adapter (xdg-open/wmctrl/xdotool/grim detection; Wayland limitations reported honestly); **not verified** on hardware in this milestone |

The app reports a live capability matrix in Settings → Doctor so you always
see what your platform/backend can actually do.

## Quick start

Open [GitHub Releases](https://github.com/isma-is-dev/opendive/releases)
and look for a Windows x64 preview. Under **Assets**, download the file
ending in `setup.exe` and `SHA256SUMS.txt` to the same folder. You can
download public releases without signing in. In PowerShell, open that folder
and run the following before installing.

```powershell
$expected, $file = (Get-Content .\SHA256SUMS.txt -Raw).Trim() -split '  ', 2
if ((Get-FileHash -LiteralPath $file -Algorithm SHA256 -ErrorAction Stop).Hash -ne $expected) {
  throw "Checksum mismatch. Do not install this file."
}
```

The checksum checks file integrity. The installer is unsigned and Windows
may show a SmartScreen warning. Only install a build whose source you trust.
When no preview is published yet, follow
[the source setup and platform-specific build guide](docs/user-guide/GETTING_STARTED.md).
Windows 11 x64 is the primary target; Linux and macOS are experimental.

Open OpenDive, press **Alt+Space** and select **List open windows**. This
command requires no account, model download or API key. The welcome screen
shows the active shortcut if Windows reserved the default. For browser
navigation, bring a browser to the foreground, open the overlay and enter
**next tab** or **siguiente pestaña**. Review any permission request.

For a direct web search, try **search Google for Rust async** or **busca en
Bing trenes a Madrid**. **Abre el navegador y busca vuelos a Madrid** uses
Google in your default browser. Name DuckDuckGo or Bing to use either instead.
These shortcuts send the query to the
search engine, require no model and are disabled in Offline. Requests to
compare results or report a price still need a planner and visible evidence.

See [Getting Started](docs/user-guide/GETTING_STARTED.md) for optional
speech recognition, hands-free pause settings and local visual planning.
The new shortcuts, cursor, web searches, voice changes and installer packaging await Windows verification.

### Build from source

1. Install [Rust 1.89 or newer](https://rustup.rs) for the CLI and core, or Rust 1.92 or newer for the desktop app. Install Node.js 20+ (Node 24 recommended for
   `npm test`), npm and (for the UI) MSVC build tools + WebView2.
2. Clone and test:
   ```powershell
   git clone https://github.com/isma-is-dev/opendive
   cd opendive
   cargo test --workspace
   ```
3. Run the CLI: `cargo run -p opendive-cli -- doctor`
4. Run the desktop app:
   ```powershell
   cd apps/desktop
   npm install --no-audit --no-fund --legacy-peer-deps
   npm run tauri dev
   ```
   Build an installer with `npm run tauri build` (NSIS/MSI requires the Tauri
   bundler tools; unsigned builds are produced by CI).

After installing native prerequisites, open a terminal in the repo:

```sh
cd apps/desktop
npm install --no-audit --no-fund --legacy-peer-deps
npm run tauri dev
```

No account, subscription or API key is required to launch. To check native
capabilities without the GUI, run `cargo run -p opendive-cli -- doctor` from the
repository root. Choose a local model or a provider separately.

## Using free and local models

The **Models** settings page lets you add provider instances. Out of the box:

- **Ollama** (`http://127.0.0.1:11434/v1`), **llama.cpp server**
  (`http://127.0.0.1:8080/v1`), **LM Studio** (`http://127.0.0.1:1234/v1`),
  **vLLM** (`http://127.0.0.1:8000/v1`) — local, no API key, work in the
  **Offline** profile.
- **OpenAI-compatible / OpenRouter / DeepSeek / Google / OpenAI / Anthropic /
  OpenCode Zen** — remote providers; keys are read from environment variables
  (e.g. `OPENAI_API_KEY`, `OPENROUTER_API_KEY`, `ANTHROPIC_API_KEY`) or the
  provider config, never logged.
- **Free models in OpenCode** (`opencode/*-free`, e.g.
  `opencode/deepseek-v4.1-flash-free`, `opencode/muse-ember-1.1-free`) are
  included in the built-in catalog and discovered live from the local OpenCode
  V2 service. The **OpenCode** provider can power both chat and Live Mode's
  planner: each request creates a temporary session bound to the selected
  model with **all OpenCode-native tools denied** (shell/file/browser tools can
  never run behind OpenDive's permission engine), bridges OpenDive's own
  planner tools through a strict JSON protocol, streams text deltas and
  deletes the session afterwards. Free-tier quota is controlled by OpenCode
  and can be rate-limited ("Free usage limit reached"); availability and limits
  can change without notice.

Example fully-local setup:
```powershell
ollama pull qwen2.5vl:7b        # or any tool-capable local model
cargo run -p opendive-cli -- models list --local
cargo run -p opendive-cli -- chat -m ollama/qwen2.5vl:7b "Hello, local world"
```

## Voice setup

- **Speech output:** Windows SAPI works out of the box (no download). For
  lower-latency neural voices use any OpenAI-compatible `/v1/audio/speech`
  endpoint (Piper, Kokoro-FastAPI) or the `piper`/`espeak-ng`/`say` CLIs.
- **Speech input:** point OpenDive at a local OpenAI-compatible
  `/v1/audio/transcriptions` endpoint (whisper.cpp server, faster-whisper
  server, speaches), or install `whisper-cli` from whisper.cpp together with a
  GGML model.
- **Hex microphone (composer + Live questions):** if [Hex](https://anoma.ly/hex/)
  is installed, OpenDive discovers its local API automatically
  (`local-api.json`, no endpoint to configure) and starts Hex if it is closed.
  The composer microphone runs a Hex dictation session with live partials;
  Live Mode's `ask_user` tool shows a question next to the agent cursor.
  Reply by keyboard in the app or overlay, or choose **Use microphone** so
  OpenDive captures up to six seconds with Hex and passes the recognized
  answer to the same task. OpenDive does not store raw audio.
- Raw audio is never stored; emergency voice phrases cancel locally before any
  model is consulted.

## OpenCode integration (Code Mode)

Run `opencode serve --hostname 127.0.0.1 --port 4096` (or use the OpenCode
background service; OpenDive also reads `service.json` discovery files).
OpenDive connects over the OpenCode **V2** HTTP/SSE API with Basic auth
(`opencode:<password>` from `OPENCODE_PASSWORD`) and lets you create sessions,
choose agents/models (including free `opencode/*-free` models), send prompts,
watch `session.text.delta` events and interrupt runs. A one-shot
`opencode run` CLI fallback exists when no server is running.

## Permissions and safety

- Read-only and low-risk navigation are allowed by default (configurable).
- Sending messages, publishing, sharing private data, installing software,
  deleting files, closing windows, moving files, writing the clipboard and
  extension tools require **specific confirmation** naming the target and
  consequences, unless you granted a scoped permission for that task/session.
- Purchases and privileged actions can only be approved **once**, never
  persisted. Disabling security controls and capturing credentials are
  **always blocked** and cannot be granted.
- All observed content (screen, clipboard, documents, web, tool output) is
  treated as untrusted data and screened for prompt injection.
- **Emergency stop:** press the emergency shortcut (or tray button, overlay
  button, or say "para"/"stop") to cancel planning, speech and pending
  actions. Generated actions from before the cancellation are rejected.
- Confirmations, grants and audit logs are visible in the app and CLI.

See [SECURITY.md](SECURITY.md), [PRIVACY.md](PRIVACY.md) and
[docs/security/THREAT_MODEL.md](docs/security/THREAT_MODEL.md).

## What data is processed?

- Locally by default: settings, sessions/messages, action log, permissions.
- Remote only when you choose a remote provider/model: your prompt,
  conversation context and attached observations (e.g. window titles,
  accessibility summaries). **Offline** profile refuses all non-loopback
  network traffic. No telemetry, no raw audio/screenshot retention, no
  account. See [PRIVACY.md](PRIVACY.md).

## Known limitations (honest list)

- Windows is the only platform verified end-to-end in this milestone.
- Full Live/Guide end-to-end validation against real third-party apps and
  official OSWorld / WindowsAgentArena runs in their VMs is pending; the
  executor, planner, policy engine and Windows backend have automated tests.
  The external harness (`opendive bench external`) only adapts OSWorld
  `computer_13` actions to OpenDive and smoke-tests scripted traces on the mock
  backend — it is not an official benchmark score.
- OCR uses Tesseract when installed, otherwise the built-in Windows OCR
  (`Windows.Media.Ocr`), verified on Windows 11; recognition quality depends on
  the installed OCR language packs and no per-word confidence is reported.
  Visual grounding for custom-drawn UIs still needs a vision-capable model.
- Voice Mode uses local speech detection and a final ASR request per turn.
  Auto-discovered Hex can preview speech while recording. Hex's capture API
  has no end-of-turn detection of its own, so the Live `ask_user` spoken
  window uses a fixed short 6 s window after **Use microphone** (partials can
  end it earlier) and Hex partials are optional depending on GPU streaming.
  The new voice and foreground-navigation changes await Windows verification.
- Development artifacts are **unsigned**; no auto-update is enabled.
  Checksums detect corruption, not authenticity or notarisation. Do not
  assume notarisation or code-signing that has not been performed.
- Benchmarks measure this app's own operations; they are not a claim of
  parity with any proprietary product.

## Development

```
crates/         Rust workspace (protocol, security, task, computer, platform, models, opencode, voice, perception, plugins, planner, runtime)
apps/desktop    Tauri v2 + TypeScript UI
apps/cli        `companion` CLI
models/         Built-in registry catalog
docs/           Research, architecture/ADRs, security, user guide, accessibility
tests/          Integration, security, regression and fixture tests
benchmarks/     Reproducible latency/memory/task benchmarks
```

Usage summary (chat, models, Live HUD, spoken questions, Hex): [docs/user-guide/USAGE_SUMMARY.md](docs/user-guide/USAGE_SUMMARY.md).

Workflow and coding rules: [AGENTS.md](AGENTS.md) and
[CONTRIBUTING.md](CONTRIBUTING.md). Research notes with sources and
verification dates: [docs/research/](docs/research/). Architecture and ADRs:
[docs/architecture/overview.md](docs/architecture/overview.md).

```bash
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo run -p opendive-cli -- doctor
cargo run -p opendive-cli -- bench latency --iterations 500
cargo run -p opendive-cli -- bench daily
cd apps/desktop && npm install --no-audit --no-fund --legacy-peer-deps
npm test        # HUD/composer unit tests (Node 24 built-in TypeScript test runner)
npm run build
cargo test --manifest-path src-tauri/Cargo.toml --lib
```

### Test the voice UI without a microphone

From `apps/desktop`, use Node 24 and install the development dependencies.
Install a test browser once with `npx playwright install chromium --only-shell`,
or set `OPENDIVE_CHROMIUM` to an existing Chromium executable. Run
`npm run smoke:voice`. It compiles the production frontend, then opens the
capsule, main window and overlay in isolated, offline browser contexts.
The test supplies synthetic Tauri events and records mock responses. It
checks voice phases, keyboard controls, denial, permission scope, edits during
dictation, out-of-order replies and recovery after a failed stop. No service,
model, account or real desktop action is used. It also runs the vendored
axe rules on the visible capsule in both languages and on the two composers
and permission dialogs. These focused checks are not a full accessibility
audit or a substitute for testing with a screen reader.

For the matching runtime tests, run these from the repository root:

```bash
cargo test -p companion-runtime --lib voice_bridge
cargo test -p companion-runtime --test runtime emergency
cargo test -p companion-runtime --test runtime hex_dictation_streams
```

These use fake capture and playback, synthetic audio, and local HTTP test
doubles. They interrupt delayed recognition, replace an in-flight reply, clear
an emergency immediately and reject a late decision for the cancelled request.

This is a UI regression test, not evidence that hardware capture, recognition,
native window focus or a signed installer works. The [usage guide](docs/user-guide/USAGE_SUMMARY.md#2b-voice-and-activity-capsule)
describes the controls and the distinction between Stop and emergency stop.

## Extensions

See [docs/development/EXTENSIONS.md](docs/development/EXTENSIONS.md): a
versioned `plugin.json` manifest declares permissions and MCP tools; tools run
through the MCP stdio host and are confirmed by the permission engine.

## Proposal to OpenCode maintainers

See [docs/PROPOSAL_OPENCODE.md](docs/PROPOSAL_OPENCODE.md) for what OpenDive
could contribute upstream and which APIs would help desktop clients. Not sent
automatically; this repository is independent.

## License

MIT — see [LICENSE](LICENSE). Third-party components and their licenses are
listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).