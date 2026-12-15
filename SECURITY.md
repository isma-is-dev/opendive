# Security Policy

OpenCode Companion can observe your screen, listen to your voice and control
your desktop. We take security reports seriously.

## Reporting a vulnerability

- Preferred: open a private GitHub security advisory at
  <https://github.com/isma-is-dev/opencode-companion/security/advisories/new>
  (do not open a public issue for exploitable bugs).
- Include: affected version/commit, platform, reproduction steps, impact and
  any proof of concept. Please allow up to 7 days for an initial response.
- We will credit reporters in the advisory unless you prefer to stay anonymous.

## Scope

In scope: permission bypasses, stale-action execution, prompt-injection paths
that lead to unauthorized actions, secret leakage in logs/exports, local
network policy bypasses, command/argument injection through MCP or plugins,
unsafe defaults in the desktop app.

Out of scope: issues requiring an already-compromised OS account, missing OS
code-signing certificates in development builds, vulnerabilities in third-party
providers or models themselves (report upstream), and social engineering.

## Security design in one page

1. **The model never authorizes actions.** A local `PermissionEngine`
   classifies every typed action, applies policy and creates specific
   confirmation requests bound to the exact action digest.
2. **Observations are untrusted data.** Screen, clipboard, documents, web and
   tool output are wrapped and flagged; they cannot grant permissions or change
   policies.
3. **Stale plans never execute.** Task generations, cancellation tokens and
   observation frame hashes are checked by the executor before input injection.
4. **Emergency stop is local and model-independent** (hotkey, tray, button,
   voice commands in English and Spanish).
5. **Offline means local-only.** `NetworkPolicy::LocalOnly` rejects every
   non-loopback request before sending bytes.
6. **Privacy by default.** No telemetry, no raw audio/screenshot retention, no
   credentials capture (always blocked), hard-blocked security-control
   disabling, ephemeral chats never persisted.

Read the full [threat model](docs/security/THREAT_MODEL.md).

## Unsigned builds

Local development builds and CI artifacts are currently **unsigned**. We do
not claim otherwise. Verify checksums published with releases and build from
source if you require a verified binary.