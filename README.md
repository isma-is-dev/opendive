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
  windows, file search, system info), then **semantic** accessibility-tree
  actions (Windows UI Automation: invoke buttons, set fields), and only as a
  last resort **visual** actions (screenshot, OCR, coordinate grounding).
  Every action goes through policy, specific confirmations and freshness
  checks; stale clicks are rejected.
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

## Quick start (Windows)

1. Install [Rust](https://rustup.rs), Node.js 20+, npm and (for the UI)
   MSVC build tools + WebView2.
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

No account, subscription or API key is required to start: configure a local
model or pick a free model provider.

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
  included in the built-in catalog when you connect an OpenCode provider —
  their availability can change over time.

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
  GGML model. Hex (anomalyco/hex) can be used as a local speech service when
  you configure its endpoint.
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
  virtual machines (OSWorld / WindowsAgentArena) is pending; the executor,
  planner, policy engine and Windows backend have automated tests.
- Visual grounding/OCR require an external engine (Tesseract or a
  vision-capable local model); the built-in Windows OCR adapter is
  experimental.
- Voice streaming uses chunked re-transcription over HTTP/CLI engines rather
  than a native streaming ASR library; latency depends on the engine. Hex
  integration is adapter-level and experimental.
- Releases are currently **unsigned**; no auto-update is enabled. Do not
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

Workflow and coding rules: [AGENTS.md](AGENTS.md) and
[CONTRIBUTING.md](CONTRIBUTING.md). Research notes with sources and
verification dates: [docs/research/](docs/research/). Architecture and ADRs:
[docs/architecture/overview.md](docs/architecture/overview.md).

```bash
cargo test --workspace
cargo run -p opendive-cli -- doctor
cargo run -p opendive-cli -- bench latency
cd apps/desktop && npm install --no-audit --no-fund --legacy-peer-deps && npm run build
```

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