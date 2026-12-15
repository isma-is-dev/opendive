# Proposal to the OpenCode maintainers — from OpenCode Companion

Status: draft for public discussion (not sent automatically). OpenCode
Companion is an independent community project, MIT licensed, not affiliated
with or endorsed by OpenCode. This note explains what we built, where we
reused OpenCode's ecosystem, and what could be contributed upstream.

## What Companion adds

Companion is a local-first desktop assistant with four interaction modes over
one runtime:

- **Overlay + chat:** global hotkey overlay and full chat window with any
  OpenAI-compatible/local/Anthropic provider, free models, SQLite history,
  permissions UI and streaming.
- **Voice Mode:** streaming ASR/TTS adapters, local VAD, barge-in, and a local
  emergency stop that works without an LLM.
- **Live / Guide Mode:** semantic-first computer use (Windows UI Automation),
  selective visual fallback, per-action policy and confirmation, freshness
  checks (no stale clicks), plus visual annotations that follow UI changes.
- **Code Mode:** delegates programming tasks to the OpenCode V2 server.

## What we reuse / align with

- OpenCode V2 HTTP + SSE API (`/api/info`, `/api/session`, `/api/session/{id}/prompt`,
  `/api/event`) and its model catalog concept (free = zero input price
  `opencode`/`opencode-go` models), Basic auth and `service.json` discovery.
- OpenCode's config directory and free-model naming conventions.
- Research findings on `opencode-rune` and Hex: we did not fork the
  pre-release Rune UI stack; we build an independent Tauri app and can adopt
  Rune components later if a stable crate surface appears.

## Possible upstream contributions / API requests

1. **Stable OpenAPI-versioned client surface** or an official Rust server
   client crate (currently no official Rust server SDK; we wrote a tolerant
   V2 client in `companion-opencode`).
2. **Service discovery helper** documented uniformly across platforms
   (`service.json` paths, `OPENCODE_PASSWORD`, legacy env names) — we follow
   what the Rune client does; a small schema would help third-party clients.
3. **Event stream resume/cursor** or durable replay option: V2 events are
   volatile by contract, so clients must resync over HTTP; a cursor would make
   desktop integrations simpler.
4. **Prompt API attachments/files** documentation examples for desktop
   clients (we pass text/model/agent/delivery today).
5. **Shared permission vocabulary** between OpenCode tool permissions and
   desktop computer-use actions, so a single confirmation surface could handle
   both safely.
6. **Hex as a documented local service API** for third-party clients to use
   dictation/ASR without duplicating models.

## What we can contribute upstream

- Our `companion-opencode` V2 client tests against the public spec and a mock
  server (candidate for a contributed example or SDK test vectors).
- Accessibility/UX patterns for specific confirmations, stale-action guards
  and local emergency cancels — applicable to any desktop code-mode client.
- Compatibility notes for Windows 11 desktop integration (UI Automation,
  foreground-window guards, DPI/multi-monitor overlay behaviour).

## Results so far and limitations

See `STATUS.md` for the current verified/experimental/pending matrix. Summary:
Rust runtime, security engine, task machine, planner loop, providers,
OpenCode client, computer executor and Windows backend are tested locally;
full end-to-end desktop flows and macOS/Linux backends are experimental or
unverified. We do not claim parity with any proprietary product and have not
run OSWorld/WindowsAgentArena yet. Benchmarks are reproducible from
`benchmarks/` and `companion bench`.

## How it could integrate

- Ship as a standalone app that connects to any OpenCode server.
- Optionally expose Companion's runtime as an OpenCode plugin/MCP server so
  OpenCode sessions can request desktop actions with the same permission
  engine (future work).
- Reuse `companion-protocol`/`companion-security` concepts if OpenCode adds a
  desktop client with computer access.