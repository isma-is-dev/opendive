# ADR-0003: Native Windows backend first; Hybrid Computer Use as reference/sidecar option

- Status: accepted (2026-12-15)
- Context: Microsoft Hybrid Computer Use (Go MCP server, C#/.NET 8 FlaUI
  provider on Windows) is a strong semantic+GUI reference, but has only a
  Linux amd64 release asset, Windows preview-build issues, ~172 MB unpacked
  footprint and needs Go/.NET/PowerShell 7 toolchains to build. Companion must
  ship on Windows 11 without requiring those toolchains.
- Decision: Implement `PlatformBackend` natively in Rust using the `windows`
  crate: UI Automation for semantic trees/actions, Win32 window management,
  GDI BitBlt capture, SendInput input, clipboard and recycle-bin APIs. Keep
  visual grounding/OCR as level-2 fallback behind `companion-perception`. The
  plugin/MCP host can still integrate HCU as an optional extension.
- Consequences: no Python/.NET sidecar required; full control over safety
  checks and latency; more code to maintain, covered by unit/live-safe tests.