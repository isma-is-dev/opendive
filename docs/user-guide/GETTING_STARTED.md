# Getting Started

## 1. Install

### From source (all platforms, verified on Windows 11)

Requirements: Rust stable 1.82+, Node.js 20+, npm. Windows needs MSVC Build
Tools and WebView2 (preinstalled on Windows 11); Linux needs `libasound2-dev`,
`libwebkit2gtk-4.1-dev`, `libgtk-3-dev`; macOS needs Xcode command line tools.

```bash
git clone https://github.com/isma-is-dev/opendive
cd opendive
cargo build --release -p opendive-cli
cargo run -p opendive-cli -- doctor
cd apps/desktop && npm install --no-audit --no-fund --legacy-peer-deps && npm run tauri build
```

Build outputs are unsigned unless you provide your own signing certificates.
Never treat an unsigned build as verified.

## 2. Choose a profile

Open Settings → General → Execution profile (or edit the config file; run
`opendive config path` to locate it).

| Profile | What it allows |
|---|---|
| Offline | Local providers only; all non-loopback network requests are blocked |
| Free | Local + free models; remote consent is shown |
| Private cloud | Providers you explicitly enable |
| Hybrid | Local perception/automation, remote reasoning only when you pick a remote model |

## 3. Configure a model

**Local (Offline-capable):**
1. Install Ollama (or llama.cpp server / LM Studio / vLLM).
2. `ollama pull qwen2.5vl:7b` (vision+tools) or another tool-capable model.
3. In Settings → Models, enable Ollama (default `http://127.0.0.1:11434/v1`).
4. Click *Test* to discover installed models and pick one.

**Free models via OpenCode provider:**
- Add an OpenAI-compatible provider pointing at your configured endpoint (or
  run `opencode serve` and enable the OpenCode provider). OpenDive's built-in
  catalog lists free OpenCode models (`opencode/*-free`); availability can
  change, and the router falls back to another configured model with a clear
  message when one disappears.

**Remote provider:** add the provider (e.g. OpenRouter, DeepSeek, OpenAI,
Anthropic), set its API key in the environment variable named in the config
(e.g. `OPENROUTER_API_KEY`), restart the app, click *Test*.

## 4. Use the overlay

Press **Alt+Space** (configurable in Settings → Hotkeys; on macOS the default
is ⌥Space-style local equivalent) to open the floating overlay over the active
application. Type or dictate; results stream in place. Use the pin button to
keep it above other windows, expand to move the conversation into the main
window, and close it (`Esc`) without losing the session.

## 5. Try deterministic commands (no LLM needed)

These run locally in milliseconds:
- "Abre Firefox" / "Open notepad"
- "Busca mi currículum en Descargas" / "Find report.pdf in downloads"
- "¿Qué ventanas tengo abiertas?" / "List open windows"
- "Lee lo que aparece en pantalla" / "Read the screen" (requires OCR/accessibility)
- "Maximiza esta ventana" / "Cambia el tamaño de esta ventana a 800x600"
- "Cuánta memoria tengo" / "Lee el portapapeles"

## 6. Live Mode (computer use)

Open Live, describe an objective, and approve confirmations as they appear.
Live Mode prefers deterministic native actions, then accessibility-tree
actions, then visual actions. If the screen or foreground window changes after
planning, the action is rejected and re-observed instead of clicking blindly.
Press **Esc / emergency shortcut** or say "para"/"stop" to stop immediately.

## 7. Voice

Open Voice, pick microphone/input language, push-to-talk or hands-free.
Windows SAPI speaks out of the box. For local speech recognition configure an
OpenAI-compatible `/v1/audio/transcriptions` endpoint (whisper.cpp server,
faster-whisper-server, speaches) in Settings → Voice. Say "para", "detente",
"cancela", "stop" to cancel locally; speaking while OpenDive is talking
interrupts speech (barge-in).

## 8. Guide Mode

Ask "enséñame cómo..." or open Guide, type an instruction, and OpenDive
draws highlights/arrows on the overlay without controlling the computer. It
follows the target element when windows move or monitors change; if the
element disappears the annotation is marked stale.

## 9. Code Mode

Start `opencode serve --hostname 127.0.0.1 --port 4096` (set
`OPENCODE_PASSWORD` or use the generated one), open Code, connect, choose a
session/agent/model and send a prompt. Progress streams from `/api/event`.

## 10. Troubleshooting

- `opendive doctor` prints platform capabilities, provider reachability,
  voice engines, OpenCode availability and permission state.
- Permissions: `opendive permissions list`, `opendive permissions revoke-all`.
- Data: `opendive data export > backup.json`, `opendive data delete`.
- Logs: `RUST_LOG=info` (secret-looking values are redacted by the app).