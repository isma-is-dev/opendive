# Tests layout

Most automated tests live next to the code they cover (`cargo test --workspace`):

- `tests/integration`: end-to-end runtime tests live in
  `crates/companion-runtime/tests/runtime.rs` (mock platform + mock OpenAI
  server): chat streaming, ephemeral isolation, cancellation, deterministic
  Live intents, confirmation approve/deny, emergency stop, remote
  authorization, Guide Mode, voice emergency/chat, doctor, preview.
- `tests/security`: security unit and integration tests in
  `crates/companion-security`, `crates/companion-computer/tests/executor.rs`
  and `crates/companion-planner/tests/agent_loop.rs` (policy table, prompt
  injection, stale observation/generation, denial honesty).
- `tests/fixtures`: sample MCP stdio server (`mcp_echo_server.mjs`) for trying
  plugin integration manually (embedded fixture is used by `cargo test -p
  companion-plugins`).
- `tests/e2e`: manual desktop checklist in `docs/development/TESTING.md`.
- `tests/regression`: add a test here (as a Rust test in the relevant crate or
  driver script) for every fixed bug.

Tests never click, type, close real windows or save screenshots automatically.
Live/destructive checks are `#[ignore]` or manual only.