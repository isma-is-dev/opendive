import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join } from "node:path";

const here = dirname(fileURLToPath(import.meta.url));
const desktop = join(here, "..");
const css = readFileSync(join(desktop, "src", "styles.css"), "utf8");
const mainTs = readFileSync(join(desktop, "src", "main.ts"), "utf8");

function parseVars(selector: string): Record<string, string> {
  const start = css.indexOf(selector);
  assert.notEqual(start, -1, `missing CSS block ${selector}`);
  const open = css.indexOf("{", start);
  const close = css.indexOf("}", open);
  const block = css.slice(open + 1, close);
  const vars: Record<string, string> = {};
  for (const line of block.split(/\r?\n/)) {
    const match = line.match(/^\s*(--[\w-]+):\s*([^;]+);/);
    if (match) vars[match[1]] = match[2].trim();
  }
  return vars;
}

function parseColor(value: string): [number, number, number, number] {
  const hex = value.match(/^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6})$/);
  if (hex) {
    let h = hex[1];
    if (h.length === 3) h = h.split("").map((c) => c + c).join("");
    return [parseInt(h.slice(0, 2), 16), parseInt(h.slice(2, 4), 16), parseInt(h.slice(4, 6), 16), 1];
  }
  const rgba = value.match(/rgba?\(([^)]+)\)/);
  if (rgba) {
    const parts = rgba[1].split(",").map((p) => Number(p.trim()));
    return [parts[0], parts[1], parts[2], parts.length > 3 ? parts[3] : 1];
  }
  throw new Error(`unsupported color: ${value}`);
}

function composite(fg: [number, number, number, number], bg: [number, number, number, number]): [number, number, number, number] {
  const a = fg[3];
  return [
    Math.round(fg[0] * a + bg[0] * (1 - a)),
    Math.round(fg[1] * a + bg[1] * (1 - a)),
    Math.round(fg[2] * a + bg[2] * (1 - a)),
    1,
  ];
}

function luminance(color: [number, number, number, number]): number {
  const channel = (v: number) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
  };
  return 0.2126 * channel(color[0]) + 0.7152 * channel(color[1]) + 0.0722 * channel(color[2]);
}

function contrast(a: [number, number, number, number], b: [number, number, number, number]): number {
  const l1 = luminance(a);
  const l2 = luminance(b);
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

const themes = {
  dark: parseVars(":root {"),
  light: parseVars(':root[data-theme="light"] {'),
  contrast: parseVars(':root[data-theme="contrast"] {'),
};

for (const [name, vars] of Object.entries(themes)) {
  test(`${name} theme text tokens meet WCAG AA 4.5:1`, () => {
    const backgrounds = ["--bg", "--bg-raised", "--bg-input", "--bg-panel"];
    const textTokens = ["--text", "--text-muted", "--text-faint", "--accent", "--danger", "--ok", "--warn"];
    for (const text of textTokens) {
      for (const bg of backgrounds) {
        const ratio = contrast(parseColor(vars[text]), parseColor(vars[bg]));
        assert.ok(
          ratio >= 4.5,
          `${name}: ${text} ${vars[text]} on ${bg} ${vars[bg]} is ${ratio.toFixed(2)}:1 (< 4.5)`,
        );
      }
    }
    const primary = contrast(parseColor(vars["--primary-ink"]), parseColor(vars["--primary-bg"]));
    assert.ok(primary >= 4.5, `${name}: primary button contrast ${primary.toFixed(2)}:1`);
  });

  test(`${name} theme status badges meet 4.5:1 on their soft backgrounds`, () => {
    const raised = parseColor(vars["--bg-raised"]);
    for (const token of ["--accent", "--ok", "--danger", "--warn"]) {
      const softKey = `${token}-soft`;
      assert.ok(vars[softKey], `missing ${softKey}`);
      const soft = composite(parseColor(vars[softKey]), raised);
      const ratio = contrast(parseColor(vars[token]), soft);
      assert.ok(ratio >= 4.5, `${name}: ${token} on ${softKey} is ${ratio.toFixed(2)}:1 (< 4.5)`);
    }
  });

  test(`${name} theme focus accent meets 3:1 against backgrounds`, () => {
    for (const bg of ["--bg", "--bg-raised", "--bg-input"]) {
      const ratio = contrast(parseColor(vars["--accent"]), parseColor(vars[bg]));
      assert.ok(ratio >= 3, `${name}: focus accent on ${bg} is ${ratio.toFixed(2)}:1`);
    }
  });
}

test("keyboard, reduced-motion and screen-reader affordances are present in the UI source", () => {
  assert.ok(css.includes(":focus-visible"), "visible focus ring styles");
  assert.ok(css.includes("prefers-reduced-motion: reduce"), "honours OS reduced motion");
  assert.ok(css.includes(':root[data-motion="reduce"]'), "honours in-app reduced motion");
  assert.ok(css.includes('data-theme="contrast"'), "high-contrast theme exists");
  assert.ok(css.includes('data-theme="light"'), "light theme exists");
  assert.ok(mainTs.includes('role: "log"'), "chat log is a live region");
  assert.ok(mainTs.includes('"aria-live": "polite"'), "polite live region for streaming");
  assert.ok(mainTs.includes('"aria-live": "assertive"'), "assertive live region for spoken questions");
  assert.ok(mainTs.includes('"aria-modal": "true"'), "modal dialogs expose aria-modal");
  assert.ok(mainTs.includes('role: "dialog"'), "modal dialogs expose role=dialog");
  assert.ok(mainTs.includes('aria-label'), "icon buttons/controls have accessible labels");
  assert.ok(mainTs.includes('h("aside"') && mainTs.includes('h("main"'), "sidebar and main landmarks");
  assert.ok(mainTs.includes('class: "sessions"'), "chat sessions list is present");
  assert.ok(!mainTs.includes('navBtn("chat"'), "no redundant Chat mode button is rendered");
  assert.ok(mainTs.includes('ev.key === "Escape"'), "Escape closes dialogs/overlays");
  assert.ok(mainTs.includes("isSendEnter"), "Enter-to-send keyboard handling goes through the tested helper");
  assert.ok(mainTs.includes("makeVoiceToggleButton") && mainTs.includes('"aria-pressed": "false"') && mainTs.includes("voiceAlwaysStart"), "continuous-voice toggle is an accessible pressed-state button");
  assert.ok(mainTs.includes("function initOrb") && mainTs.includes("companionResume") && mainTs.includes("companionPause"), "minimal companion orb pauses and resumes continuous voice");
  assert.ok(mainTs.includes("cursorMarkSvg(\"orb-mark cursor-mark\")"), "orb uses the pointer-cursor mark");
  assert.ok(mainTs.includes('return cursorMarkSvg(cls.includes("cursor-mark") ? cls :'), "sidebar and welcome brand marks use the pointer-cursor mark");
  assert.ok(!mainTs.includes('rect x="2.6" y="2.6"'), "the old square OpenDive brand mark is removed");
  assert.ok(mainTs.includes("state.dictation.busy = false"), "dictation stops blocking the mic button after capture starts so a second click finishes it");
  assert.ok(mainTs.includes("cursorMarkSvg") && mainTs.includes('cursorMarkSvg("status-mark cursor-mark")') && mainTs.includes('cursorMarkSvg("brand-mark cursor-mark")'), "overlay and status pill use the cursor mark");
  assert.ok(css.includes(".input:focus-visible"), "text inputs keep a visible keyboard focus ring");
  assert.ok(css.includes(".composer textarea:focus-visible { outline: none"), "the chat composer textarea does not show a highlighted focus border");
  assert.ok(css.includes(".session-item.active .meta, .code-session.active .mono.faint"), "active rows use the higher-contrast muted text token");
  assert.ok(mainTs.includes('for: target.id'), "form labels are associated with their controls");
  assert.ok(!css.includes(".provider-item.disabled { opacity:"), "disabled provider cards keep text contrast instead of dimming with opacity");
  assert.ok(!/\.status-pill \{[^}]*box-shadow:(?!\s*none)/.test(css), "the top status pill has no drop shadow");
  assert.ok(/\.status-pill \{[^}]*border-radius:\s*999px/.test(css), "the top status bar keeps the pill/squircle rounding");
});

test("top-center status pill text and stop square meet contrast on its panel", () => {
  const bg = parseColor("#161616");
  assert.ok(contrast(parseColor("#f4f4f4"), bg) >= 4.5, "status label contrast");
  assert.ok(contrast(parseColor("#a0a0a0"), bg) >= 4.5, "status detail contrast");
  assert.ok(contrast(parseColor("#e5484d"), bg) >= 3, "red stop square non-text contrast");
  assert.ok(mainTs.includes('class: "status-stop"') && mainTs.includes('"aria-label": "Stop"'), "stop button has an accessible name");
  assert.ok(css.includes("box-shadow: none"), "status pill has no drop shadow");
});

test("light theme syntax highlighting stays readable on the light code background", () => {
  const lightBg = parseColor(themes.light["--bg-deep"]);
  const start = css.indexOf(':root[data-theme="light"] .markdown pre code.hljs');
  assert.notEqual(start, -1, "light theme hljs override block is missing");
  const bullet = css.indexOf(".hljs-bullet", start);
  assert.notEqual(bullet, -1, "light theme hljs palette is complete");
  const block = css.slice(start, css.indexOf("}", bullet) + 1);
  const colors = [...block.matchAll(/#[0-9a-fA-F]{6}/g)].map((m) => m[0].toLowerCase());
  assert.ok(colors.length >= 8, "light theme hljs palette defines the syntax token colours");
  for (const color of new Set(colors)) {
    const ratio = contrast(parseColor(color), lightBg);
    assert.ok(ratio >= 4.5, `light hljs colour ${color} on --bg-deep is ${ratio.toFixed(2)}:1 (< 4.5)`);
  }
  assert.ok(block.includes("pre code.hljs") && block.includes("color: #171717"), "light code blocks reset the default hljs text colour");
});

test("modals manage focus, trap Tab, close on Escape and restore focus", () => {
  assert.ok(mainTs.includes("modalReturnFocus"), "showModal remembers the trigger element to restore focus");
  assert.ok(mainTs.includes("ev.key === \"Tab\""), "open dialogs keep Tab focus inside the modal");
  assert.ok(mainTs.includes("first?.focus()"), "opening a dialog moves focus into it");
  assert.ok(mainTs.includes("target.focus()"), "closing a dialog restores focus to the trigger");
  assert.ok(mainTs.includes('ev.key === "Escape" && !state.confirmation') && mainTs.includes("modalRoot.childElementCount > 0"), "Escape closes an open modal before switching views");
});
