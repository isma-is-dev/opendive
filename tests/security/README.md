# Security tests

Security and adversarial tests live with the code they protect:

- `crates/companion-security`: policy table, confirmations, grant scopes/expiry, always-blocked categories, prompt-injection scanning, delimiter breakout, redaction, emergency phrases.
- `crates/companion-computer/tests/executor.rs`: policy denial, confirmation flow, stale generation/observation/window rejection, verification, OCR bridge.
- `crates/companion-planner/tests/agent_loop.rs`: prompt separation, injection wrapping, denial honesty, emergency blocking, loop detection.
- `crates/companion-models`: Offline/`LocalOnly` network policy blocking remote URLs before I/O.

Run `cargo test --workspace`.
