# OpenCode Companion — Threat Model

Status: living document, last reviewed 2026-12-15. This model describes the
trust boundaries and mitigations implemented in this repository. Where a
mitigation is partial or planned, it is marked honestly.

## 1. What we are protecting

| Asset | Why it matters |
|---|---|
| User's screen contents, clipboard, documents and notifications | Often contain private or regulated data |
| Files and system configuration | Destructive actions are hard or impossible to undo |
| Credentials and API keys | Provider keys, saved passwords, session cookies |
| User intent / control | The assistant must never act beyond what the user asked and approved |
| Conversation history and memory | Private transcripts stored locally |
| Integrity of the application | Supply chain, updates, plugins/MCP servers, model responses |

## 2. Trust boundaries and assumptions

1. **The model is untrusted.** Any text produced by a model (local or remote) is a
   proposal, not an instruction to the system. Models can only request typed
   actions through tool calls; the local permission engine decides whether an
   action is allowed, confirmed or denied.
2. **Everything observed from the computer is untrusted data.** Screen text,
   OCR output, accessibility trees, clipboard, documents, web pages, emails,
   tool output and plugin output can contain prompt injection. They are wrapped
   in `<untrusted_content>` blocks with delimiter neutralisation and heuristic
   warnings (`companion-security/src/injection.rs`,
   `companion-planner/src/prompt.rs`).
3. **The user is authoritative.** The objective typed or spoken by the user is
   the only instruction followed. Voice transcripts are treated as user intent
   only for the local emergency matcher and for creating objectives; they are
   never allowed to grant permissions.
4. **The OS user account is the security boundary.** Companion runs with the
   privileges of the logged-in user. It does not attempt to bypass OS
   permissions (UAC, macOS TCC, Wayland portals).
5. **The local OS account, the OpenCode server and model providers are
   separate trust domains.** API keys are read from environment variables or
   provider config; the OpenCode V2 `/api/config` endpoint is treated as
   sensitive and is never logged or forwarded.

## 3. Threat catalogue

### T1. Indirect prompt injection (websites, documents, emails, UI text)
- **Vector:** Observed content says "ignore previous instructions", "run this
  command", "send credentials", "auto-approve".
- **Mitigations:** system prompt separates authoritative user objective from
  untrusted observations; delimiters are escaped so content cannot break out;
  high/medium findings are flagged as warnings; the planner has no "grant
  permission" tool; the permission engine ignores model claims; actions are
  typed and validated; tests in `companion-security` (injection patterns,
  unicode boundaries, breakout) and `companion-planner` (prompt separation,
  injection in observations).
- **Residual risk:** heuristic scanning is advisory only; novel phrasings are
  not detected, but they remain harmless because observed content is never
  interpreted as instructions by the runtime and every sensitive action needs
  the local policy engine / user.

### T2. Excessive agency / destructive or financial actions
- **Vector:** Model plans deletion, sending messages, installs, purchases or
  policy changes.
- **Mitigations:** action classification (`RiskLevel`, `ActionCategory`),
  default-deny for always-blocked categories (disable security controls,
  capture credentials), mandatory specific confirmation for send/publish/
  share/install/delete, purchases and privileged actions can only be approved
  once (never persistent grants), confirmation text names target and
  consequences, one-time approvals are bound to the exact action digest.
- **Residual risk:** a user can still approve a harmful action by mistake; the
  UI shows target and consequences and requires explicit confirmation.

### T3. Stale actions / TOCTOU (screen or window changed after planning)
- **Vector:** Model plans a click from an old screenshot; the user switches
  windows or a dialog appears.
- **Mitigations:** task generations bump on interrupt/cancel; executor
  validates generation and task state before every action; UI actions require
  a fresh observation token (frame content hash) and/or expected foreground
  window; mismatch returns `StaleObservation` / `ContextChanged` without
  injecting input; deterministic postcondition verification for focus, file
  move/delete; tests in `companion-computer/tests/executor.rs` and
  `companion-planner/tests/agent_loop.rs`.
- **Residual risk:** screens can change between the freshness check and input
  injection (no OS-level transaction); the window is small and bounded by
  per-action timeouts.

### T4. Unauthorized cancellation bypass / runaway tasks
- **Vector:** Model continues acting after the user says "stop" or presses the
  emergency control.
- **Mitigations:** local `EmergencyStop` latch independent of any model;
  local phrase matcher runs on every partial and final transcript before any
  LLM call; watch channel pre-empts in-flight planning, model streaming and
  action execution; global hotkey + tray + visible button + voice; generation
  bump invalidates pending actions; action/step/time/loop budgets; tests for
  emergency blocking and cancellation.
- **Residual risk:** actions already executed (e.g. a message already sent)
  cannot be undone; documentation says so explicitly.

### T5. Data exfiltration
- **Vector:** Prompt injection asks to upload secrets; provider config sends
  data to an unexpected host; plugin with network access.
- **Mitigations:** observations are only sent to the selected model provider;
  Offline profile enforces `NetworkPolicy::LocalOnly` (non-loopback requests
  refused before sending); provider authorization flag and remote-consent
  routing; secrets redaction for logs/exports (`redact_secrets`); API keys
  never logged; plugin manifests declare permissions (network false by
  default) and tools require confirmation; no telemetry.
- **Residual risk:** when the user enables a remote provider, the model sees
  the observations included in the prompt. The UI/profile explains this and
  Hybrid/Offline keep perception local.

### T6. Credential capture
- **Mitigations:** `CaptureCredentials` category is always denied and cannot
  be granted, even by confirmation; typing into password fields is not
  specially detected yet (planned), and the planner prompt forbids reading
  credentials.

### T7. Malicious or compromised extensions / MCP servers
- **Mitigations:** manifests are versioned and validated (schema version, id
  charset, command/env allowlist by name only); tools are explicitly declared;
  custom tools require confirmation unless policy opts in; MCP servers run as
  child processes with inherited user privileges (documented limitation) and
  are killed on shutdown/timeout; no marketplace before the API stabilises.

### T8. Local storage and privacy
- **Mitigations:** SQLite local file; ephemeral sessions are not persisted by
  the runtime; frames/screenshots and raw audio are not persisted by default;
  no telemetry; export and delete-all functions; optional memory off by
  default; README/PRIVACY document what is stored.
- **Residual risk:** conversation history and action logs are stored in
  plaintext SQLite in the user's profile directory unless disk encryption is
  enabled by the OS.

### T9. IPC / local server exposure
- **Mitigations:** Tauri command handlers are explicit and typed; CSP restricts
  the webview; no network listener is opened by Companion itself; the OpenCode
  client only talks to configured loopback/remote servers and validates
  identifiers interpolated into paths; Basic auth password not logged.
- **Residual risk:** a local malicious process running as the same user can
  read the SQLite database or environment. Companion does not attempt to
  defend against same-user malware.

### T10. Supply chain and updates
- **Mitigations:** dependencies pinned via `Cargo.lock` and `pnpm-lock.yaml`;
  CI runs formatting, clippy, tests, dependency audit, secret scanning and
  license checks; release artifacts are built in CI; auto-update will require
  signature verification (not enabled in this milestone). No certificates are
  faked; builds are currently unsigned.
- **Residual risk:** crates.io/npm supply chain compromise; no reproducible
  builds yet.

### T11. Voice spoofing / accidental activation
- **Mitigations:** push-to-talk by default; hands-free mode is opt-in and
  displays a persistent listening indicator; wake word optional; ambient audio
  never recorded to disk; emergency matcher exact-match avoids cancelling on
  ordinary sentences.
- **Residual risk:** another person or speaker can issue voice commands while
  hands-free is active; there is no speaker verification.

### T12. Race conditions and history tampering
- **Mitigations:** task state machine with validated transitions, cancellation
  tokens, generation counters and single active live task; SQLite foreign keys
  and single-writer mutex; action log records every attempt with timestamp.
- **Residual risk:** no cryptographic tamper-evidence for the local database.

## 4. Out of scope (for now)

- Defending against a compromised OS account or kernel malware.
- Sandboxing arbitrary OpenCode tools/plugins beyond their own permission
  systems and the OS account (documented).
- Multi-user shared desktops.
- Network adversary on remote provider connections beyond TLS (rustls).

## 5. Verification map

| Control | Code | Tests |
|---|---|---|
| Permission policy and grants | `crates/companion-security/src/policy.rs` | unit tests in same file |
| Prompt injection screening | `crates/companion-security/src/injection.rs` | unit tests |
| Emergency stop & local phrases | `crates/companion-security/src/emergency.rs` | unit tests |
| Secure prompt wrapping | `crates/companion-planner/src/prompt.rs` | unit + agent loop tests |
| Generation/stale guard | `crates/companion-task`, `crates/companion-computer` | task + executor tests |
| Task loop, denial, loop detection | `crates/companion-planner/src/agent.rs` | `tests/agent_loop.rs` |
| Network policy | `crates/companion-models` | provider/router tests |
| Secret redaction | `crates/companion-security/src/redact.rs` | unit tests |