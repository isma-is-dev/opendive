# ADR-0001: Tauri v2 desktop shell instead of Rune (for now)

- Status: accepted (2026-12-15)
- Context: The brief asked to evaluate Rune / opencode-rune for native windows,
  overlays and UI reuse.
- Research: `docs/research/rune-and-hex.md` found Rune (`anomalyco/rune`) and
  `opencode-rune` are real, MIT and actively developed, but pre-release
  (`0.0.0-dev.*`, exact git rev + `[patch.crates-io]` pinning, no automated
  tests policy, several crates `publish = false`). Hex is more mature and is
  best reused as an external local speech service.
- Decision: Build the Phase 1 desktop app as an independent **Tauri v2** app
  (Rust host + WebView2/webkit/WebKit frontend in TypeScript) with our own
  compact design system. Keep a Rune spike as an optional future experiment off
  the critical path. Reuse Hex as a local ASR service via configurable HTTP
  endpoints when available.
- Consequences: mainstream stable toolchain, good accessibility via DOM/ARIA,
  multi-window overlays and tray supported; we own chat UI/storage/i18n. We do
  not fork `opencode-rune` and avoid its version-lock coupling.