# Architecture Overview

OpenCode Companion is a Rust workspace with a Tauri v2 desktop shell and a CLI,
sharing one runtime used by every interaction mode.

```text
Desktop UI (Tauri/TS)          CLI (companion)          Global hotkey / tray
        │                            │                          │
        └───────────── Tauri commands / embedded runtime ───────┘
                                   │
                         companion-runtime (facade)
        ┌──────────────┬───────────┼───────────┬──────────────────┐
        │              │           │           │                  │
  companion-task  companion-  companion-  companion-        companion-
  (state machine, events       security    storage           opencode
   generations)  bus)          (permissions,(SQLite)          (V2 client)
                               emergency,
                               injection)
        │
  companion-planner ── companion-models ── providers (OpenAI-compatible, Anthropic,
  (intents, guide,      (registry, router)  Scripted/Failing for tests)
   agent loop,
   prompts)
        │
  companion-computer (executor: authorize → freshness → execute → verify)
        │
  companion-platform (trait) ── companion-windows | companion-macos | companion-linux
        │
  companion-perception (frame diff, observation store, OCR, grounding, engine)
  companion-voice (VAD, PCM, ASR, TTS, playback, capture, wake, controller)
  companion-plugins (manifests, MCP stdio client/host)
```

## Task lifecycle

`Created → Observing → Planning → (AwaitingPermission) → Executing → Verifying → Observing/Planning → Completed | Failed | Cancelled | Interrupted | Paused`

Every interrupt or cancellation bumps a monotonic **generation** and cancels a
token. `ActionEnvelope`s carry task id + generation; the executor rejects
actions from obsolete generations before touching the platform. Action
freshness is enforced with observation tokens (screen content hash) and the
expected foreground window id.

## Action flow

1. Model emits a tool call; the planner parses it strictly into a typed `Action`
   (invalid calls are returned to the model, never executed).
2. `PermissionEngine::authorize` evaluates policy and grants. `Deny` is
   reported; `Confirm` creates a specific `ConfirmationRequest` bound to the
   action digest and waits for the UI/CLI broker; approval becomes a scoped,
   one-use (or explicitly scoped) grant.
3. `Executor` re-checks emergency latch, task generation/state, freshness and
   permissions, executes through `PlatformBackend` with timeout/cancellation,
   verifies deterministic postconditions, and reports a fresh observation token.
4. The planner records the result as untrusted tool output for the next model
   turn, updates progress/loop tracking and task state.

## Profiles and privacy

- **Offline:** `NetworkPolicy::LocalOnly` blocks non-loopback requests; local
  models/voice/automation only.
- **Free:** prefers local and free models; marks remote consent.
- **Private cloud:** only enabled authorized providers.
- **Hybrid:** local perception/automation, remote reasoning only when the
  selected model is remote and allowed.

## Extensibility

- Model providers implement `companion_models::ModelProvider`.
- Platforms implement `companion_platform::PlatformBackend` and report a
  capability matrix.
- Extensions are versioned JSON manifests spawning MCP stdio servers; tools
  are routed through `Action::CustomTool` and require confirmation by default.
- ASR/TTS/OCR/grounding engines are traits with OpenAI-compatible HTTP, CLI
  and native adapters.