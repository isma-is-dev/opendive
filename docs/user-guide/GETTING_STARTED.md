# Getting Started

## 1. Install

### From source (all platforms, verified on Windows 11)

Requirements: Rust stable 1.82+, Node.js 20+ (Node 24 recommended for the HUD unit tests), npm. Windows needs MSVC Build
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

For an unsigned Windows development installer, see the
[Windows quick start](../../README.md#quick-start-windows). You can skip model
setup and go straight to step 4 for local commands.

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
- The **OpenCode** provider is enabled by default and discovers the local
  OpenCode V2 service automatically (`service.json`, `OPENCODE_SERVER_URL` or
  `http://127.0.0.1:4096`). In Settings  Models click **Test** on OpenCode; it
  lists the discovered free models (`opencode/*-free`) and selects one
  automatically when no default model is set. OpenCode sessions created by
  OpenDive bind the chosen model and deny all OpenCode-native tools, so the
  model cannot run shell/file/browser tools outside OpenDive's permissions.
  Free-tier quota is controlled by OpenCode and may return "Free usage limit
  reached"; switch models or configure another provider in that case.

**Remote provider:** add the provider (e.g. OpenRouter, DeepSeek, OpenAI,
Anthropic), set its API key in the environment variable named in the config
(e.g. `OPENROUTER_API_KEY`), restart the app, click *Test*.

## 4. Use the overlay

Press **Alt+Space** to open the floating overlay. If registration fails,
OpenDive tries **Ctrl+Alt+Space**, then **Ctrl+Shift+Space** for the session.
Check the welcome screen or Settings → General for the active combination.
The tray menu also opens the overlay. These changes await Windows verification.

1. For a first run without a model, select **List open windows**. This and
   the system and process shortcuts use the local executor and its normal
   permission checks. If no local command matches, the shortcut stops.
2. Type a request, or press **Ctrl+M** in the overlay to dictate via Hex.
   Press it again to finish. Review the transcript before sending. Pressing
   Enter during dictation finishes capture and leaves the text editable.
3. **Enter** normally keeps the overlay open. Field and browser navigation,
   active window commands, screen reading and /vision automatically hide it.
   **Ctrl+Enter** explicitly hides the overlay
   before requesting a Live action. This allows Windows to return focus to
   the previous application. It does not lock the target window. Check the
   target before approving an action. If the overlay retains focus, the
   request is cancelled. Background requests do not fall back to plain chat.
4. Use **Alt+Space** to return. **Esc** in the overlay stops its current
   task or generation when the composer is idle and no dialog is open.
   The close button hides the overlay without stopping a running task.

The time below a Live result runs from submission to receipt of the result
in the overlay. It includes permission waits and excludes dictation time.
**Local** marks a deterministic command. **Live** marks the planner path,
which may use a local or remote model depending on your settings.

## 5. Try deterministic commands (no LLM needed)

- "Abre Firefox" / "Open notepad"
- "Busca mi currículum en Descargas" / "Find report.pdf in downloads"
- "¿Qué ventanas tengo abiertas?" / "List open windows"
- "Lee lo que aparece en pantalla" / "Read the screen" (Tesseract or built-in Windows OCR)
- "Mueve el ratón a 600,400" / "Move the pointer to 600,400" (moves the visible
  pointer with the HUD cursor and ripple)
- "Maximiza esta ventana" / "Cambia el tamaño de esta ventana a 800x600"
- "Cuánta memoria tengo" / "Lee el portapapeles"

- "Campo anterior" / "Next field" sends Shift+Tab or Tab to the active app.
- "Nueva pestaña", "Siguiente pestaña", "Pestaña anterior", "Barra de direcciones"
  and "Buscar en la página" map to browser shortcuts. English examples include
  "new tab", "next tab", "previous tab", "address bar" and "find on page".
- "Vuelve atrás", "ve adelante", "recarga la página", "baja una página",
  "sube una página", "ve al final de la página" and "ve al principio de la página"
  control browser navigation. Try "go back", "go forward", "reload page",
  "page down", "page up", "scroll to the bottom" or "scroll to the top".
- "Aumenta el zoom", "reduce el zoom" and "restablece el zoom" correspond
  to "zoom in", "zoom out" and "reset zoom".

  The browser must be Chrome, Edge, Firefox, Brave, Chromium, Opera, Vivaldi or Zen.
  OpenDive checks the foreground window before sending the keys.

### Preview a shortcut before sending

Open the empty overlay and select **Preview a shortcut** or **Ver ejemplo
de atajo**. The example fills the draft. The local parser shows the two
key combinations in order. You can edit or clear the draft without running
anything. The preview also names the destination for direct web searches.
It does not inspect the current window or contact a search engine. Press
Enter to submit. At execution time OpenDive checks focus and permissions.

### Navigate within one app

With a browser focused, open the overlay and try **siguiente pestaña y busca
en esta página** or **next tab and then find on page**. Combine up to four of
the field and browser shortcuts above. OpenDive checks the entire list before
starting, shows the current step, and checks permissions separately for each
action. Changing windows or declining a step stops the sequence. Completed
steps remain in effect. The result reports the keyboard shortcuts sent.
The app may handle them differently from other browsers.

On Windows, try **enfoca el campo correo electrónico**, **enfoca el botón
guardar** or **focus link help**. Match the accessible label in the target
app. OpenDive asks Windows to move keyboard focus to one matching visible,
enabled control. It leaves values untouched and never invokes the button.
Password controls, missing labels, multiple matches and searches that hit
the time or size limit can prevent an action. Custom-drawn apps may expose
no usable labels.

### Voice input

With a text field focused, **Win+H** opens Windows online voice typing where
available. This uses Microsoft's speech service outside OpenDive. Review the
text and send it manually. For local dictation use **Ctrl+M** with Hex.

For hands-free commands, configure speech recognition in Settings → Voice
and use **Ctrl+Shift+V** in the main window or overlay. Set the pause before
sending to 0.6 s for short commands, 1.1 s for conversation or 1.8 s for longer
pauses. Restart listening after changing it. The pause is only the silence
threshold. Recognition and task execution add time. While listening, OpenDive
keeps up to 320 ms of recent input to retain the start of the phrase. With
auto-discovered Hex it can preview transcripts while you speak. For a short
utterance it can also start a local transcription after 300 ms of quiet.
If speech resumes or a softer sound interrupts that quiet, OpenDive discards
the preliminary result. Only the final transcript after your chosen pause or
push-to-talk release can start a task. Emergency phrases can still stop a
task during a preview. Custom endpoints skip this optimization.

A new utterance interrupts the previous voice turn. Stopping listening also
cancels its pending task. Other chat sessions can keep generating. If wake
phrases are enabled, begin a command with “Hey OpenDive” or “Oye OpenDive”.
The recognizer still processes speech to detect that phrase. Emergency
phrases remain available without a wake phrase. Switching to Offline in the
desktop app stops the current voice session. Start listening again with a
local speech recognizer.

### Visual tasks (experimental)

Select a local model with vision and tool calling as the default in Settings.
Use Ollama, llama.cpp, LM Studio or vLLM on loopback. In the overlay select
**/vision** or type `/vision What error does the dialog show?`. The overlay
hides for capture and returns for the result. Each planning step can send a
fresh image of the **entire foreground monitor**, including other visible
apps, to this model. Hide sensitive content first. The image is attached to
that step only. Session history can still contain the request and textual
answer. A local endpoint must actually run local inference. Do not configure
a forwarding proxy. OpenDive disables redirects and automatic chat fallback
for visual tasks. Images above 16 megapixels or 12 MiB encoded PNG are rejected.
Within a visual task the last encoded image (up to 4 MiB) can be reused
when a fresh capture has the same pixels, geometry and monitor. OpenDive
releases this in-memory cache when the task ends.

## 6. Live Mode (computer use)

Open Live, describe an objective, and approve confirmations as they appear.
Live Mode prefers deterministic native actions, then accessibility-tree
actions, then visual actions. If the screen or foreground window changes after
planning, the action is rejected and re-observed instead of clicking blindly.
Press **Esc / emergency shortcut** or say "para"/"stop" to stop immediately.

While a task runs, a transparent HUD shows the agent cursor, an action caption
with ✓/✗ and ripples/trails on the monitor where the action happens. If the
planner calls `ask_user`, a question appears next to the cursor. Open the
overlay and use the separate reply field to answer without losing your draft.
The reply returns to that question and cannot grant permission. While
hands-free listening is active, you can speak the answer using the current
recognizer. Otherwise OpenDive tries Hex for up to 10 seconds of recording.
If speech input is unavailable, you can still type. The question expires
after one minute. Never include a password or other secrets in your answer,
which is sent to the task's model.

## 7. Voice

**Composer microphone (Hex):** click the mic button in the chat composer (or
overlay). If Hex is installed, OpenDive starts it when needed, streams partial
text into the composer and inserts the final transcript when you click the mic
again. The same local Hex service captures short spoken answers to Live Mode
questions.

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