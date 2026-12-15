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