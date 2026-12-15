# Contributing to OpenDive

Thanks for helping make computers accessible to everyone! This project is
built to be contributed to by humans and AI agents alike.

## Ways to contribute

- Report bugs and propose features via GitHub issues.
- Improve documentation, translations (English/Spanish baseline), accessibility.
- Implement or verify platform adapters (macOS and Linux are experimental and
  need real-hardware validation).
- Add model/voice/perception provider adapters behind the existing traits.
- Add benchmarks and adversarial tests.

## Getting started

Prerequisites: Rust 1.82+ (stable), Node.js 20+ and npm, platform build
tools (on Windows: MSVC Build Tools + WebView2; Linux: `libasound2-dev`,
`libwebkit2gtk-4.1-dev`, `libgtk-3-dev`; macOS: Xcode command line tools).

```bash
git clone https://github.com/isma-is-dev/opendive
cd opendive
cargo test --workspace
cargo run -p opendive-cli -- doctor
cd apps/desktop && npm install --no-audit --no-fund --legacy-peer-deps && npm run tauri dev   # or: npm run build
```

## Ground rules

1. Read [AGENTS.md](AGENTS.md) and the [threat model](docs/security/THREAT_MODEL.md).
2. Security and user control come before features. The model never grants
   permissions; observations are untrusted; emergency cancellation is local.
3. Every behavioural change needs tests. Security fixes need negative tests.
4. Keep pull requests focused; describe verification performed and anything
   left unverified.
5. By contributing you agree your contributions are licensed under MIT.

## Commit style

`feat(scope): ...`, `fix(scope): ...`, `docs: ...`, `test: ...`,
`perf: ...`, `chore: ...`. Reference issues when applicable.

## Reporting security issues

See [SECURITY.md](SECURITY.md); do not open public issues for exploitable bugs.