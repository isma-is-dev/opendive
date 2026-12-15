# Microsoft Hybrid Computer Use (HCU) — Research

- Scope: `microsoft/Hybrid-Computer-Use`, verified 2026-12-15 from the repo, docs, releases, issues/PRs, and package registries.
- Question: can a Rust/Tauri app on Windows 11 use HCU, and how?
- Method note: "Verified" = read in a primary source listed under Sources. "Reported" = claimed by the project or an issue reporter, not independently reproduced. "Unverified" = not found or not checked.

## 1. Verdict in one paragraph

HCU is real, actively documented, and unusually complete for a research release: one Go core, exactly two MCP tools (`AX` + `GUI`), a CLI, a Python SDK, and native providers for Linux, macOS, and Windows.
For a Rust/Tauri app on Windows 11 the practical route today is **spawn the bundled Windows package as an MCP-over-stdio sidecar from the Rust backend** (Option A, §11), behind a feature flag, after a smoke test on a stable Windows 11 build.
Embedding the Python SDK adds a second runtime for no benefit in Rust; reimplementing Windows UI Automation (UIA) natively is a large project that should only be undertaken for a narrow, app-specific reader.
The main adoption risks are Windows-specific: no prebuilt Windows release asset yet, a ~170 MB unpacked provider, unsigned binaries, and an open issue where the FlaUI UIA3 layer returns no children on a preview Windows 11 build.

## 2. What it is

- HCU is the official code for the paper "Hybrid Computer Use: A Unified Programmatic, Semantic, and Visual Interface for General Agents" (Microsoft Research with Fudan and Tsinghua authors, per the README and arXiv listing).
- It is an open-source MCP server named `computer-use` that lets a coding agent operate an already-running desktop instead of only a sandbox or VM image.
- The thesis is that agents should mix three channels per step, not pixels only: (1) programmatic (the agent's own shell/file tools), (2) semantic (accessibility tree), (3) visual (screenshots + pointer/keyboard).
- Primary entry points are Codex, Claude Code, Gemini CLI, and Grok Build, but any MCP client over stdio can use it (README).
- Paper: arXiv:2610.41432 (cs.HC, 30 Oct 2026 per `llms.txt`); the arXiv abstract page resolves (verified 2026-12-15). Benchmark numbers below are project-reported, not reproduced here.

## 3. Architecture

Verified structure (`docs/ARCHITECTURE.md`, `docs/CODE.md`):

```text
Agent / CLI / hcu_sdk / PTC ---- transports ----> Go core (callTool)
                                                      |
                              contract schema + decoder + guards + rendering
                                                      |
                              PlatformBackend port (versioned, private protocol)
                                                      |
                    persistent native provider process (one per MCP process)
                    Linux: embedded Python (AT-SPI2/X11/XTest)
                    macOS: Swift (AXUIElement/CoreGraphics/ScreenCaptureKit)
                    Windows: C# .NET 8 (FlaUI UIA3 5.0, Win32) + input-ack DLL
```

- One Go core implements the contract once; MCP stdio, the daemon socket, the CLI, the Python SDK, and a programmatic-tool-calling (PTC) adapter are transports over the same `callTool` (`docs/CODE.md`).
- The core owns session state: AX snapshots, `aN/wN/rN` ref registries, diff baselines, find cursors, the GUI layout lease, `request_id` replay cache, and a global input lock.
- Each OS provider is a persistent process speaking a private, versioned JSONL-style protocol to the core; a native worker is never shared between MCP processes (`docs/ARCHITECTURE.md`).
- On Windows the Go binary and `computer-use-windows-provider.exe` are separate executables and must stay beside each other, plus `computer-use-input-ack.dll` (`docs/PLATFORMS.md`).
- Windows package includes the .NET runtime (self-contained build); the exact installer size is **unverified** — see §9 for a reporter-measured unpacked size.

## 4. The three channels: programmatic vs `AX` vs `GUI`

| Channel | Tool | Best for | Returns |
| --- | --- | --- | --- |
| Programmatic | Agent's own shell/file tools (not HCU) | Editing files, querying data, running CLIs | Whatever the app/tool returns |
| Semantic | `AX` | Named controls with roles/values/states: click, type, set value, select, scroll | Compact tree or diff, short refs, per-step effects |
| Visual | `GUI` | Canvas/image apps, controls missing from the AX tree, dense regions | Full-desktop screenshot (fit within 1366×768) and/or zoom; input delivery evidence |

Key contract facts (verified in `docs/MCP.md` and `llms.txt`):

- Exactly two public MCP tools: `AX` and `GUI`. Transport: stdio, newline-delimited JSON-RPC. MCP protocol versions `2025-03-26` and `2025-06-18`.
- `AX` modes: `apps` (inventory windows), `observe` (tree/diff/text page), `find` (matching refs), `act` (batched mutations).
- Refs are hierarchical and short: application `aN` → top-level window `wN` → element `rN`. A ref stays bound to one window and fails as stale instead of silently rebinding.
- `AX act` runs up to 64 ordered steps in one call, including `wait` steps (window, query, ref value/state, text, settle), then returns a compact diff. Structural argument errors reject the whole batch before any input; the first failing step stops the batch and the result reports how many ran.
- Every `AX`/`GUI` result starts with one JSON status line (`ok`, `code`, `hint`, `input_emitted`, `completed`), followed by per-target effects, open windows, and a diff or screenshot.
- Guards run before input: `AX` re-resolves each ref against the live tree/window; `GUI` checks the window under each coordinate still matches the last screenshot. A stale GUI batch fails `gui_frame_stale`, sends nothing, and returns a fresh screenshot.
- `AX observe` can also return `read_text` pages (≤4000 Unicode code points per call) for `value`/`name`/`description` of an existing `rN`, without expanding the tree.
- Evidence limits are explicit: AX evidence proves only what the tree shows, GUI only pixels + reported delivery; neither proves file contents, persistence, or network state — verify those via shell/app (`docs/MCP.md`).

## 5. Accessibility tree extraction

- Providers read the OS accessibility tree: Linux AT-SPI2, macOS AXUIElement, Windows UI Automation via FlaUI UIA3 5.0 (`docs/PLATFORMS.md`, README platform table).
- The model does not get the raw OS tree: HCU projects a compact "working tree" (roles, names, values clipped with length notes, states, bounds), with budget pruning that drops the end of long sibling runs first and reports `/omitted` counts; incomplete reads report `coverage:"partial"` with acquisition reasons.
- Windows specifics worth knowing:
  - Text reads (`read_text`) try native Edit text / IAccessible2, else UIA Value/Text/RangeValue, scoped to the bound element; protected controls are checked (post-PR #11, `CHANGELOG.md` "Unreleased").
  - Document `set_value` selects the full range via UIA TextPattern before replacing; selection is limited to all-text or one unique match in one element (Windows/macOS table in `docs/PLATFORMS.md`).
  - LibreOffice on Windows may expose only its title bar unless `SAL_FORCE_IACCESSIBLE2=1` is set in its process environment (some releases); HCU cannot fix a running app's environment — `AX apps` names the restart that fixes it.
  - Calc cells are read by hit-test for cells in view; empty cells are summarized, not individually reffed.
- Observation reads are time-bounded: a Windows tree read stops at 15 s and returns partial coverage instead of erroring; unread controls are not addressable (use `find`, a subtree root, or GUI) (`docs/PLATFORMS.md`).

## 6. Screenshots, keyboard, and mouse (`GUI`)

- `GUI` actions are an ordered `actions` array: `screenshot`, `zoom`, `click`, `double_click`, `move`, `drag`, `scroll`, `type`, `keypress`, `wait` (`llms.txt`).
- Screenshots fit within 1366×768; coordinates are pixels of the returned image, and stay valid only while the layout lease from that screenshot holds.
- `zoom` enlarges a frame region; records include the region/scale mapping so a zoom pixel can be converted back to frame coordinates without parsing prose (`docs/CODE.md`).
- Windows input mechanics (verified in `docs/PLATFORMS.md`):
  - `type` sends synchronous Unicode window messages (selection replacement for standard Edit/RichEdit, character messages elsewhere) — no clipboard use. A receiver may ignore a message; success return does not prove text was accepted.
  - `keypress` sends real key-down/key-up events. A single-character key must be ASCII letter/digit/US punctuation; other characters must go through `type`.
  - Mixed mouse/keyboard→text batches wait for a native input-ack from the receiving thread (same architecture required, DLL beside provider); missing ack stops the batch without replaying input.
  - GUI scroll: one wheel notch per 100 delta units, minimum one notch for any non-zero delta.
  - Text budget: 15 s total per text operation, 5 s per message; timeouts preserve uncertain-span info — do not auto-replay.
- The exact underlying Windows input APIs used for pointer/key events (e.g. `SendInput` vs journal hooks) are **unverified** from the docs read here; provider source files are named `NativeDesktop.Input.cs` / `NativeDesktop.InputHooks.cs` in the tree.

## 7. Programmatic automation beyond MCP

- CLI: `computer-use apps|observe|find|click|type|key|set|select|scroll|activate|close|act|gui|batch|...` shorthand calls (`docs/CODE.md`). `computer-use schema` prints the exact MCP schemas + error table; `computer-use doctor` checks permissions/deps as the signed-in user.
- Daemon: `computer-use serve [--socket PATH] [--idle-timeout 30m]` serves one desktop over a line-JSON-RPC Unix socket; CLI and SDK auto-start it. Methods: `hello`, `call`, `schema`, `status`, `stop`, `mcp`. `computer-use mcp --attach SOCKET` forwards MCP to the daemon session `mcp` so MCP/CLI/SDK share refs and one input lock.
- Python SDK (`sdk/python/hcu_sdk`): standard-library only, Python 3.8+; `import hcu_sdk as hcu`, `hcu.connect()`, then helpers (`apps`, `observe`, `find`, `click`, `type`, `gui`, `wait`, ...) over a generic `Desktop.call(tool, args)`. Exceptions are generated from the schema's error codes.
- "Records" format (`format:"records"`, CLI/SDK only — never returned to models via MCP): structured JSON with full canonical elements, pagination cursors, image file paths, `screen{...}` frame info, and `timing_ms{provider,core,total}` (`docs/CODE.md`).
- PTC: a forwarder builds `hcu_ax`/`hcu_gui` functions from `schema` at runtime for code-mode agents.
- Windows SDK caveat: standard CPython lacks `socket.AF_UNIX`, so the SDK connects via `ctypes` Winsock then uses normal socket calls; AF_UNIX paths are capped at 107 UTF-8 bytes; the socket directory gets a protected DACL (current user, SYSTEM, Administrators only) (`docs/CODE.md`).

## 8. MCP server mode

- Run: `computer-use mcp` (stdio). One process serves one desktop session, starts one persistent provider, and holds snapshots/refs/GUI lease in memory — never share a process between benchmark tasks (`docs/MCP.md`).
- Codex example config uses `startup_timeout_sec = 60` and `tool_timeout_sec = 180`; Claude Code uses a small Python schema-adapter shim in front of the binary; `python3 -m hcu.render_agent_config` generates configs for Codex/Claude Code/Gemini CLI/Grok Build.
- In-process MCP vs daemon-attached MCP produce byte-identical tool text (drift tests in `docs/CODE.md`); attached mode shares refs/lock with CLI/SDK but keeps its own diff baseline.
- Any MCP client can connect; there is no hosted/remote transport documented — **unverified** whether a network transport exists upstream.

## 9. Platforms, setup, and releases

| OS | Provider | Requirement highlights (verified) |
| --- | --- | --- |
| Linux (X11) | Embedded Python: AT-SPI2, X11, XTest | Signed-in X11 session; PyGObject/typelibs + `xdotool`, `wmctrl`, etc. |
| macOS 14+ | Swift: AXUIElement, CoreGraphics, ScreenCaptureKit | Graphical login; Accessibility + Screen Recording consent |
| Windows 10/11 | C# .NET 8: FlaUI UIA3, Win32 | Unlocked interactive session; compatible integrity level |

Windows build (verified, `docs/PLATFORMS.md`): Go 1.22+, .NET 8 SDK, PowerShell 7+ (5.1 unsupported), Python 3, LLVM (`clang`, `llvm-dlltool`, `lld-link` for the input-ack DLL). Build with `pwsh ./computer-use/native/windows/build.ps1 -OutputDirectory artifacts/windows` (or `make build-windows`), then `computer-use.exe doctor` and `python scripts/smoke-mcp.py`.

Releases (verified via GitHub API, 2026-12-15):

- `VERSION` file: `1.0.1`. Tags: `v1.0.0` (2026-10-30, no assets) and `v1.0.1` (2026-11-16, one asset).
- The only release asset is `computer-use-1.0.1-linux-amd64.tar.gz` (3.3 MB, ~5,129 downloads at fetch time). **There is no prebuilt Windows or macOS release asset** — Windows/macOS users must build from source today.
- Open PR #10 proposes a `release.yml` that would attach Linux/macOS/Windows archives to `v*` tags; its test report measured a Windows zip of 71.6 MB (171.6 MB unpacked) and notes executables are not Authenticode-signed or notarized. PR still open at fetch time.
- No PyPI project found for `hcu`/`hybrid-computer-use` and no matching npm package (404s verified; the unrelated npm `computer-use@0.0.1` is a different package by another author). The SDK is source-tree only: add `sdk/python` to `PYTHONPATH`; root `pip install .` installs the OSWorld evaluation package, not `hcu_sdk` or native artifacts.

## 10. Security limitations

- HCU sends real input to the signed-in desktop. Docs repeatedly say: use a dedicated desktop or disposable VM for untrusted tasks; the agent client's own sandbox does not isolate the MCP server/desktop (`docs/MCP.md`).
- Windows provider runs under the MCP user's account and integrity level; it does not bypass UAC, secure desktops, or session isolation. Targets at higher integrity than the provider will be limited (**exact UIPI behaviour unverified** beyond this statement).
- `SECURITY.md`: desktop control and shell access in disposable guests are intended capabilities, not vulnerabilities; in-scope issues are escapes to host credentials/runner/guest boundaries. Security fixes target the latest 1.x. Report via GitHub private vulnerability reporting.
- Daemon socket hygiene: Linux/macOS dir 0700 / socket 0600 (+ `SO_PEERCRED` on Linux); Windows private dir protected by ACLs/DACL; a live socket is never replaced; an endpoint lock prevents duplicate starts.
- Input safety design: stale-target and stale-layout guards reject before emitting input; `effect_unknown` outcomes are never auto-replayed; missing input-acks stop batches. A stuck focus/pointer-preparation failure warrants stopping automation for operator recovery rather than retrying.
- Signing: **unverified** for any current Windows binary; PR #10 states the proposed release executables would be unsigned like the Linux binary, implying SmartScreen/reputation friction for a shipped Tauri sidecar.

## 11. Latency and process lifecycle

Latency — no independent benchmark verified. What is documented:

- Records expose `timing_ms` split provider/core/total, so per-call latency is measurable locally (docs example shows 612 ms provider for one `find` — illustrative, not a benchmark).
- Budgets: tree observation ≤15 s (partial after), text op ≤15 s total / 5 s per message, `wait` poll holds the input lock up to `timeout_ms` (default 5000, max 60000), daemon start lock+readiness share a 15 s deadline, SDK startup waits ≤20 s, Codex config startup 60 s / tool 180 s.
- Project-reported illustrative example (README asset alt text): one LibreOffice Calc formatting task took ~27 s / 4 turns via HCU vs ~41 s / 6 turns pure-GUI and ~74 s / 11 turns for another driver. Treat as a vendor example, not a latency guarantee.
- Batching is the latency story: up to 64 AX steps + in-call waits per model turn, vs one action per turn in most baselines (project comparison table). Model round-trips dominate; provider time is per-call measurable via `timing_ms`.

Lifecycle (verified):

- MCP mode: process-per-desktop-session; provider process dies with it; refs/snapshots/GUI lease are in-memory only.
- Daemon mode: first CLI/SDK call starts `computer-use serve` (background, no console on Windows); exits after idle timeout with no connection. A Windows daemon survives normal parent exit but not host Job Object lifetime restrictions.
- Ref counters are persisted beside the socket for ordinary restarts (old refs then fail as expired); invalid counter files block startup; if counters cannot be saved, new refs are withheld and later calls refused.
- Replay: within a daemon, a repeated `request_id` returns the cached result (`replayed:true`) for 10 minutes; restart clears the cache. SDK input retries bind to the original daemon instance or raise `TransportEffectUnknown` instead of double-sending.

## 12. Maintenance signals (as of 2026-12-15)

- Repo created 2026-10-08; last push 2026-11-26 (merge of PR #11, Windows hardening). ~108 stars, 16 forks, 4 open issues (GitHub API at fetch time).
- Releases: `v1.0.0` 2026-10-30 (no assets), `v1.0.1` 2026-11-16 (Linux asset only). `CHANGELOG.md` "Unreleased" already contains the PR #11 Windows changes, so building `main` today yields post-1.0.1 code still reporting version `1.0.1` — pin a commit SHA if you build from source.
- Issue #9 (open): on Windows 11 build 26300 (26H2 preview), FlaUI UIA3 enumerates zero children, so `AX observe` returns only the window root and clicks are rejected (`visibility_unknown`/`point_owner_unverified`); raw `System.Windows.Automation` in the same process enumerated children; upstream FlaUI/FlaUI#748 referenced. This is a preview build, not proof of stable-Windows-11 breakage — but it must be smoke-tested on your target build.
- Issue #2 (verify evals on Papers with Code) and #3 (cost-per-task discrepancy between paper tables) are open — treat paper benchmark tables as unverified claims.
- PR #10 (open): release-pipeline for Windows/macOS archives (see §9). PR #11 (merged 2026-11-26): Windows mixed-batch input acks, `read_text` paging, combo-box owner verification, scroll-page fix.

## 13. License

- MIT License, copyright 2026 Hybrid Computer Use authors (`LICENSE`, GitHub API `spdx_id: MIT`).
- Exceptions: files adapted from OSWorld-V2 remain Apache-2.0; `THIRD_PARTY_NOTICES.md` also lists MIT-noticed macOS portions, Apache-2.0/Playwright-noticed Linux portions, vendored Go deps, and Windows NuGet packages (FlaUI, System.Drawing.Common) restored at build time.
- Redistribution guidance (`docs/MCP.md`): include `LICENSE`, `THIRD_PARTY_NOTICES.md`, and `licenses/` beside the executable.

## 14. Integration options for a Rust/Tauri app on Windows 11

### Option A — Call HCU's MCP server over stdio (recommended starting point)

- Shape: Rust backend spawns `computer-use.exe mcp` (NDJSON JSON-RPC on stdio) as a child/sidecar, with `computer-use-windows-provider.exe` + `computer-use-input-ack.dll` beside it; Tauri webview never touches the desktop directly.
- Pros: fastest to a working hybrid AX+GUI agent; gets refs, guards, batching, diffs, waits, and text paging for free; no Python/.NET runtime code in your app; protocol versions and schemas are published (`computer-use schema`).
- Cons: you must build and ship the whole Windows package (~172 MB unpacked per PR #10's local test — **reported, verify yourself**), likely unsigned; session state (refs, GUI lease) lives and dies with that child process; stdout must stay a clean JSON-RPC pipe; timeouts/cancellation and child-death recovery are yours to implement; FlaUI preview-build risk (#9) applies until smoke-tested.
- Lifecycle duties: one child per desktop session, run `doctor` at startup, enforce startup/tool timeouts (60 s/180 s Codex defaults are sane starting points), kill the child on app exit, treat any `effect_unknown` as stop-and-reobserve, never auto-replay.

### Option B — Embed Python sidecar / use the daemon + `hcu_sdk`

- Shape: ship Python (or require it), add `sdk/python` to `PYTHONPATH`, and drive the shared daemon (AF_UNIX socket) from Python; Rust would call Python, or Python would be a second sidecar beside Tauri.
- Pros: structured "records" output with `timing_ms`, typed exceptions, helper API; daemon shares refs between MCP/CLI/SDK if multiple clients needed.
- Cons: for a Rust app this is a double hop (Rust → Python → daemon → provider) with two extra runtimes to version and secure; Windows CPython needs the SDK's `ctypes` Winsock path and the ≤107-byte AF_UNIX path constraint; `pip install .` does **not** install `hcu_sdk`, so packaging is manual. Only justified if the talking-to-the-agent layer is already Python.

### Option C — Implement native Windows UIA directly in Rust

- Shape: Rust backend uses Windows UI Automation (COM) itself for tree reads/patterns, plus your own screenshot + `SendInput`-style input, behind the same AX/GUI-shaped internal API.
- Pros: no 170 MB .NET sidecar, no unsigned third-party binary, single-process Tauri lifecycle, full control over threading/integrity behaviour; best long-term fit if you only need a few apps.
- Cons: you reimplement the hard parts HCU already solved — ref identity/staleness, live-target guards, batched waits + diffs, text-range/selection rules, combo-box ownership, spreadsheet hit-testing, input-ack ordering, protected-control checks — plus COM apartment/STA pitfalls and UIA pattern coverage per app. Availability/ergonomics of Rust UIA bindings were **unverified** in this research; budget weeks-to-months, not days.
- Viable narrow variant: native Rust read-only AX observer (inventory + observe/find) for one known app, falling back to GUI input — much smaller than full parity.

### Recommendation

1. **Prototype with Option A** on a stable Windows 11 build: build from a pinned commit (≥ PR #11), run `doctor` + `scripts/smoke-mcp.py`, and test `AX apps/observe/find/act` + `GUI screenshot/zoom` against your real target apps (including any Electron, LibreOffice, or elevated/UAC targets).
2. Gate it behind a feature flag with a strict child-process supervisor in Rust (timeouts, kill-on-exit, no-replay-on-unknown-effect).
3. Revisit Option C only if size/signing/distribution becomes a blocker or FlaUI fails on your supported builds; reuse HCU's contract shapes (refs, diffs, status line) as the spec.
4. Skip Option B unless a Python agent layer already exists.

Pre-flight checklist before committing: stable-build smoke test passed; package size measured; signing/SmartScreen plan decided; locked-session and elevated-target behaviour tested; multi-monitor/DPI-multiple behaviour tested (**unverified** in docs read here); LibreOffice env-var case handled or excluded.

## 15. Verified vs unverified — explicit list

Verified (primary sources, 2026-12-15):
- Two-tool MCP contract (`AX`/`GUI`), stdio NDJSON transport, protocol versions, 64-step `AX act` batches with waits and diffs, ref model `aN→wN→rN`, stale guards, GUI layout lease.
- Go core + per-OS persistent providers; Windows = C#/.NET 8 FlaUI UIA3 5.0 + Win32 + input-ack DLL; daemon/CLI/Python SDK/PTC transports; records format with `timing_ms`.
- Windows build requirements and runtime limits (15 s observation, 15 s/5 s text, ack requirement, scroll notch, ASCII `keypress` rule).
- Releases `v1.0.0`/`v1.0.1`, Linux-only asset, `VERSION` 1.0.1, MIT license + Apache-2.0 OSWorld-V2 portions.
- No PyPI/npm package for HCU (registry 404 checks).

Reported but not reproduced:
- All benchmark/eval numbers (OSWorld, MacAgentBench, Windows Agent Arena, cost tables) and the ~27 s illustrative task example.
- Issue #9's FlaUI zero-children matrix on Windows 11 build 26300 preview; PR #10's 71.6 MB zip / 171.6 MB unpacked measurement.

Unverified:
- Latency distribution on real Windows 11 hardware; DPI/multi-monitor behaviour; behaviour against elevated/UAC and locked-session targets beyond the docs' integrity statement.
- Whether any signed Windows build exists; whether a network MCP transport exists; Rust UIA binding maturity for Option C.
- Current upstream status of FlaUI/FlaUI#748.

## Sources

- Repo: https://github.com/microsoft/Hybrid-Computer-Use
- README: https://github.com/microsoft/Hybrid-Computer-Use/blob/main/README.md
- MCP contract: https://github.com/microsoft/Hybrid-Computer-Use/blob/main/docs/MCP.md
- Platforms (Windows setup/limits): https://github.com/microsoft/Hybrid-Computer-Use/blob/main/docs/PLATFORMS.md
- Code entry points (daemon/CLI/SDK/records): https://github.com/microsoft/Hybrid-Computer-Use/blob/main/docs/CODE.md
- Architecture: https://github.com/microsoft/Hybrid-Computer-Use/blob/main/docs/ARCHITECTURE.md
- Changelog: https://github.com/microsoft/Hybrid-Computer-Use/blob/main/CHANGELOG.md
- Releases: https://github.com/microsoft/Hybrid-Computer-Use/releases
- Repo API (stars/license/dates): https://api.github.com/repos/microsoft/Hybrid-Computer-Use
- Issue #9 (Windows 11 26300 FlaUI): https://github.com/microsoft/Hybrid-Computer-Use/issues/9
- PR #10 (release archives, open): https://github.com/microsoft/Hybrid-Computer-Use/pull/10
- PR #11 (Windows hardening, merged): https://github.com/microsoft/Hybrid-Computer-Use/pull/11
- License: https://github.com/microsoft/Hybrid-Computer-Use/blob/main/LICENSE
- Third-party notices: https://github.com/microsoft/Hybrid-Computer-Use/blob/main/THIRD_PARTY_NOTICES.md
- Security policy: https://github.com/microsoft/Hybrid-Computer-Use/blob/main/SECURITY.md
- llms.txt summary: https://github.com/microsoft/Hybrid-Computer-Use/blob/main/llms.txt
- Project page: https://microsoft.github.io/Hybrid-Computer-Use/
- Paper (arXiv:2610.41432): https://arxiv.org/abs/2610.41432
- PyPI checks (404): https://pypi.org/pypi/hcu/json and https://pypi.org/pypi/hybrid-computer-use/json
- npm check (404): https://registry.npmjs.org/hybrid-computer-use
