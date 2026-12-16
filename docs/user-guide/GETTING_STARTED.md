# Getting Started

## 1. Run OpenDive from source

There is no public installer for this development build. GitHub Actions
artifacts, if available, are unsigned build outputs, not public releases.
Build from a checkout you trust. Use current stable Rust, Git and Node 24.
Setup and building download dependencies; launching and checking the app
does not require a model account.

For native build tools, follow the [Tauri prerequisites for your OS](https://v2.tauri.app/start/prerequisites/).
On Windows 11 choose the MSVC Rust toolchain, Visual Studio C++ Build Tools
and WebView2. On Debian/Ubuntu install Tauri's WebKitGTK and GTK prerequisites
plus the OpenDive audio development headers:

```sh
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev \
  libayatana-appindicator3-dev librsvg2-dev libasound2-dev
```

On macOS install Xcode Command Line Tools. Linux and macOS desktop support
remain experimental; a successful build is not an end-to-end desktop test.

```sh
git clone https://github.com/isma-is-dev/opendive.git
cd opendive
cd apps/desktop
npm install --no-audit --no-fund --legacy-peer-deps
npm run tauri dev
```

Use **Settings → Doctor** to check platform capabilities and available audio
inputs before setting up a model. Missing providers do not prevent launch.
Choose **Offline** before adding any remote provider if you only want local
services. Missing voice input does not prevent typing. In **Settings → Voice**,
select **Check microphones** to list the inputs reported by the audio system.
It does not record, test microphone permission or contact a speech service.
If the check fails, OpenDive says the result is unknown rather than claiming
there are no inputs. If Alt+Space is taken
by your desktop, choose a different shortcut in Settings.

### Using OpenDive without a system tray

If your desktop has no tray or the indicator library fails to load, start
with `OPENDIVE_NO_TRAY=1 opendive-desktop` on Linux. For a development build,
run `OPENDIVE_NO_TRAY=1 npm run tauri dev` from `apps/desktop`. This skips tray
initialization, not the package's system dependencies. Use the **Overlay**
button on the main window. Closing the Companion orb returns to the main window.

On Linux, close the main window to quit, even if a tray icon is present.
Minimize it instead to leave OpenDive running. On Windows and macOS, closing
the main window hides it when the tray is available; use **Quit** in the
tray menu to exit. If tray setup fails, closing the main window quits.

### Build a local installer

Run the command for your own OS from `apps/desktop`. The output is under
`src-tauri/target/release/bundle/<type>` with the default Cargo target directory.

| Host | Command | Expected output |
| --- | --- | --- |
| Windows 11 x64 | `npm run tauri build -- --bundles nsis` | `nsis/OpenDive_*-setup.exe` |
| Debian/Ubuntu x64 | `npm run tauri build -- --bundles deb` | `deb/OpenDive_*_amd64.deb` |
| macOS | `npm run tauri build -- --bundles dmg` | `dmg/OpenDive_*.dmg` |

For Debian/Ubuntu, inspect the package without installing it with
`dpkg-deb -f path/to/OpenDive_0.1.0_amd64.deb Package Version Architecture Depends`.
The package must include the desktop webview, GTK, tray and ALSA dependencies.
A package is built against the target OS's libraries; do not assume one
Debian build runs on older Debian/Ubuntu releases.

These are unsigned development bundles, not production release candidates.
Do not bypass OS security warnings to run a package from an unverified
source. See [unsigned artifact verification](../development/UNSIGNED_ARTIFACTS.md)
for checksum limits and [the microphone check](../development/TESTING.md#manual-microphone-check-hex)
for what actually proves spoken input.

### CLI only

From the repository root, `cargo run -p opendive-cli -- doctor` runs the CLI
against the native backend and reports capabilities without launching the GUI.
On Linux it needs `libasound2-dev` and `pkg-config` to build, but not WebKitGTK.
The CLI binary is `opendive`; the desktop binary is `opendive-desktop`.
Run `opendive --json voice --devices` for the local audio device check without
opening a user profile. `inputStatus` is `detected`, `none_reported` or
`unavailable`. The first two mean a platform query completed, not that
recording is allowed or that all hardware was discovered.
For a safe simulated workflow with no desktop actions, use
`cargo run -p opendive-cli -- --mock bench daily`. If a CLI Live task asks a
question, type the reply when prompted. The question cannot start the microphone.

## 2. Choose a profile

Open Settings → General → Execution profile (or edit the config file; run
`opendive config path` to locate it).

| Profile | What it allows |
|---|---|
| Offline | Model inference is restricted to local providers |
| Free | Local + free models; remote consent is shown |
| Private cloud | Providers you explicitly enable |
| Hybrid | Local perception/automation, remote reasoning only when you pick a remote model |

When OpenDive starts in Offline, it loads cached model information and does
not probe OpenCode or Hex. Use **Discover models** in Models or **Refresh**
in the Hex panel to check them explicitly. Neither viewing Settings nor
refreshing Hex starts a recording.

**Doctor** and `opendive --json opencode status` distinguish a stopped local
OpenCode service from a configuration blocked by Offline. The explicit check
uses `localhost`, `127.0.0.1` or `[::1]`, without a proxy or redirects. A
non-local setting is reported without making a request. In JSON, check
`blockedByOffline` to distinguish that result from ordinary connection failure.

## 3. Configure a model

If the welcome screen offers **Set up a model**, open it to go directly to
**Settings → Models**. The built-in catalog is not proof of an installed model.
Select a provider and use **Discover** or **Test** when you are ready. Basic
desktop commands and the Offline capability check can work without a model.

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

Use the active shortcut displayed by the **Overlay** button (default
**Alt+Space**) to open the floating overlay over the active application.
On Wayland, including XWayland sessions, use the **Overlay** button instead.
OpenDive's current Linux shortcut integration only targets X11. It does not
register an X11 key under Wayland or advertise one as active. Saving other
settings preserves your shortcut for a future supported session.

If your OS reserves that key, use the Overlay button and change the key in
**Settings → General → Overlay shortcut**. An invalid or reserved replacement
keeps the old binding. Type or dictate; results stream in place. Use the pin button to
keep it above other windows, expand to move the conversation into the main
window, and close it (`Esc`) without losing the session.

## 5. Try deterministic commands (no LLM needed)

These run locally in milliseconds:
- "Abre Firefox" / "Open notepad"
- "Busca mi currículum en Descargas" / "Find report.pdf in downloads"
- "¿Qué ventanas tengo abiertas?" / "List open windows"
- "Lee lo que aparece en pantalla" / "Read the screen" (Tesseract or built-in Windows OCR)
- "Mueve el ratón a 600,400" / "Move the pointer to 600,400" (moves the visible
  pointer with the HUD cursor and ripple)
- "Maximiza esta ventana" / "Cambia el tamaño de esta ventana a 800x600"
- "Cuánta memoria tengo" / "Lee el portapapeles"

## 6. Live Mode (computer use)

Open Live, describe an objective, and approve confirmations as they appear.
Live Mode prefers deterministic native actions, then accessibility-tree
actions, then visual actions. If the screen or foreground window changes after
planning, the action is rejected and re-observed instead of clicking blindly.
Press **Esc / emergency shortcut** or say "para"/"stop" to stop immediately.

While a task runs, a transparent HUD shows the agent cursor, an action caption
with ✓/✗ and ripples/trails on the monitor where the action happens. If the
planner calls `ask_user`, a floating question appears next to the cursor.
Open the main window or overlay and type a reply. To speak instead, choose
**Use microphone** on that question. Only then can OpenDive use Hex for up to
six seconds of capture. If Hex cannot start, you can still type.

## 7. Voice

**Composer microphone (Hex):** click the mic button in the chat composer (or
overlay). If Hex is installed, OpenDive starts it when needed, streams partial
text into the composer and inserts the final transcript when you click the mic
again. The same local Hex service can capture short spoken answers only
after you choose to use it on a Live Mode question.

Open Voice, pick microphone/input language, push-to-talk or hands-free.
Windows SAPI speaks out of the box. For local speech recognition configure an
OpenAI-compatible `/v1/audio/transcriptions` endpoint (whisper.cpp server,
faster-whisper-server, speaches) in Settings → Voice. Say "para", "detente",
"cancela", "stop" to cancel locally; speaking while OpenDive is talking
interrupts speech (barge-in).

**Minimal Companion mode:** entering the orb does not start the microphone.
Press its button (or Space when focused) to start and pause listening. Press
Escape on the orb, right-click it, or use **Show OpenDive** from the tray to
return to the main window. An emergency stop never restarts capture on its own.

## 8. Guide Mode

Ask "enséñame cómo..." or open Guide, type an instruction, and OpenDive
draws highlights/arrows on the overlay without controlling the computer. It
follows the target element when windows move or monitors change; if the
element disappears the annotation is marked stale.

Opening the Guide panel does not capture the screen or ask for permission.
The panel uses the capabilities the platform reports to warn about limited
or unavailable capture. When only accessible window controls are available,
Guide does not attempt a screenshot. If neither source is available, Guide
does not start; ask for text instructions in Chat instead. A reported
capability is not proof of permission or a successful capture.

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