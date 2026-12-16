# Testing

## Automated test suites

```bash
cargo test --workspace
```

| Area | Where | Notes |
|---|---|---|
| Contracts | `crates/companion-protocol` | Serialization, validation |
| Events | `crates/companion-events` | Ordering, broadcast lag, drop-oldest queues |
| Security | `crates/companion-security` | Policy, confirmations, grants, denial, expiry, injection, redaction, emergency matcher |
| Task lifecycle | `crates/companion-task` | State machine, generations, cancellation, loop/stall detection |
| Storage | `crates/companion-storage` | SQLite CRUD, search, cascade, persistence, export/delete |
| Models | `crates/companion-models` | OpenAI-compatible/Anthropic streaming via mock HTTP, tool calls, cancellation, network policy, registry, router profiles |
| OpenCode | `crates/companion-opencode` | V2 mock server: sessions, prompts, models (free filter), SSE, auth, discovery |
| Computer executor | `crates/companion-computer` | Authorization, confirmation flow, stale observation/generation, verification, OCR bridge |
| Planner | `crates/companion-planner` | Intents (ES/EN), guide geometry, prompts, full agent loop with scripted models and mock platform |
| Voice | `crates/companion-voice` | PCM/VAD, ASR/TTS HTTP mocks, wake word, emergency path, playback cancel, state machine |
| Perception | `crates/companion-perception` | Frame diffing/regions, observation store, OCR parsing, grounding mock |
| Plugins | `crates/companion-plugins` | Manifest validation, registry, MCP stdio client/host against a Node fixture |
| Platform | `crates/companion-windows` | Pure helpers + safe live checks (monitors, screenshots in memory, clipboard round-trip, file search) |
| Runtime / integration | `tests/integration` | Cross-crate flows with mock platform + scripted provider |

Tests never click, type or close real windows automatically and never save
screenshots to disk. Live/destructive manual checks are documented as
`#[ignore]` or manual procedures only.

## Security and adversarial tests

- Indirect prompt injection patterns (English/Spanish), delimiter breakout,
  Unicode boundaries, prompt separation and untrusted tool results.
- Permission table: read-only/low allowed, sensitive requires specific
  confirmation, one-time digest binding, session/task/application/directory
  scopes, grant expiry, privileged never persistent, security controls and
  credential capture always blocked.
- Stale generation / stale observation / context change rejection before input
  injection.
- Network policy: Offline/local-only blocks remote URLs before sending.
- Emergency stop pre-empts model calls and action execution; loop detection
  stops repeated failing actions; provider errors fail honestly.

## Manual trayless Linux check

Use a disposable desktop profile, with no configured model and no audio
capture. Run the package on a genuine desktop session, not by changing the
display variables. Keep X11 and Wayland results separate.

1. Launch `OPENDIVE_NO_TRAY=1 opendive-desktop`. Check that one main window
   opens, no tray icon is added, and the Overlay button works by keyboard.
2. On X11, check that an available shortcut opens the overlay. On Wayland,
   check there is no shortcut hint, even when XWayland sets `DISPLAY`.
   Save another setting. Confirm the shortcut is unchanged next time on X11.
3. Enter Companion without recording. Close its orb with the window manager.
   Check the main window reappears. Repeat with Escape.
4. Minimize and restore the main window, then close it. Confirm the process
   exits rather than hiding behind the other webviews. Repeat with tray setup
   enabled on a panel that does not display AppIndicator icons.

Record the build, compositor and result of each step. The Rust session and
close-policy tests and the isolated browser smoke tests do not exercise a
real window manager, global shortcut registration or screen reader.

## Keyboard focus across consecutive confirmations

The Chromium smoke test uses synthetic requests in Chat and Overlay. Deny
the first request with Escape while its reply is still pending. The next
request should open on **Deny** without moving focus to the background between
dialogs. A late reply for the first cannot close or move focus in the second.
After the queue clears, keyboard focus returns to its original control or to
the composer if that control was removed. These checks do not replace testing
native window switching or a screen reader with multiple desktop windows.

## Microphone discovery without recording

On Linux, `cargo test -p opendive-cli --test microphone_diagnostics` runs the
compiled CLI against isolated ALSA configurations. It checks an empty device
list, a missing configuration and a syntax error, both directly and through
Offline Doctor. None requires hardware or audio capture. The desktop smoke
test checks the user-facing status, keyboard control and preservation of the
saved input on a failed check with a simulated bridge.

These checks do not prove that the microphone works or that hardware
unavailable to the operating system is physically missing. Test recording
separately, on a machine where the user grants access.

## Manual microphone check (Hex)

Use a machine with a microphone and a local Hex installation. Open Hex first,
enable its local capture API, select your microphone and use an English
recognition model for this test. Grant microphone access through the normal OS
prompt if needed. Quit any other app using the same input. Do not speak private
information during the test.

From the repository root:

```sh
cargo test -p companion-runtime --test real_voice -- --ignored --nocapture
```

Wait for `Listening`, then say **The color is blue**. A pass requires the spoken
sample to be recognized, dictation to finish and the question to close.
Missing Hex, silence, incorrect recognition or a timeout is a failure, not a
skip. The test uses a temporary data directory, no model provider and a mock
desktop backend; Hex itself and the microphone are real. No transcript is
printed by the test. Review Hex's own data and model settings separately.

This does not test the installed desktop UI. In a separate local app run, use
the composer mic to dictate a non-sensitive sentence, then start dictating
again and double-press Escape while the OpenDive window is focused. Check that
the capture stops, no late text reaches the composer, and clearing the
emergency stop leaves the mic off until you explicitly start it again. Record
OS, app commit, Hex version, and pass / fail / not tested. No audio or
transcript is needed as evidence.

## Manual verification checklist (Windows 11)

1. Global hotkey shows/hides overlay over another app.
2. Model change applies to the next request.
3. Offline profile with a local model makes no external connections.
4. "Abre notepad" opens Notepad; file search finds a file in Downloads.
5. Live request that needs confirmation shows a specific dialog; denying does
   nothing; approving once executes once.
6. Speaking during TTS interrupts playback; saying "para" cancels the task.
7. Manually switching windows while a task is waiting invalidates stale
   actions.
8. Guide annotations follow a moved window and become stale when the target
   disappears.
9. Deleting data removes sessions/messages/settings/action log/memories.

Record results in `STATUS.md`. Do not mark platform support stable without
running these checks on that platform.