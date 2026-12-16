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

## Following Live actions

![OpenDive pointer](../../apps/desktop/src/agent-pointer.svg)

Settings → Accessibility → Live cursor speed applies to the next task. Fast
allows 40 ms before a modifying action, Balanced allows 120 ms for direct
commands and 160 ms for planned actions, and Deliberate allows 400 ms.
These are configured pauses. Actual latency also depends on the system,
the model and the application. Read-only actions skip the pause.

The pointer marks the target and a short caption follows it. A check or
exclamation mark reports the action result. When there is no target, only
the caption appears. Reduced motion keeps the labels and skips pointer
travel and click animation. Windows visual alignment and timing still need
on-device verification.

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
  (12 tests, 23 total with HUD-core) verifies WCAG AA contrast tokens for
  dark, light and high-contrast themes, focus accent contrast, light-theme
  syntax-highlighting palette, reduced-motion support, landmarks, live
  regions, dialog ARIA/focus management, label association and non-dimmed
  disabled provider cards.
- **Live DOM audit (2026-12-15):** `npm run a11y:audit`
  (`apps/desktop/scripts/a11y-audit.mjs`) walked Chat, Live, Guide, Code and
  all 7 Settings tabs in **light, contrast and dark** themes, plus rendered
  Markdown/code blocks, a Save toast and the delete-all dialog (open, dialog
  semantics/focus inside, Escape close, focus restore): **45 checks,
  0 failures** (0 unnamed controls, 0 placeholder-only fields, 0 duplicate ids,
  0 text-contrast failures, 0 inactive views/tabs, 0 modal focus failures).
  Keyboard Tab traversal shows visible `:focus-visible` outlines.
- **UI Automation/screen-reader facing tree (2026-12-15):** 19 interactive
  controls, 18 focusable, 0 unnamed focusable; New chat/Chat/Live/Guide/Code/
  Settings/Emergency stop/Attach files/Dictate with Hex/Search chats/Profile/
  Model/composer Edit exposed with accessible names; UIA `InvokePattern` on
  Settings and Chat works and Settings tabs expose as TabItems.
- **Product exception (2026-12-15):** the chat composer textarea is kept
  visually quiet on focus (no highlighted focus ring/border; the caret is the
  indicator); this is an explicit product decision. All other inputs, selects,
  buttons and dialogs keep visible focus indicators. The top-center status pill
  exposes an aria-live status region and a named Stop button and is covered by
  contrast/shape tests in `npm test`.
- **Still pending:** manual screen-reader listening with Narrator (installed)
  and NVDA (not installed), OS high-contrast/200% zoom manual pass, other
  dialogs (confirmations, doctor details) and HUD windows in the live scanner,
  and a full automated axe/WCAG suite. We do **not** claim WCAG conformance until that manual audit
  with assistive technologies is completed and recorded here.
- Reporting an accessibility barrier is a priority bug: open an issue with the
  `accessibility` label.
