# Rune desktop stack and Hex voice stack — research for OpenCode Companion

Date of verification: **2026-12-15**. Companion context (from this worktree's `README.md` / `ROADMAP.md`): an independent, local-first, open-source desktop companion — talk to the computer, control it, and pair with OpenCode, with any model including local/free ones; desktop foundation is Phase 1, voice is Phase 4.

## TL;DR recommendation

1. **Do not fork `opencode-rune` as the Companion base, and do not build the
   first Companion release on Rune.** Both are real, public and actively developed, but Rune is self-declared pre-release, consumed by exact `dev` git revision plus copied `[patch.crates-io]` entries, several `opencode-rune` crates are `publish = false`, and that repo has a stated no-automated-tests policy (see §3–§4). That is a poor foundation for a Phase 1 deliverable owned by a small team.
2. **Build Phase 1 as an independent Tauri app** talking to a running OpenCode
   service over its documented HTTP client surface. You rebuild chat UI, themes, i18n and storage — real work, listed in §7 — in exchange for a stable, mainstream toolchain and no daemon/version-lock coupling.
3. **For voice (Phase 4), integrate Hex as an external local service; do not
   reimplement ASR.** Prefer the running-Hex local API (the pattern the official `hex-client` crate uses) or, if Companion must own the microphone permission identity, `hex service --embedded`. Treat embedded distribution as **unverified** until a packaging/signing spike passes (§5, §8).
4. **Keep a Rune spike alive, off the critical path:** a throwaway window
   embedding `session-view` + `opencode-kit` at a pinned rev, to price the upgrade if Tauri/WebView performance or polish becomes the bottleneck.
5. **Upstream contribution is a low-bandwidth channel.** Rune and Hex READMEs
   say they do not take pull requests and ask for issues instead (§7.4). Do not make upstream acceptance a milestone dependency.

## 1. Method and honesty about evidence

- All three GitHub repositories returned HTTP 200 from the GitHub API on
  2026-12-15, and their `dev`-branch README/`Cargo.toml`/`LICENSE` files were fetched raw. Default branch for all three is `dev`; none is archived.
- Registry checks were made against the crates.io and npm registry APIs on
  the same date (§6). Star/fork/issue counts below are volatile snapshots from that API read, not quality measures.
- `https://opencode.ai/docs/llms.txt` was fetched and text-searched: it
  contained no mention of "rune", "hex" or "dictation" in the fetched text. Fetched docs HTML likewise contained no `anomalyco/rune`-family strings. Absence from those fetched surfaces is reported as exactly that — not as proof the product has no such components.
- Nothing below was run, benchmarked or built by this research. Project
  performance/memory figures are labelled as project claims or targets. Anything not checked is marked **unverified** (§8 collects them).

## 2. Existence and snapshot (2026-12-15)

| Repo | Created | Pushed (API) | Stars / forks / open issues | Primary language | License | Latest release seen |
| --- | --- | --- | --- | --- | --- | --- |
| [anomalyco/rune](https://github.com/anomalyco/rune) | 2026-10-22 | 2026-12-15 | 10,730 / 512 / 93 | Rust | MIT (root `LICENSE`) | No GitHub releases or tags returned by the API |
| [anomalyco/opencode-rune](https://github.com/anomalyco/opencode-rune) | 2026-11-04 | 2026-12-15 | 2,952 / 177 / 22 | Rust (then JavaScript) | MIT (root `LICENSE`) | `v0.0.0-dev-610`, 2026-12-13 |
| [anomalyco/hex](https://github.com/anomalyco/hex) | 2026-07-17 | 2026-12-15 | 10,704 / 824 / 679 | Rust desktop core; Swift/Kotlin in `ios/`/`android/` trees | MIT (root `LICENSE`) | `v3.8.1`, 2026-12-11 |

Sources: [rune repo](https://github.com/anomalyco/rune), [opencode-rune repo](https://github.com/anomalyco/opencode-rune), [hex repo](https://github.com/anomalyco/hex) and their [GitHub API records](https://api.github.com/repos/anomalyco/rune).

Maturity in one line each: Rune — pre-release framework, rev-pinned only. OpenCode (Rune) — `0.0.0-dev.*` desktop builds, daily-use `dev` channel. Hex — the most mature of the three: semantic-versioned 3.x releases, stable and dev download channels, Homebrew/AUR/Nix install paths in its README.

## 3. Rune — the native UI framework

Repo: <https://github.com/anomalyco/rune> ("Rune: Native UI framework"). Its README describes "[a] native GPU-rendered Rust UI framework for macOS, Windows, Linux, iOS, Android and the web, with its own renderer, text, layout and springs", and every app can run headless for agent-driven verification.

### 3.1 Architecture

- A large Cargo workspace (~40 library crates plus examples). Apps depend on
  the `rune` crate alone; it re-exports foundation crates beneath it (`rune-core`, `rune-motion`, `rune-gpu`, `rune-image`, `rune-text`, `rune-edit`, `rune-spell`, `rune-media`). See [crates/rune/README.md](https://github.com/anomalyco/rune/blob/dev/crates/rune/README.md) and [ARCHITECTURE.md](https://github.com/anomalyco/rune/blob/dev/ARCHITECTURE.md).
- **Rendering:** own GPU pipeline on `wgpu` — Metal (incl. a native
  `metal-backend`), DX12, Vulkan and WebGPU/WebGL for wasm32 — with **vendored, patched** `wgpu`, `wgpu-hal`, `naga` and `parley_engine` in the workspace root `Cargo.toml` `[patch.crates-io]`. This patch block is part of the architecture, not an accident: Hex, a downstream app, must copy and extend it (adding `winit` and `sctk-adwaita` patches) because Cargo does not inherit patches from a dependency. See Hex's [Cargo.toml](https://github.com/anomalyco/hex/blob/dev/Cargo.toml).
- **Text/layout/motion:** HarfRust/skrifa shaping under Parley, Taffy flex/
  grid/block via `rune-taffy`, Knuth–Plass-style breaking in `rune-justify`, analytic springs in `rune-motion`. Workspace lints deny `unsafe_code` for pure-Rust crates, with FFI/SIMD leaf modules opting in locally.
- **Components:** `rune-kit` / `rune-kit-core` are generic, themable,
  design-system-agnostic components modelled on `@opencode/ui` names and states (buttons, switches, selects, dialogs, charts, code editor, timeline widget, …); `rune-headless` holds WAI-ARIA behavioural primitives (roving focus, floating placement, overlay dismissal). Gallery:
  <https://anoma.ly/rune/components/>. See [crates/rune-kit/README.md](https://github.com/anomalyco/rune/blob/dev/crates/rune-kit/README.md).
- **Themes:** semantic `Kit` tokens (`Palette`, `Elevation`, `Type`,
  `Radius`, `Motion`, `Glyphs`, `Metrics`) plus `Kit::from_palette` OKLab derivation; OpenCode's own language ships as the separate `rune-theme-opencode` crate under `themes/opencode` (fonts, icons, light/dark tokens from `assets/theme.json`).
- **i18n:** a `rune-i18n` crate exists (ICU-based; notably excluded from
  default workspace members for feature-unification reasons in the root manifest). Depth of locale support in Rune itself: **unverified**.
- **Not ASR:** `rune-speech` is platform **text-to-speech** (AVSpeechSynthesizer,
  SAPI 5, speech-dispatcher, Web Speech API, plus a fake). It is not speech recognition and is not a substitute for Hex.
- **Headless/agent tooling:** apps can render scenes to PNG offscreen, dump
  the element tree and replay scripted input — central to how these repos are developed without a conventional test suite (see §4.3).
- **Platforms:** desktop macOS/Windows/Linux are the proven path (three
  downstream apps below). The workspace contains `examples/ios-hello`, `examples/android-hello`, `examples/android-gallery` and wasm examples, so mobile/web targets exist as examples; production mobile maturity is **unverified**.

### 3.2 How you are supposed to consume it (the catch)

Quoting the README's substance: "Rune is pre-release. Pin a rev of `dev`; `dev` is never rewritten." The supported recipe is a git dependency at an exact rev **plus** copying Rune's `[patch.crates-io]` list into your own workspace root at the same rev, with every Rune line sharing one URL and one rev or Cargo builds two copies / warns `Patch ... was not used`. A `rune-cli` exists (`rune new`, `rune dev`, `rune bundle`, `rune check`, `rune doctor`). The README also describes staged crates.io snapshots under the name `rune-ui` (30 crates, `0.0.0-dev.N`) — but on 2026-12-15 the crates.io API returned **404** for `rune-ui`, `rune-ui-kit`, `rune-ui-kit-core`, `rune-ui-register`, `rune-ui-headless`, `rune-ui-highlights` and `rune-ui-mermaid`. Treat crates.io distribution as **unverified / not yet available**; the git-rev pin is the only verified path. Beware a name trap: crates.io's `rune` 0.14.2 is the unrelated Rune programming language (<https://github.com/rune-rs/rune>), not this framework.

## 4. OpenCode (Rune) — the desktop client

Repo: <https://github.com/anomalyco/opencode-rune> ("OpenCode (Rune) desktop client and embeddable Rune session crates"). README claim: "OpenCode Desktop, rewritten from scratch in Rust on Rune… Native on macOS, Windows, and Linux — and the same app in the browser over WebGPU", with `dev`-channel downloads for macOS (arm64/x64 DMG), Windows (x64/arm64 setup) and Linux x64/arm64 (AppImage/DEB/RPM) from `anoma.ly`. The "10–100× faster and lighter" line is a project claim; this research did not run it. **Unverified** independently.

### 4.1 Architecture: four tiers

From [ARCHITECTURE.md](https://github.com/anomalyco/opencode-rune/blob/dev/ARCHITECTURE.md):

- **Tier 1 `plugins/`** — built-in Psychoscript JS plugins (CommonJS, typed
  via `plugins/opencode.d.ts`), hot-reloaded in place; embedded into the desktop binary at build time.
- **Tier 2 `features/`** — decoupled Rust feature crates
  (`opencode-feature-*`, zero cross-feature deps, `&mut dyn *Host` edges):
  composer-input, connect, dictation, files, find, history, inbox, mcp, mentions, notifications, panels, projects, restore, review, settings, switcher, terminal-surface, timeline-extras, updater, and more.
- **Tier 3 `crates/`** — `opencode-kernel` (shell registries/lifecycle),
  `opencode-ui`, `opencode-runtime`, `opencode-kit`, `opencode-servers`, `opencode-storage`, `opencode-i18n`, `opencode-search`, `opencode-code-view`, `session-view`, `hex-client`, `rune-parts`, `terminal`, `browser-pane`, `office-preview`, `net-trust`, `harness-log`, and others.
- **Tier 4 `apps/`** — `desktop` (native, `opencode-desktop`),
  `web` (wasm32/WebGPU), `installer`, `desktop-library`/`desktop-thin`, and `browser-engine` (an on-demand CEF sidecar, excluded from the workspace).

Run commands from the README: `cargo run -p opencode-desktop -- --live` against a local server (`http://127.0.0.1:4096` or `service.json`, overridable via `--server` / `OPENCODE_SERVER_URL`), or offline against a fixture.

### 4.2 Reusable components — what exists, honestly

| Need | What actually exists | Reuse friction |
| --- | --- | --- |
| Rendering/text | Rune pipeline (§3) plus "Windfoil" GPU vector-outline text in this app | Inherits Rune rev+patch pinning |
| Chat/session UI | `session-view` — embeddable timeline crate (`ViewState`, `TimelineHost`, per-frame `poll`, `read_only`/`timeline_area`/`overlays`; minimal host in `crates/session-view/examples/read_only.rs`, verified present) | `publish = false`; git-rev dependency; needs a host implementing its traits |
| Session & wire model | `opencode-kit` (HTTP/SSE/WS client + session model; ureq, tungstenite, rustls via `net-trust`), `opencode-runtime` headless state machines | `opencode-runtime` is `publish = false`; kit was not found on crates.io (404) |
| Model selector | **No standalone reusable widget crate found.** Picker lives in the desktop host (`apps/desktop/src/dialogs/model_picker/`, `model_prefs.rs`) and `crates/session-view/src/pickers/host/models.rs` (Favorites/Recent/provider groups, Free last); catalog reads via `opencode-kit` + `features/connect` (`picker_reads/`); fuzzy model search primitives in `opencode-search` | Reuse means adopting host glue, not importing a picker |
| i18n | `opencode-i18n`: the app's strings plus 63 locales "synced from the opencode repo", compile-time keys via `rune-i18n` codegen; locale files under `crates/opencode-i18n/locales/fill/*.json`; README claims RTL | Synced to upstream OpenCode catalogs; value depends on staying in sync |
| Storage | `opencode-storage`: native SQLite (bundled rusqlite, FTS5 search, write-behind, mmap draft journal per README); browser storage on wasm32 | No `publish = false` seen, but crates.io presence **unverified** (only some crates were probed) |
| Themes | `rune-theme-opencode` tokens + `opencode-ui` primitives (palette/themes/dialog/popover/keymap/widgets) | `opencode-ui` is `publish = false` |
| Connection mgmt | `opencode-servers` multi-server registry/health/controller/Home/tabs state machines; discovery via `<XDG_STATE_HOME or ~/.local/state>/opencode/service.json`; packaged builds copy a bundled `opencode-cli` to `<app data>/cli/<version>-<arch>/` and (outside `beta`) require an exact version match with the shared background daemon, replacing mismatched daemons | Strongly opinionated: Companion's "any model / pair with your OpenCode" model must be designed against this, see [docs/trying-opencode-rune.md](https://github.com/anomalyco/opencode-rune/blob/dev/docs/trying-opencode-rune.md) |
| Terminal/code/browser/office | Ghostty-VT pane (`terminal`), virtualized highlighted code + split diffs (`opencode-code-view`), lazy CEF browser sidecar, lazy Office-engine sidecar, generative ```` ```ui ```` blocks (`rune-parts`) | Each is real scope; adopting the app means adopting its surface area |

Two structural facts dominate any reuse decision:

- **Distribution:** `session-view`, `opencode-ui`, `opencode-runtime`,
  `opencode-servers` and the `features/*` crates declare `publish = false` (verified in their `Cargo.toml` files); crates.io lookups for `session-view`, `hex-client` and `opencode-kit` returned 404 on 2026-12-15. Embedding therefore means git-rev dependencies pinned in lockstep with Rune's rev — the README's own embedding snippet says exactly that: pin both repos to matching revs.
- **No automated tests, by policy.** `AGENTS.md` states: "Application code
  only. This repo has no automated tests of any kind, and none get added back… 'Application code is truth, tests are a poor replica'." Verification is headless rendering (`--snap` PNG, `--tree`, `--script`) plus guardrail scripts (`scripts/guardrails.sh`) and Clippy. That may suit its authors; for Companion it means upstream regressions arrive without a failing test to point at, and safety must be bought with your own harness. The repo does have a performance culture: `docs/memory-and-performance.md` sets live memory invariants (≤200 MB active, ~100 MB idle targets across OS metrics) and `perf/` uses the `strobe` bench harness — targets and harness verified, achieved numbers **unverified** here. Release builds are heavy: the README warns a plain `cargo build --release` takes ~25–60 minutes and ~10 GB RAM for one `rustc` (fat LTO + PGO profiles are the shipped path).

## 5. Hex — local voice dictation

Repo: <https://github.com/anomalyco/hex> ("Local voice dictation for mac, windows and linux"; homepage <https://anoma.ly/hex>). "Hold a key, speak, and it pastes." Hex's own desktop UI is also Rune-based: its `Cargo.toml` depends on `rune`, `rune-kit` and `rune-theme-opencode` at a pinned git rev (with the patch burden of §3.2, plus winit/sctk-adwaita patches), selecting features explicitly and omitting e.g. `syntax` highlighting and `hunspell`.

### 5.1 Local ASR, models and licences

- First run downloads one speech model; thereafter transcription is on-device
  and, per the README, "nothing leaves your machine". Default on English systems: Parakeet Unified English, chosen because it streams while speaking.
- Inference runs through a patched fork of transcribe.cpp
  (`anomalyco/transcribe.cpp`, pinned by git rev in `[patch.crates-io]`, with five documented Hex patches) and, for some paths, pinned `tract-onnx`. GPU: Vulkan on Linux/Windows-x64 builds, Metal via the transcribe stack on macOS (per-feature comments in `Cargo.toml`); Windows ARM64 stays CPU-only.
- Model catalog (README + `src/transcription/models.rs` enum, verified):
  Parakeet Unified EN / v2 / v3 (25 European languages), Cohere Transcribe 2 (and Nano), Whisper large-v3-turbo, Qwen3-ASR 0.6B and 1.7B, Nemotron 3.5 ASR, Granite Speech 5.0, GigaAM v3, NB-Whisper, KB-Whisper, ivrit.ai Whisper, QwenCleo-ASR, Orukeet, FluidSpeechPro, Parakeet Ultra, Underdog Bark, plus user-imported GGUF files and compatible Hugging Face-cache finds. An `AppleSpeech` model id also exists in the enum; its runtime role here is **unverified**.
- **Licence trap:** the app is MIT, but weights are downloaded on demand, not
  shipped, and carry their own licences per model — `THIRD_PARTY_NOTICES.md` lists e.g. CC BY 4.0 and CC BY-SA 4.0 conversions. Companion must audit the specific model it offers; "Hex is MIT" does not license the weights.

### 5.2 Audio capture and VAD

- Capture lives in `src/audio.rs` + `src/audio/*` (dozens of modules:
  devices/routes/recovery, `wasapi_capture` on Windows, CoreAudio/HAL and AirPods-stereo handling on macOS, PipeWire/Hex microphone on Linux, `cpal` as the cross-platform dependency, resampling via `rubato`). Device enumeration, reopen/recovery and OS route-change handling are first-class — this is the hard part Companion would otherwise own.
- **VAD is Silero**, via transcribe.cpp's `VadSession`
  ([src/transcription/speech_detector.rs](https://github.com/anomalyco/hex/blob/dev/src/transcription/speech_detector.rs)):
  threshold 0.4, minimum speech 160 ms, optional (downloads in background; falls back to a level-only/digital-silence check, peak < 1e-4). The embedded service "skips silence" per piece and only a wholly speechless file answers `no-speech` (exit 4) — see [docs/cli.md](https://github.com/anomalyco/hex/blob/dev/docs/cli.md).

### 5.3 IPC interfaces (three distinct surfaces)

1. **Running-app local API (primary for Companion).** Owner-only discovery
   file `local-api.json` (in `~/Library/Application Support/hex`, `~/.local/share/hex`, or `%APPDATA%\hex`) containing `port`, bearer `token`, `apiVersion`; all calls go to `http://127.0.0.1:<port>` with `Authorization: Bearer <token>`. Surfaces documented in [docs/cli.md](https://github.com/anomalyco/hex/blob/dev/docs/cli.md), [docs/streams.md](https://github.com/anomalyco/hex/blob/dev/docs/streams.md) and [docs/specs/local-transcription-service.md](https://github.com/anomalyco/hex/blob/dev/docs/specs/local-transcription-service.md):
   `POST /control` (the `hex` CLI), `POST /transcriptions` (WAV in → transcript), `/streams` (live partials/segments/final on 16 kHz mono `f32le`/`s16le`, one stream at a time, 10 s lease/heartbeat — available **only** in the running app, not in `hex service`), `/dictations` capture API (Hex records from the mic chosen in Hex), `/meetings/events` SSE, `/capabilities`. Capability differences are reported at runtime (`hex status --json`), and unsupported-on-OS commands answer `unsupported` rather than disappearing.
2. **Embedded service (host owns the microphone).** `hex service --embedded`
   spawned as a child: binds `127.0.0.1:0`, prints exactly one JSON ready line (`url`, `token`, `apiVersion`, `pid`) to stdout — the token travels only over that pipe — and treats stdin EOF as a shutdown lease (5 s grace, then force-exit). No discovery file, no global lock, no CORS. The TypeScript SDK `@kitlangton/hex` (Promise + optional Effect entrypoints, ESM, Node ≥20.3) wraps this; **but the native helper is not bundled or published as a client dependency** — consumers must supply an explicit helper command, and the spec marks signed consumer distribution **unverified**. npm did return `@kitlangton/hex` at 0.3.1 on 2026-12-15 (repo manifest says 0.3.1).
3. **CLI + MCP.** `hex transcribe <file>` (WAV/AIFF/CAF/FLAC/MP3/AAC/Ogg/
   WebM/MKV/MP4/M4A/MOV), `hex dictation start|stop [--print|--raw]`, history/meetings file commands, and `hex mcp`: a stdio MCP server (`rmcp`) serving recorded meetings read-only (`list_meetings`, `search_transcripts`, `get_transcript`, `get_meeting_notes`, `get_chapters`, plus `hex-meeting://<id>` resources). Repo `server.json` names it `io.github.anomalyco/hex` at version 3.5.2 while the app is at
   3.8.1 — the lag's significance is **unverified**.

### 5.4 Hex ↔ OpenCode, in both directions (do not confuse them)

- **Hex → OpenCode (rewrite step):** Hex never runs, starts or probes for an
  OpenCode executable ([docs/opencode-compatibility.md](https://github.com/anomalyco/hex/blob/dev/docs/opencode-compatibility.md)). It reads the bounded `service.json` registrations (stable/beta/dev channels) under `$XDG_STATE_HOME/opencode` / `~/.local/state/opencode`, talks only to an already-running loopback V2 service, selects models by catalog `id`, and calls one-shot generation (`/api/experimental/generate/text` with documented fallbacks) for its optional "OpenCode rewrite" output step. WSL-on-Windows discovery is also documented there.
- **OpenCode (Rune) → Hex (composer dictation):** the `hex-client` crate
  ([crates/hex-client/README.md](https://github.com/anomalyco/opencode-rune/blob/dev/crates/hex-client/README.md)) is "a lightweight local HTTP client for driving Hex voice dictation from Rune applications": it connects via Hex's `local-api.json`, prefers the capture API (Hex records; partials where offered), falls back to a live `/streams` session with app-side WASAPI capture on older Windows Hex without `serviceCapture`, and can detect/launch Hex or offer its download (`install.rs`). `features/dictation` adds the state machine, presence watcher and composer controls. **This crate + feature pair is the reference integration pattern for Companion**, whichever shell Companion ships in.

### 5.5 Performance (what is and is not evidenced)

Hex is benchmarked with the same `strobe` harness (`perf/idle|launch| dictation|listening|interaction.bench.ts`, methodology in [docs/perf.md](https://github.com/anomalyco/hex/blob/dev/docs/perf.md)) and its model list exposes a `realtime` speed field — the docs' "~33×" is a schema example, not a measured claim this research can endorse. No latency, WER, CPU or RAM numbers for Companion's target hardware were measured or are asserted here: **unverified** until a spike measures them (§8).

## 6. Registries and OpenCode docs check

| Registry / docs |Finding on 2026-12-15|
| --- | --- |
| crates.io `rune-ui`, `rune-ui-kit`, `rune-ui-kit-core`, `rune-ui-register`, `rune-ui-headless`, `rune-ui-highlights`, `rune-ui-mermaid` | All **404** (despite Rune README describing staged `0.0.0-dev.N` snapshots) |
| crates.io `rune` | Exists (0.14.2) but is the **unrelated** Rune language from rune-rs |
| crates.io `session-view`, `hex-client`, `opencode-kit` | **404** — git-rev consumption only, consistent with §4.2 |
| npm `@kitlangton/hex` | Present, latest 0.3.1 (matches repo `sdk/typescript/package.json`) |
| npm `@opencode/client` | Present, latest 2.5.1; `@opencode-ai/client` also resolves (0.0.0) — registry existence only, API shape not assessed here |
| [opencode.ai docs](https://opencode.ai/docs/) (`llms.txt` fetched: 4,773 chars of text) | No rune/hex/dictation mentions in fetched text; these stacks are currently **undocumented** there |

## 7. Options for Companion, with tradeoffs

### 7.1 Reuse Rune / `opencode-rune` crates directly (Tauri-less, native Rune app)

Pros: native GPU rendering and text quality; `session-view` chat UI, 63-locale i18n, SQLite storage, multi-server connection state machines and the `hex-client` pattern already exist; MIT-licensed; same stack as the upstream OpenCode desktop direction, so fixes upstream compound. Cons: pre-release rev+patch pinning across two repos (plus Rune's own vendored forks); `publish = false` on the key crates; no-automated-tests upstream; heavy release builds; opinionated service.json/daemon version-match behaviour that fights Companion's "pair with the OpenCode you already run, any model" pitch; adopting `session-view` pulls `opencode-kit`/`opencode-runtime`/ `opencode-ui`/`rune-parts` transitively. You also inherit upstream's roadmap gravity (CEF browser, Office sidecars, terminal, plugin VM) — scope Companion explicitly does not need in Phase 1.

### 7.2 Fork `opencode-rune` and rebrand

Pros: everything in §7.1 plus the full desktop shell, updater and packaging. Cons: maximum divergence from a fast-moving `dev` branch; you own merge conflicts against a repo whose verification style (no tests, headless snaps) makes conflicts hard to adjudicate; product identity mismatch (it is an OpenCode Desktop replacement, Companion is a voice/control companion that *pairs* with OpenCode). Recommendation: **no.**

### 7.3 Independent Tauri app (recommended for Phase 1)

Pros: stable mainstream toolchain; web UI velocity for chat/composer/voice UX; talks to OpenCode over documented HTTP (`@opencode/client` exists on npm) decoupled from Rune rev churn; ASR boundary stays a clean localhost contract (§5.3), so Hex can be swapped or self-hosted later. Cons: you rebuild what §4.2 lists as existing — chat timeline, model picker, themes, i18n (no 63-locale catalog), storage/sync, multi-server state — and you inherit WebView2/WebKit platform variance and heavier memory than Rune's native claims. Mitigate by keeping the wire layer (`opencode-kit`-equivalent:
catalog, sessions, SSE/streaming, reconnect) behind your own small Rust/TS modules from day one, so a future Rune session-view embedding (§7.1 spike) stays possible.

### 7.4 Contribute upstream instead of carrying a fork

Reality check: Rune's README and Hex's README both state "We don't take pull requests" — open an issue describing the bug/idea and their agents usually respond; diagnoses and redacted logs are welcomed and credited. (OpenCode (Rune) does publish per-PR side-by-side builds, per its trying-it doc, but its `AGENTS.md` testing policy still shapes what lands.) So: file precise issues, keep Companion changes downstream as pinned revs, and treat any upstreamed fix as a bonus. **Unverified:** maintainer appetite for Companion-specific features (global voice control, computer-use tools) — those are off-roadmap for a chat desktop and for a dictation app, and should be assumed downstream.

### 7.5 Voice-specific recommendation

Ship Phase 4 in two steps. **Step A:** integrate a running Hex via its local API exactly like `hex-client` (discovery file → bearer token → capabilities → capture or `/streams` fallback), with graceful "install Hex" guidance; this buys capture, Silero VAD, model management and streaming partials without owning any of it. **Step B (only if product needs it):** evaluate `hex service --embedded` + `@kitlangton/hex` so Companion owns the mic prompt under its own signed identity, gated on a packaging spike proving helper distribution on Windows/macOS/Linux. Do not bundle speech-model weights without a per-model licence audit (§5.1). If Hex-as-dependency fails the spike, the fallback is Companion-owned capture + `POST /transcriptions` (final-only) against the same embedded service — the contract was designed for exactly that split ("host owns recording; service owns models").

## 8. Unverified items and the spike that settles each

| Claim | Status | Settling spike |
| --- | --- | --- |
| Rune crates.io snapshots (`rune-ui` 0.0.0-dev.N) | 404 on 2026-12-15 despite README | Re-check registry; until then git-rev only |
| Rune/opencode-rune performance & memory targets (10–100×; ≤200 MB active) | Project claims/targets, not measured here | `strobe` runs on Companion hardware; Tauri comparison build |
| Hex latency/WER/RAM, "~33× realtime" | Schema example only | Record fixtures; measure partial latency + final latency per model |
| Hex embedded-service consumer distribution (signed helper) | Spec says unverified | Package `hex service --embedded` beside a signed Tauri build per OS; test mic-permission identity |
| `rune-i18n` locale depth; Rune iOS/Android production readiness | Examples exist; depth unmeasured | Build the mobile examples; audit locale files |
| `AppleSpeech` model runtime role in Hex | Enum member seen; usage not traced | Trace `src/apple_speech.rs` call sites |
| `opencode-storage` crates.io availability | Not probed beyond a few names | Registry probe if it becomes a dependency candidate |
| Upstream appetite for Companion features | READMEs say issues, no PRs (Rune, Hex) | File one precise issue per feature; observe response before planning on it |

## 9. Bottom line

All three repositories exist, are public, MIT-licensed, Rust-based and were pushed to on 2026-12-15. The technology is real and, in Hex's case, shipping at 3.x. But "exists and is impressive" is not "cheap to build on": Rune asks for exact-rev pinning plus patch-block stewardship, OpenCode (Rune) adds `publish = false` crates and a no-tests policy, and Hex's cleanest integration is as an external local service, not a library. Companion should therefore **ship Phase 1 as an independent Tauri app, integrate Hex externally for Phase 4, keep a pinned Rune/`session-view` spike off the critical path, and engage upstream through issues** — revisiting this decision only when a spike (§8) produces measurements, not enthusiasm.

## Sources

- Rune: <https://github.com/anomalyco/rune> ·
  [README](https://github.com/anomalyco/rune/blob/dev/README.md) · [ARCHITECTURE.md](https://github.com/anomalyco/rune/blob/dev/ARCHITECTURE.md) · [crates/rune/README.md](https://github.com/anomalyco/rune/blob/dev/crates/rune/README.md) · [crates/rune-kit/README.md](https://github.com/anomalyco/rune/blob/dev/crates/rune-kit/README.md) · [root Cargo.toml](https://github.com/anomalyco/rune/blob/dev/Cargo.toml) · [API record](https://api.github.com/repos/anomalyco/rune)
- OpenCode (Rune): <https://github.com/anomalyco/opencode-rune> ·
  [README](https://github.com/anomalyco/opencode-rune/blob/dev/README.md) · [ARCHITECTURE.md](https://github.com/anomalyco/opencode-rune/blob/dev/ARCHITECTURE.md) · [AGENTS.md](https://github.com/anomalyco/opencode-rune/blob/dev/AGENTS.md) · [trying-opencode-rune.md](https://github.com/anomalyco/opencode-rune/blob/dev/docs/trying-opencode-rune.md) · [memory-and-performance.md](https://github.com/anomalyco/opencode-rune/blob/dev/docs/memory-and-performance.md) · [apps/desktop/README.md](https://github.com/anomalyco/opencode-rune/blob/dev/apps/desktop/README.md) · [hex-client README](https://github.com/anomalyco/opencode-rune/blob/dev/crates/hex-client/README.md) · [session-view example](https://github.com/anomalyco/opencode-rune/blob/dev/crates/session-view/examples/read_only.rs) · [API record](https://api.github.com/repos/anomalyco/opencode-rune)
- Hex: <https://github.com/anomalyco/hex> ·
  [README](https://github.com/anomalyco/hex/blob/dev/README.md) · [docs/cli.md](https://github.com/anomalyco/hex/blob/dev/docs/cli.md) · [docs/streams.md](https://github.com/anomalyco/hex/blob/dev/docs/streams.md) · [docs/opencode-compatibility.md](https://github.com/anomalyco/hex/blob/dev/docs/opencode-compatibility.md) · [local-transcription-service spec](https://github.com/anomalyco/hex/blob/dev/docs/specs/local-transcription-service.md) · [docs/perf.md](https://github.com/anomalyco/hex/blob/dev/docs/perf.md) · [speech_detector.rs](https://github.com/anomalyco/hex/blob/dev/src/transcription/speech_detector.rs) · [THIRD_PARTY_NOTICES.md](https://github.com/anomalyco/hex/blob/dev/THIRD_PARTY_NOTICES.md) · [TypeScript SDK README](https://github.com/anomalyco/hex/blob/dev/sdk/typescript/README.md) · [API record](https://api.github.com/repos/anomalyco/hex) · [project page](https://anoma.ly/hex)
- Registries & docs: <https://crates.io/api/v1/crates/rune-ui> ·
  <https://crates.io/api/v1/crates/rune> · <https://registry.npmjs.org/@kitlangton%2Fhex> · <https://registry.npmjs.org/@opencode%2Fclient> · <https://opencode.ai/docs/> · <https://opencode.ai/docs/llms.txt> · [OpenCode V2 API docs](https://opencode.ai/v2/docs/api/)