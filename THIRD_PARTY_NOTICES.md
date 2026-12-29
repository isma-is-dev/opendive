# Third-Party Notices

OpenDive is MIT licensed (see `LICENSE`). It depends on open source software
and can interoperate with third-party models and services. This file
summarizes the principal components; the authoritative license texts ship with
each package in `Cargo.lock` / `pnpm-lock.yaml` and are checked in CI
(`cargo audit`, SBOM generation).

## Rust crates (direct, principal)

| Component | License (per upstream metadata) | Use |
|---|---|---|
| Tauri 2 + tauri-build, plugins (global-shortcut, notification) | MIT / Apache-2.0 | Desktop shell, tray, hotkey, notifications |
| Tokio, tokio-util | MIT | Async runtime |
| Serde / serde_json | MIT / Apache-2.0 | Serialization |
| thiserror / anyhow | MIT / Apache-2.0 | Errors |
| rusqlite (bundled SQLite) | MIT; SQLite public domain | Local storage |
| reqwest (rustls) | MIT / Apache-2.0; rustls Apache-2.0/ISC | HTTP clients |
| eventsource-stream, futures-util | MIT / Apache-2.0 | SSE streaming |
| async-trait | MIT / Apache-2.0 | Trait objects |
| sha2, hex, base64 | MIT / Apache-2.0 | Hashing/encoding |
| windows (windows-rs) | MIT / Apache-2.0 | Windows backend |
| walkdir | Unlicense / MIT | File search |
| regex | MIT / Apache-2.0 | Pattern matching |
| image | MIT / Apache-2.0 | PNG encoding |
| cpal | Apache-2.0 | Audio capture |
| rodio | MIT / Apache-2.0 | Audio playback |
| hound | Apache-2.0 | WAV encode/decode |
| clap | MIT / Apache-2.0 | CLI |
| axum (dev-dependency) | MIT | Mock servers in tests |
| tempfile | MIT / Apache-2.0 | Tests, temp files |
| tracing / tracing-subscriber | MIT | Diagnostics |
| dirs | MIT / Apache-2.0 | Platform directories |

## Frontend (npm / pnpm)

| Package | License | Use |
|---|---|---|
| @tauri-apps/api + plugins | MIT / Apache-2.0 | IPC bridge |
| marked | MIT | Markdown parsing |
| DOMPurify | Apache-2.0 / MPL-2.0 | HTML sanitization |
| highlight.js | BSD-3-Clause | Code highlighting |
| Vite | MIT | Build tooling |
| TypeScript | Apache-2.0 | Type checking |

## Models and external tools (NOT bundled)

OpenDive does not redistribute model weights. The built-in registry only lists
model identifiers and provider endpoints. Third-party models, engines and
tools you may choose to use have their own licenses, for example (verify
before redistribution):

- **llama.cpp** (MIT), **Ollama** (MIT), **LM Studio** (proprietary, not
  bundled), **vLLM** (Apache-2.0), **ONNX Runtime** (MIT).
- **whisper.cpp** (MIT), **faster-whisper** (MIT), **Sherpa-ONNX**
  (Apache-2.0), **Silero VAD** (MIT), **Piper** (MIT), **Kokoro** (Apache-2.0)
  — see `docs/research/`.
- **Hex** (anomalyco/hex, MIT) is an optional external local service, not
  bundled.
- **OpenCode** (MIT) is an optional external server/CLI integration, not
  bundled and not affiliated with OpenDive.
- **Tesseract OCR** (Apache-2.0) is an optional external CLI, not bundled.
- Vision-language models such as UI-TARS, ShowUI, ScaleCUA, OmniParser have
  separate repository and weight licenses (some AGPL/commercial differences —
  see `docs/research/visual-perception-and-benchmarks.md`); none are bundled.

## Design ideas adapted from Freefall (MIT)

[Freefall](https://github.com/walidboulanouar/freefall) by Walid Boulanouar is
MIT-licensed. OpenDive independently implemented the following ideas. No Freefall
source files or visual assets are bundled.

- password/secure fields never expose their values in the Windows UI
  Automation tree (`crates/companion-windows`);
- broader credential redaction rules (Authorization schemes, query-string keys,
  JWTs) plus exact secret-environment scrubbing, applied at UI/CLI error
  boundaries (`crates/companion-security/src/redact.rs`);
- double-Esc kill switch within one second in the main/overlay windows
  (`apps/desktop`); a global OS keyboard hook is not implemented yet.

The Windows shortcut and voice work also draws on the following parts of
[Freefall revision 3008523](https://github.com/walidboulanouar/freefall/tree/30085234f8fe4fee8a42e2bc31a25843f294ed7a).

- [Early transcription](https://github.com/walidboulanouar/freefall/blob/30085234f8fe4fee8a42e2bc31a25843f294ed7a/src/freefall/audio/early.py)
  inspired overlapping local decoding with the user's pause. OpenDive uses
  a sample-counted quiet tail for auto-discovered Hex.
- [Instant commands](https://github.com/walidboulanouar/freefall/blob/30085234f8fe4fee8a42e2bc31a25843f294ed7a/src/freefall/instant.py)
  informed the browser-only shortcut set in the Rust intent router.
- The [onboarding demo](https://github.com/walidboulanouar/freefall/blob/30085234f8fe4fee8a42e2bc31a25843f294ed7a/app/Sources/FreefallClient/UI/DemoStage.swift)
  inspired the editable, non-executing shortcut example in the overlay.

## Desktop interaction design references

These projects informed design decisions. No source or assets from these
references were incorporated in this iteration.

- [OpenSkydive](https://github.com/nafisfaysal/OpenSkydive/blob/3fdacc372ddf80f18f7cb0e863e9c843c08784a5/Sources/OpenSkydive/SpeechBoundary.swift)
  measures short audio frames. OpenDive splits incoming packets into at most
  10 ms of samples to limit how much speech a brief spike can count for.
- [BOT-HARI-01/opendive](https://github.com/BOT-HARI-01/opendive/blob/15d7398ff711818267ea8abe16be9d7f38359fea/src/core/liveCommands.ts)
  validates command inputs. [Altitude](https://github.com/carbongotfound/altitude/blob/ebfea04d604b479f571d7184971b23e68db9ba8f/Sources/AltitudeCore/Context.swift)
  explores incremental actions. OpenDive waits for a complete response before
  executing streamed tool calls and rejects conflicting calls per response,
  informed by [Freefall's command tracking](https://github.com/walidboulanouar/freefall/blob/30085234f8fe4fee8a42e2bc31a25843f294ed7a/app/Sources/FreefallCore/SeenCommands.swift).
- [LocalDive](https://github.com/EschatiaLabs/localdive/blob/004045d22135119513cca7663e5fa15ba8a61bc2/src/localdive/voice/commands.py)
  inspired accepting repeated stop words as an entire voice command.
- [OpenSky](https://github.com/saadkamal/opensky/blob/ad73c90942dae8d9824d305c5bed1b27b76e501a/app/input-guard.js)
  inspired checking user activity before desktop input. Windows input
  timestamps can include synthetic events, so the guard may also stop a
  pending action when another application sends input.

## Accessibility audit tool

- **axe-core 4.10.2** (Deque Systems, Mozilla Public License 2.0) is vendored
  unmodified at `apps/desktop/scripts/vendor/axe.min.js` for the reproducible
  WCAG audit script `apps/desktop/scripts/a11y-audit.mjs`. It is a development
  tool only and is not bundled in the application binaries.

## Trademarks and independence

OpenDive is an independent community project. It is not affiliated with,
sponsored by, or endorsed by OpenAI, the OpenCode maintainers, Microsoft, or
any model/provider vendor. Product names mentioned are trademarks of their
respective owners.