# Roadmap

The project is built in the phases described in the architecture documents under `docs/`.

- Phase 0 — Research and Architecture
- Phase 1 — Desktop Foundation
- Phase 2 — Global OpenDive
- Phase 3 — Intelligence Integration
- Phase 4 — Voice
- Phase 5 — Semantic Computer Use
- Phase 6 — Visual Computer Use
- Phase 7 — Live Mode
- Phase 8 — Guide Mode
- Phase 9 — Offline and Accessibility
- Phase 10 — Cross-platform
- Phase 11 — Hardening and Performance
- Phase 12 — Open Source Release

## OpenDive v0.2 — Real-Time Desktop Intelligence (2026-12-15)

Goal: evolve from turn-based chat-with-tools into a continuous, minimal desktop
capability. Detailed specification is kept in the project task notes; status is
tracked honestly here and in `STATUS.md`.

| Phase | Scope | Status |
|---|---|---|
| 0 | Audit, baseline tests, Skydive research | In progress (existing research in `docs/research/skydive-analysis.md`; baseline tests green) |
| 1 | Unified minimal experience (capsule, cursor, contextual questions) | Partial: single Chat surface, top status pill, cursor mark/icons and orb exist; capsule text input / real mic-activity wave not yet redesigned |
| 2 | User control and safety (InputArbiter, global emergency stop, contextual policy) | Partial: Stop/emergency phrases, double-Esc in focused window, permissions/confirmations exist; global OS input arbiter and contextual action-risk engine **not implemented** |
| 3 | Persistent desktop session (context, corrections, references) | Partial: companion voice now reuses one session and passes recent context to the planner; full `DesktopInteractionSession` world state is pending |
| 4 | Real multimodal computer use (images in planner, grounding, adaptive capture) | Partial: OCR/grounding/capture infrastructure exists; planner still receives no image payloads |
| 5 | Real-time voice (native streaming ASR, adaptive end-of-turn, AEC, wake word) | Partial: continuous VAD capture, barge-in, companion orb and Hex auto-detection; still segmented ASR, no native streaming decoder/AEC/wake model |
| 6 | Incremental intelligence (partial intent, action scheduler, streaming tools, fast path) | Partial: deterministic intent fast path (incl. websites/URLs) and planner; incremental/tool streaming scheduler pending |
| 7 | Visual collaboration (natural annotations, dynamic anchoring) | Partial: Guide annotations + stale detection and agent-driven `annotate` overlay (boxes/highlights/circles/arrows/ink/labels/cards/text, element-targeted) exist; dynamic anchoring to moving elements and full teach/do transitions pending |
| 8 | Local and free experience (capability routing, onboarding, hardware profiles) | Partial: OpenCode/Go + local providers, offline profile, model discovery; simplified Free/Local/BYOM onboarding pending |
| 9 | Hardening, real desktop benchmarks, accessibility | Partial: unit/integration/a11y/axe checks and mock plus sandboxed D6 pass; real VM/OSWorld runs and manual screen-reader passes pending |
| 10 | Public release candidate (installer, docs, checksums, landing material) | In progress: unsigned Windows NSIS installer, docs and release notes exist; native Debian debug bundle inspected, GUI and physical microphone still untested in headless CI; public Release and signing pending owner approval |

### Product iteration

Continue through the full roadmap in small, independently verified changes
rather than measuring progress by the name of the development branch.
Keep CI claims, physical test results and simulated evidence distinct.

| Focus | Next concrete check |
|---|---|
| First run and distribution | Open the packaged app on a real Windows 11 or Linux desktop, check Doctor with no account, then record platform support and any missing device or dependency. No signed or public build without maintainer approval. |
| Accessible desktop and voice | Exercise the keyboard reply and per-question microphone consent on an installed desktop and with a screen reader. Simulated tests now cover both composers, denied or repeated microphone requests, and stale question IDs. Next, verify focus recovery when switching windows mid-question. |
| Portability and assurance | Keep the Linux package and offline UI smoke checks in PR CI. Exercise Linux X11 and Wayland capabilities separately with a disposable user session; validate the physical microphone and screen reader on supported hardware. |
| Local-first onboarding | Make unavailable audio and models clear before asking for credentials, templates or permissions. Reproduce new-account and no-device flows without network services. |
