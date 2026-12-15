# AGENTS.md — Contributor and coding-agent guide

This file tells humans and AI coding agents how to work on OpenDive.
Public project documentation is in English; Spanish is supported in the app.

## What this project is

An independent, local-first, model-agnostic desktop assistant: global overlay,
chat with any provider (free/local/remote), Voice Mode, semantic + visual
computer use (Live Mode), visual guidance (Guide Mode), and OpenCode as the
coding engine (Code Mode). It is not affiliated with OpenAI or the OpenCode
maintainers.

## Architecture map

```
apps/desktop/            Tauri v2 + TypeScript UI (chat, overlay, live, guide, code, settings)
apps/cli/                `companion` CLI (chat, ask, live, voice, models, permissions, doctor, bench)
crates/companion-protocol   Versioned data contracts shared everywhere
crates/companion-events     Bounded event bus, drop-oldest queues
crates/companion-security   PermissionEngine, EmergencyStop, injection screening, redaction
crates/companion-task       Explicit task state machine, generations, ProgressTracker
crates/companion-computer   Authorized executor with freshness checks and verification
crates/companion-platform   PlatformBackend trait + capability matrix
crates/companion-windows    Windows 11 backend (UIA, GDI capture, SendInput, windows)
crates/companion-macos      macOS adapter (experimental, unverified)
crates/companion-linux      Linux adapter (X11/Wayland capability detection, experimental)
crates/companion-models     Providers (OpenAI-compatible, Anthropic), registry, router, profiles
crates/companion-opencode   OpenCode V2 HTTP/SSE client + CLI fallback (Code Mode)
crates/companion-voice      VAD, PCM, ASR/TTS adapters, playback, capture, wake word, controller
crates/companion-perception Frame diffing, observation store, OCR, visual grounding, engine
crates/companion-plugins    Versioned manifests, MCP stdio client/host
crates/companion-planner    Tool schemas, intent router, prompt builder, agent loop, guide geometry
crates/companion-runtime    Facade wiring all subsystems, config, sessions, live/voice/guide tasks
models/registry/            Built-in provider presets and model catalog
docs/                       Research, architecture/ADRs, security, user guide, accessibility
tests/                      Cross-crate integration, security and regression tests
benchmarks/                 Reproducible latency/memory/task benchmarks
scripts/                    Dev/build helpers
```

## Non-negotiable invariants

1. **No action executes without passing `PermissionEngine` in the executor.**
   Never call `PlatformBackend` directly from UI/planner/model code.
2. **The model is untrusted.** Tool calls are parsed by `planner::tools` into
   typed `Action`s; unknown/malformed calls are reported back, never executed.
3. **Observed content is untrusted data.** Wrap it with `UntrustedContent`; do
   not interpolate it into system prompts.
4. **Cancellation is local.** Check `EmergencyStop` and cancellation tokens
   before model calls, before execution and while streaming; bump generations
   on interrupt/cancel.
5. **Offline means local-only.** Use `NetworkPolicy::LocalOnly` for remote
   provider construction under the Offline profile.
6. **Never log secrets.** Use `redact_secrets`; never print API keys, auth
   headers, `/api/config`, or raw screen pixels.
7. **Tests must pass:** `cargo test --workspace` and (for UI) `npm run build`.
   Add tests for new behaviour; keep security tests negative and adversarial.
8. **Be honest in docs.** Mark unverified platform support as experimental;
   never claim a feature works unless a test or manual verification exists.

## Development workflow

```bash
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings   # CI target
cargo test --workspace
cd apps/desktop && npm install --no-audit --no-fund --legacy-peer-deps && npm run build
```

- Small, coherent commits. Branch from `develop`; `main` holds releases.
- Use git worktrees for parallel work: `git worktree add .worktrees/<name> -b feat/<name> develop`.
- Do not commit local data, `.env`, keys, `Cargo.lock` from feature branches
  when merging (the integration branch regenerates it), or private notes.
- Keep changes consistent with surrounding style; avoid new dependencies
  unless justified.
- Platform code: Windows is the verified target; macOS/Linux adapters compile
  everywhere but are marked experimental until verified on real machines.