# Privacy Policy

OpenDive is local-first software. This document describes what data
the application processes and where it goes. There is no server operated by
the project, no telemetry and no account requirement.

## Default behavior

- **No telemetry, analytics or crash reporting.** Nothing is sent to the
  project.
- **No account required.** Local models, local speech recognition and local
  automation work without any sign-in.
- **No raw audio or screenshots stored.** Audio buffers and screen frames are
  processed in memory; screenshots are discarded after hashing/OCR unless you
  explicitly export them. When Windows OCR is used, the frame is written to a
  short-lived temporary PNG that is deleted immediately after recognition.
- **Hex dictation stays local.** The composer microphone and Live Mode's
  spoken questions talk only to Hex's local API on `127.0.0.1`. Hex captures
  audio from your microphone and returns a transcript; OpenDive never writes
  the audio to disk. Check Hex's own privacy policy for how Hex handles audio.
- **OpenCode sandboxed sessions.** When you select an OpenCode model, OpenDive
  creates a temporary session in the local OpenCode service with the requested
  model and all OpenCode-native tools denied, then deletes the session after
  the reply. The prompt and planner observations are processed by the model
  provider OpenCode uses (free `opencode`/`opencode-go` models run remotely);
  the Offline profile refuses models marked remote.
- **Conversation history is stored locally** in a SQLite database under your
  user profile (`%APPDATA%/opendive` on Windows, the platform
  equivalent elsewhere, or `COMPANION_HOME` if set). You can export or delete
  it from Settings or the CLI (`opendive sessions`, `opendive data delete`).
- **Ephemeral chats** are kept in memory for the current session and are not
  written to disk.
- **Action log:** summaries of executed/denied actions are stored locally for
  transparency; arbitrary screen content is not stored there.
- **Memory:** optional and disabled by default. When enabled, entries stay in
  the local database and can be deleted individually.

## When data leaves your computer

Only when you configure and use a remote provider (for example a cloud model
API, OpenRouter, DeepSeek, OpenCode Zen, or a free OpenCode model whose
inference runs on OpenCode's servers) or a remote OpenCode server:

- The prompt sent to that provider includes your objective, relevant
  conversation turns, and the observations attached by the planner (for
  example a window title or accessibility tree summary).
- API keys are read from environment variables or local configuration and are
  sent only to that provider.
- The **Offline** profile refuses all non-loopback network requests.
- The **Free** and **Hybrid** profiles prefer local models and mark when a
  provider is remote; **Private cloud** uses only providers you enabled.

We do not control third-party providers; review their privacy policies before
sending them data. Do not assume absolute privacy when a remote model is in
use.

## Permissions and revocation

Permissions are granted by you (once, per task, per session, globally or for a
directory/application) and can be revoked from Settings or
`opendive permissions revoke-all`. Always-blocked capabilities (capturing
credentials, disabling security controls) cannot be granted at all.

## Deleting your data

- `opendive data delete` / Settings → Delete all local data removes sessions,
  messages, settings, action log and memories from the local database.
- Deleting the database file has the same effect.
- Logs may contain redacted technical messages; secret-looking values are
  scrubbed by `companion-security::redact_secrets`.

## Your responsibilities

You are responsible for the data you ask OpenDive to read, summarize or send
to third-party providers, and for complying with applicable laws.

_Last updated: 2026-12-15._