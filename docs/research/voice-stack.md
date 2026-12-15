# Voice stack research notes

Research date: 2026-12-15. This note complements the design implemented in
`crates/companion-voice` and the verified Hex/OpenCode notes in
`docs/research/rune-and-hex.md` and `docs/research/opencode.md`. The dedicated
deep-dive research pass did not complete (upstream model quota), so claims
below are intentionally conservative and marked where unverified.

## Chosen architecture (implemented and tested)

```text
Microphone (cpal, dedicated thread, 16 kHz mono)
   → bounded channel (drop-oldest, no unbounded audio buffering)
   → EnergyVad (adaptive noise floor, start/hangover/max-speech)
   → StreamingTranscriber (partials by chunked re-transcription)
   → local emergency matcher (ES/EN phrases) BEFORE any model
   → chat/planner turn → optional TTS → Playback (rodio), cancellable
```

- **Why chunked HTTP instead of a native streaming library:** whisper.cpp,
  faster-whisper and speaches all expose OpenAI-compatible
  `/v1/audio/transcriptions` endpoints that can be deployed locally without
  linking large native libraries into the Rust/Tauri process. This keeps the
  desktop binary portable and offline-capable when paired with a local engine.
- **Latency tradeoff:** partial latency depends on the local engine; a native
  streaming decoder (e.g. Sherpa-ONNX) would reduce it but adds per-platform
  native dependencies. Adapters are behind the `AsrEngine` trait, so a native
  engine can be added without touching the runtime.
- **Cancellation:** `EmergencyStop` is local and model-independent; partial
  and final transcripts are matched before any LLM call. Playback is cancelled
  through a token (barge-in or emergency).
- **Output:** Windows SAPI works without downloads; OpenAI-compatible
  `/v1/audio/speech` supports Kokoro-FastAPI/Piper servers; CLI adapters exist
  for `piper`, `espeak-ng` and macOS `say`.

## Ecosystem components (external, not bundled)

| Component | Role | License (upstream repo) | Verification |
|---|---|---|---|
| whisper.cpp | Local ASR CLI/server (`/v1/audio/transcriptions`) | MIT | API shape verified in project docs; CLI flags used by adapter (`-nt -oj`) should be checked against your build |
| faster-whisper / speaches | OpenAI-compatible ASR servers | MIT | Supported through the OpenAI-compatible adapter |
| Sherpa-ONNX | Streaming ASR/TTS with ONNX Runtime | Apache-2.0 | Not integrated; candidate for future native streaming |
| Silero VAD | Neural VAD | MIT | Not integrated; energy VAD used by default |
| WebRTC VAD | Lightweight VAD | BSD-3-Clause | Evaluation only |
| Piper | Fast local neural TTS | MIT | CLI adapter implemented |
| Kokoro / Kokoro-FastAPI | Local neural TTS via HTTP | Apache-2.0 / MIT (verify packages) | HTTP adapter implemented |
| Hex (anomalyco/hex) | Local dictation service | MIT (see rune-and-hex.md) | Adapter to documented `/transcriptions`; end-to-end not verified here |
| Windows SAPI | Built-in TTS | OS component | Implemented; unit tests cover script generation |

## Open questions

- Real partial-transcript latency for whisper.cpp server vs faster-whisper on
  CPU and on the reference RTX 5060 Ti.
- Acoustic wake-word model (e.g. openWakeWord) vs transcript-based wake word.
- Whether to adopt Hex's embedded mode for microphone-permission identity on
  macOS once packaging/signing is available.