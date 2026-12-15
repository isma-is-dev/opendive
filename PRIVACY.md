# Privacy Policy

OpenCode Companion is local-first software. This document describes what data
the application processes and where it goes. There is no server operated by
the project, no telemetry and no account requirement.

## Default behavior

- **No telemetry, analytics or crash reporting.** Nothing is sent to the
  project.
- **No account required.** Local models, local speech recognition and local
  automation work without any sign-in.
- **No raw audio or screenshots stored.** Audio buffers and screen frames are
  processed in memory; screenshots are discarded after hashing/OCR unless you
  explicitly export them.
- **Conversation history is stored locally** in a SQLite database under your
  user profile (`%APPDATA%/opencode-companion` on Windows, the platform
  equivalent elsewhere, or `COMPANION_HOME` if set). You can export or delete
  it from Settings or the CLI (`companion sessions`, `companion data delete`).
- **Ephemeral chats** are kept in memory for the current session and are not
  written to disk.
- **Action log:** summaries of executed/denied actions are stored locally for
  transparency; arbitrary screen content is not stored there.
- **Memory:** optional and disabled by default. When enabled, entries stay in
  the local database and can be deleted individually.

## When data leaves your computer

Only when you configure and use a remote provider (for example a cloud model
API, OpenRouter, DeepSeek, OpenCode Zen) or a remote OpenCode server:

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
`companion permissions revoke-all`. Always-blocked capabilities (capturing
credentials, disabling security controls) cannot be granted at all.

## Deleting your data

- `companion data delete` / Settings → Delete all local data removes sessions,
  messages, settings, action log and memories from the local database.
- Deleting the database file has the same effect.
- Logs may contain redacted technical messages; secret-looking values are
  scrubbed by `companion-security::redact_secrets`.

## Your responsibilities

You are responsible for the data you ask Companion to read, summarize or send
to third-party providers, and for complying with applicable laws.

_Last updated: 2026-12-15._