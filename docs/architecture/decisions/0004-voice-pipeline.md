# ADR-0004: Local voice pipeline with pluggable ASR/TTS and model-independent emergency path

- Status: accepted (2026-12-15)
- Context: Voice must work locally without subscriptions and remain interruptible.
- Decision: `companion-voice` provides an adaptive energy VAD, 16 kHz mono PCM
  pipeline, OpenAI-compatible HTTP ASR (`/v1/audio/transcriptions`, supported
  by whisper.cpp server, faster-whisper server, speaches), whisper.cpp CLI
  adapter, OpenAI-compatible TTS (`/v1/audio/speech` for Kokoro/Piper servers)
  and Windows SAPI TTS, plus CLI adapters for piper/espeak/say. Hex is treated
  as an optional external service via the OpenAI-compatible endpoint or its
  documented local API when available. Emergency phrases are matched locally
  on every partial and final transcript and trigger `EmergencyStop` before any
  LLM call; barge-in cancels playback immediately.
- Consequences: no heavy native inference libs linked into the app; users
  install a local engine (Ollama/whisper.cpp server) or use Windows SAPI for
  speech out of the box; model downloads are documented separately.