# Integration tests

Runtime-level integration tests live in `crates/companion-runtime/tests/runtime.rs` and run with `cargo test -p companion-runtime`. They exercise chat streaming, cancellation, deterministic Live intents, confirmation approve/deny, emergency stop, remote authorization, Guide Mode, voice emergency handling and doctor using the deterministic mock platform and a local mock LLM HTTP server.
