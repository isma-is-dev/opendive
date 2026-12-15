# Changelog

All notable changes to OpenDive are documented here. Format loosely follows
Keep a Changelog; versioning follows SemVer once 1.0 is reached.

## [0.1.0] — 2026-12-15 (unreleased development milestone)

### Added

- Renamed project to **OpenDive** (formerly provisional "OpenCode Companion")
  to keep a clearly independent identity.
- Rust workspace: protocol, events, security, storage, task, models, opencode,
  computer executor, platform trait, Windows backend, macOS/Linux experimental
  adapters, voice, perception, plugins, planner, runtime.
- Permission engine with risk classification, specific confirmations bound to
  action digests, scoped grants, always-blocked categories and expiry.
- Local emergency stop (hotkey/tray/button/voice) independent of any model;
  task generations and stale-observation guards.
- SQLite storage for sessions, messages, settings, action log, optional memory.
- Model providers (OpenAI-compatible SSE + native Anthropic), registry,
  capability routing, Offline/Free/Private cloud/Hybrid profiles, network
  policy gate, secret redaction.
- OpenCode **V2** client (HTTP/SSE) with service discovery and CLI fallback for
  Code Mode.
- Planner: deterministic ES/EN intent router, injection-safe prompt wrapping,
  full tool-calling agent loop with confirmations, honest failure reporting,
  loop/stall detection, budgets.
- Voice Mode: adaptive-energy VAD, PCM/WAV, OpenAI-compatible ASR/TTS, whisper
  CLI, Hex adapter, Windows SAPI, playback with barge-in, wake word, local
  emergency phrases.
- Perception: frame hashing/diff regions, observation store, Tesseract OCR
  adapter, OpenAI-compatible visual grounding, bounded perception engine.
- Plugins: versioned manifests, registry, MCP stdio client (timeouts,
  cancellation, crash detection).
- Guide Mode geometry: element-anchored annotations, rebinding on window/monitor
  changes, clamping, stale detection.
- CLI `opendive` (doctor, chat, ask, live, voice, models, providers, sessions,
  permissions, config, data, guide, bench latency, opencode).
- Desktop app (Tauri v2 + TypeScript): chat with streaming/Markdown/code/
  attachments/search/ephemeral chats, global overlay (`Alt+Space` configurable),
  Live Mode with confirmation dialogs and action timeline, Guide Mode with
  per-monitor click-through overlays, Code Mode, Settings (models, voice,
  permissions, data/privacy, accessibility, doctor), tray, notifications, EN/ES,
  light/dark/high-contrast themes, reduced motion, text scaling.
- Documentation: README, user guide, threat model, privacy, security,
  accessibility, extension guide, testing, benchmarks, ADRs, OpenCode proposal,
  and verified research notes with sources.
- CI workflows for formatting, clippy, tests, frontend build, cargo audit,
  secret scanning, SBOM and unsigned release artifacts.

### Known limitations

See `STATUS.md` for verified vs experimental/pending items.