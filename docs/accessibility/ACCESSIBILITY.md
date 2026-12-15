# Accessibility

Accessibility is a core requirement: a person who cannot use a mouse or
keyboard must be able to use OpenDive end to end (after OS-level
permission prompts). We target **WCAG 2.2 AA** for the web UI and native
accessibility semantics on Windows.

## Implemented accessibility features

- **Full keyboard navigation** for the desktop UI: sidebar, sessions, composer,
  model picker, settings, confirmation dialogs (focus trap + Esc to deny),
  Live/Voice/Guide/Code views; visible focus rings.
- **Screen reader support:** semantic landmarks, labels, ARIA roles, live
  regions (`aria-live="polite"`) for streaming responses, task state changes,
  listening/recording state and errors; confirmations are announced.
- **Voice control path:** start/stop listening, push-to-talk, emergency cancel,
  confirmation approvals/denials and processing in English and Spanish. The
  CLI offers a text-only keyboard path for every action.
- **Visual design:** system font stack, resizable text (Settings → Accessibility
  → text scale), high-contrast theme, light/dark themes, indicators that never
  rely on colour alone (icons + text labels for listening, capturing, risk
  level, task state), honour `prefers-reduced-motion` and an in-app "reduce
  motion" setting.
- **Captions/transcripts:** every voice interaction shows partial and final
  transcripts; spoken responses are also displayed as text.
- **Configurable speech rate and voice.**
- **Specific confirmations** with clear, plain-language consequences, and a
  "Deny" that is always the default/safe focus.

## Keyboard shortcuts (desktop)

| Shortcut | Action |
|---|---|
| `Alt+Space` (configurable) | Show/hide overlay |
| `Ctrl+N` | New chat |
| `Ctrl+K` | Command/search palette |
| `Ctrl+Shift+M` | Cycle profile (shows current profile) |
| `Ctrl+Shift+L` | Start/stop Live Mode |
| `Ctrl+Shift+V` | Start/stop Voice push-to-talk |
| `Ctrl+Shift+E` | Emergency stop (also available in tray & UI) |
| `Esc` | Close overlay / deny/cancel current dialog |
| `Enter` / `Shift+Enter` | Send / newline in composer |

## Testing scenarios

Manual and scripted scenarios cover motor, visual and hearing limitations:

1. **Motor:** complete a chat, start/stop voice push-to-talk via keyboard only,
   approve and deny a confirmation via keyboard, cancel a Live task with the
   emergency shortcut.
2. **Visual:** navigate with a screen reader (NVDA/Narrator) through sidebar,
   messages, model picker, confirmation dialog; enable high contrast and 200%
   text scale; verify no state depends on colour alone.
3. **Hearing:** run a voice session with captions only (TTS muted) and verify
   transcripts, task states and errors are visible.
4. **Cognitive:** reduced motion, plain-language confirmation consequences,
   error messages that explain the next step.

## Verification status (honest)

- **Automated checks (2026-12-15):** `apps/desktop/tests/accessibility.test.ts`
  verifies WCAG AA contrast tokens for dark, light and high-contrast themes,
  focus accent contrast, reduced-motion support, landmarks, live regions,
  dialog ARIA and label association. A live CDP audit over every main view and
  Settings tab in the default dark theme found 0 unnamed controls, 0
  placeholder-only form controls, 0 duplicate ids, 0 missing image alts and 0
  text-contrast failures; keyboard Tab traversal showed visible
  `:focus-visible` outlines. Details, fixes and limits:
  [`AUDIT_2026-12-15.md`](AUDIT_2026-12-15.md).
- **Still pending:** manual screen-reader testing (NVDA/Narrator), live DOM
  passes in light/high-contrast themes and a full automated axe/WCAG suite.
  We do **not** claim WCAG conformance until that manual audit with assistive
  technologies is completed and recorded here.
- Reporting an accessibility barrier is a priority bug: open an issue with the
  `accessibility` label.