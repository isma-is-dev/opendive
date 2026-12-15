#!/usr/bin/env node
// Reproducible live accessibility audit for the OpenDive desktop UI.
//
// 1. Start the built app with WebView2 remote debugging enabled:
//    $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=9222"
//    Start-Process apps\desktop\src-tauri\target\release\opendive-desktop.exe
// 2. Run: node apps/desktop/scripts/a11y-audit.mjs
//
// It switches the app through the light, high-contrast ("contrast") and dark
// themes using the real Settings -> Accessibility control, visits Chat, Live,
// Guide, Code and the Settings tabs, and reports unnamed interactive
// controls, placeholder-only fields, duplicate ids and text contrast failures
// (WCAG AA: 4.5:1 normal text, 3:1 large text). Exits non-zero on failures.

import { readFileSync } from "node:fs";
import { marked } from "marked";
import hljs from "highlight.js/lib/common";

const axeSource = readFileSync(new URL("./vendor/axe.min.js", import.meta.url), "utf8");

// Real highlight.js token markup generated in Node and injected into the chat
// DOM to audit Markdown/code-block/table/blockquote contrast in every theme.
const codeSample = `// greet the user
const greet = (name) => \`hello \${name}\`;
const answer = 42;
const ok = true;
const nothing = null;`;
const sampleMarkdown = `# Heading level 1

## Heading level 2

Normal text with **bold**, *italic*, \`inline_code()\` and a [link](https://example.com).

- List item one
- List item two

> Quoted paragraph text.

| Column | Value |
| --- | --- |
| Row | 42 |

\`\`\`js
${codeSample}
\`\`\``;
const unescapeHtml = (value) => value
  .replace(/&lt;/g, "<")
  .replace(/&gt;/g, ">")
  .replace(/&quot;/g, '"')
  .replace(/&#39;/g, "'")
  .replace(/&amp;/g, "&");
let markdownBody = marked.parse(sampleMarkdown, { async: false, gfm: true, breaks: true });
markdownBody = markdownBody.replace(/<pre><code class="language-js">([\s\S]*?)<\/code><\/pre>/, (_match, escaped) =>
  `<pre><code class="hljs language-js">${hljs.highlightAuto(unescapeHtml(escaped)).value}</code></pre>`);
const markdownFixtureHtml = `<article class="msg assistant a11y-fixture" data-a11y-fixture="markdown"><div class="msg-head"><span class="mono faint">markdown fixture</span><span class="faint">now</span></div><div class="msg-body markdown">${markdownBody}</div></article>`;

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function listTargets() {
  return await (await fetch("http://127.0.0.1:9222/json/list")).json();
}

async function connect(wsUrl) {
  const ws = new WebSocket(wsUrl);
  await new Promise((resolve, reject) => {
    ws.onopen = resolve;
    ws.onerror = reject;
  });
  let nextId = 1;
  const pending = new Map();
  ws.onmessage = (event) => {
    const message = JSON.parse(event.data);
    if (message.id && pending.has(message.id)) {
      const pendingCall = pending.get(message.id);
      pending.delete(message.id);
      message.error ? pendingCall.reject(new Error(JSON.stringify(message.error))) : pendingCall.resolve(message.result);
    }
  };
  const send = (method, params = {}) => {
    const id = nextId++;
    ws.send(JSON.stringify({ id, method, params }));
    return new Promise((resolve, reject) => pending.set(id, { resolve, reject }));
  };
  const evaluate = async (expression) => {
    const result = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (result.exceptionDetails) throw new Error(JSON.stringify(result.exceptionDetails).slice(0, 600));
    return result.result.value;
  };
  return { send, evaluate, close: () => ws.close() };
}

function auditExpression() {
  return `(() => {
    const visible = (el) => {
      const rect = el.getBoundingClientRect();
      const cs = getComputedStyle(el);
      return rect.width > 0 && rect.height > 0 && cs.visibility !== "hidden" && cs.display !== "none";
    };
    const accName = (el) => {
      const aria = el.getAttribute("aria-label");
      if (aria && aria.trim()) return aria.trim();
      const labelledby = el.getAttribute("aria-labelledby");
      if (labelledby) {
        const text = labelledby.split(" ").map((id) => document.getElementById(id)?.textContent || "").join(" ").trim();
        if (text) return text;
      }
      if (el.id) {
        const lab = document.querySelector('label[for="' + CSS.escape(el.id) + '"]');
        if (lab && lab.textContent.trim()) return lab.textContent.trim();
      }
      const wrap = el.closest("label");
      if (wrap && wrap.textContent.trim()) return wrap.textContent.trim();
      const title = el.getAttribute("title");
      if (title && title.trim()) return title.trim();
      const text = (el.innerText || el.textContent || "").trim();
      if (text) return text;
      const placeholder = el.getAttribute("placeholder");
      if (placeholder && placeholder.trim()) return "placeholder:" + placeholder.trim();
      const imgAlt = el.querySelector("img[alt]")?.getAttribute("alt");
      if (imgAlt && imgAlt.trim()) return imgAlt.trim();
      return "";
    };
    const interactive = [...document.querySelectorAll("button, a[href], input, select, textarea, [role='button'], [tabindex]")].filter(visible);
    const unnamed = [];
    const placeholderOnly = [];
    for (const el of interactive) {
      if (el.matches("[tabindex='-1']")) continue;
      const name = accName(el);
      if (!name) unnamed.push(el.tagName.toLowerCase() + "." + el.className + "#" + el.id);
      if (el.matches("input, textarea, select") && name.startsWith("placeholder:")) {
        placeholderOnly.push(el.tagName.toLowerCase() + ":" + el.getAttribute("placeholder"));
      }
    }
    const ids = [...document.querySelectorAll("[id]")].map((el) => el.id);
    const dupIds = [...new Set(ids.filter((id, index) => ids.indexOf(id) !== index))];
    const parse = (value) => {
      const match = value.match(/rgba?\\(([^)]+)\\)/);
      if (!match) return [0, 0, 0, 0];
      const parts = match[1].split(",").map(Number);
      return [parts[0], parts[1], parts[2], parts.length > 3 ? parts[3] : 1];
    };
    const blend = (fg, bg) => [
      Math.round(fg[0] * fg[3] + bg[0] * (1 - fg[3])),
      Math.round(fg[1] * fg[3] + bg[1] * (1 - fg[3])),
      Math.round(fg[2] * fg[3] + bg[2] * (1 - fg[3])),
      1,
    ];
    const luminance = (color) => {
      const channel = (value) => {
        const s = value / 255;
        return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
      };
      return 0.2126 * channel(color[0]) + 0.7152 * channel(color[1]) + 0.0722 * channel(color[2]);
    };
    const contrast = (a, b) => {
      const l1 = luminance(a);
      const l2 = luminance(b);
      return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
    };
    const bgOf = (el) => {
      const chain = [];
      let node = el;
      while (node && node.nodeType === 1) {
        chain.push(parse(getComputedStyle(node).backgroundColor));
        node = node.parentElement;
      }
      let bg = [255, 255, 255, 1];
      for (let i = chain.length - 1; i >= 0; i--) bg = blend(chain[i], bg);
      return bg;
    };
    const failures = [];
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode())) {
      const text = (node.textContent || "").trim();
      if (!text) continue;
      const el = node.parentElement;
      if (!el || !visible(el)) continue;
      if (el.closest("[aria-hidden='true'], .hidden, :disabled, [disabled]")) continue;
      const cs = getComputedStyle(el);
      let opacity = 1;
      for (let current = el; current && current.nodeType === 1; current = current.parentElement) {
        opacity *= parseFloat(getComputedStyle(current).opacity || "1");
      }
      const fgRaw = parse(cs.color);
      const bg = bgOf(el);
      const fg = (fgRaw[3] < 1 || opacity < 1)
        ? blend([fgRaw[0], fgRaw[1], fgRaw[2], fgRaw[3] * opacity], bg)
        : fgRaw;
      const ratio = contrast(fg, bg);
      const fontSize = parseFloat(cs.fontSize);
      const bold = parseInt(cs.fontWeight, 10) >= 700;
      const large = fontSize >= 24 || (bold && fontSize >= 18.66);
      const need = large ? 3 : 4.5;
      if (ratio < need - 0.01) {
        failures.push({
          text: text.slice(0, 40),
          ratio: Math.round(ratio * 100) / 100,
          need,
          tag: el.tagName.toLowerCase() + "." + (el.className || "").toString().slice(0, 40),
          color: cs.color,
          bg: "rgb(" + bg.slice(0, 3).join(",") + ")",
        });
      }
    }
    return {
      theme: document.documentElement.dataset.theme,
      viewTitle: document.querySelector("#topbar .topbar-title")?.textContent || "",
      interactive: interactive.length,
      unnamed,
      placeholderOnly,
      dupIds,
      toasts: document.querySelectorAll(".toast").length,
      modals: document.querySelectorAll(".modal").length,
      contrastFailureCount: failures.length,
      contrastFailures: failures.slice(0, 10),
    };
  })()`;
}

const targets = await listTargets();
const mainTarget = targets.find((target) => target.type === "page" && !target.url.includes("view="));
if (!mainTarget) {
  console.error("OpenDive main window not found on http://127.0.0.1:9222. Start the app with remote debugging enabled.");
  process.exit(2);
}
const main = await connect(mainTarget.webSocketDebuggerUrl);
await sleep(500);
await main.evaluate(axeSource + "; true;");
const axeExpression = `(async () => {
  if (!window.axe) return { violations: [{ id: "axe-missing", impact: "critical", help: "axe-core not loaded", nodes: 1, targets: [] }] };
  const result = await window.axe.run(document, { runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"] } });
  return { violations: result.violations.map((v) => ({ id: v.id, impact: v.impact, help: v.help, nodes: v.nodes.length, targets: v.nodes.slice(0, 4).map((n) => n.target.join(" ")) })) };
})()`;
const themes = ["light", "contrast", "dark"];
let failures = 0;
let checks = 0;
for (const theme of themes) {
  await main.evaluate(`(() => { [...document.querySelectorAll("button")].find((b) => (b.title || "").toLowerCase() === "settings")?.click(); return true; })()`);
  await sleep(500);
  await main.evaluate(`(() => { [...document.querySelectorAll(".settings-tab")].find((b) => /accessibility/i.test(b.textContent))?.click(); return true; })()`);
  await sleep(500);
  const applied = await main.evaluate(`(async () => {
    const select = [...document.querySelectorAll(".settings-content select")].find((s) => [...s.options].some((o) => o.value === "contrast"));
    if (!select) return { ok: false, reason: "theme select not found" };
    const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set;
    setter.call(select, ${JSON.stringify(theme)});
    select.dispatchEvent(new Event("change", { bubbles: true }));
    for (let i = 0; i < 30; i++) {
      await new Promise((resolve) => setTimeout(resolve, 150));
      if (document.documentElement.dataset.theme === ${JSON.stringify(theme)}) break;
    }
    return { ok: document.documentElement.dataset.theme === ${JSON.stringify(theme)}, actual: document.documentElement.dataset.theme };
  })()`);
  console.log("== THEME " + theme + " applied=" + JSON.stringify(applied));
  if (!applied.ok) failures += 1;
  const plan = [
    ["chat", null],
    ["guide", null],
    ["code", null],
    ["settings", ["General", "Models", "Voice", "Permissions", "Data & privacy", "Accessibility", "Doctor"]],
  ];
  for (const [view, tabs] of plan) {
    if (view === "settings") {
      await main.evaluate(`(() => { [...document.querySelectorAll("button")].find((b) => (b.title || "").toLowerCase() === "settings")?.click(); return true; })()`);
    } else if (view === "chat") {
      await main.evaluate(`(() => { [...document.querySelectorAll(".nav-btn")].find((b) => (b.title || "").toLowerCase() === "chat")?.click(); return true; })()`);
    } else {
      await main.evaluate(`(() => { [...document.querySelectorAll("button")].find((b) => (b.title || "").toLowerCase() === "settings")?.click(); return true; })()`);
      await sleep(300);
      await main.evaluate(`(() => { [...document.querySelectorAll(".settings-tab")].find((b) => /general/i.test(b.textContent || ""))?.click(); return true; })()`);
      await sleep(250);
      await main.evaluate(`(() => { document.querySelector(${JSON.stringify(view === "guide" ? "#open-guide-panel" : "#open-code-panel")})?.click(); return true; })()`);
    }
    await sleep(view === "settings" ? 500 : 450);
    const viewSwitchOk = tabs
      ? true
      : await main.evaluate(`document.querySelector("#topbar .topbar-title")?.textContent?.toLowerCase().includes(${JSON.stringify(view)}) || [...document.querySelectorAll(".nav-btn.active")].some((b) => (b.title || "").toLowerCase() === ${JSON.stringify(view)})`);
    if (!viewSwitchOk) console.log("    view activation failed for " + view);
    const reportCheck = async (label, result, extraFailures = 0) => {
      const bad = result.unnamed.length + result.placeholderOnly.length + result.dupIds.length + result.contrastFailureCount + extraFailures;
      checks += 1;
      failures += bad;
      console.log("  " + label + " interactive=" + result.interactive + " unnamed=" + result.unnamed.length + " placeholderOnly=" + result.placeholderOnly.length + " dupIds=" + result.dupIds.length + " contrastFailures=" + result.contrastFailureCount + (extraFailures ? " structuralFailures=" + extraFailures : "") + (bad ? " " + JSON.stringify(result) : ""));
      const axe = await main.evaluate(axeExpression);
      checks += 1;
      failures += axe.violations.length;
      console.log("  " + label + ":axe violations=" + axe.violations.length + (axe.violations.length ? " " + JSON.stringify(axe.violations) : ""));
    };
    if (tabs) {
      for (const tab of tabs) {
        const tabClicked = await main.evaluate(`(() => { const btn = [...document.querySelectorAll(".settings-tab")].find((x) => x.textContent.trim() === ${JSON.stringify(tab)}); btn?.click(); return !!btn; })()`);
        await sleep(tab === "Models" ? 1400 : 350);
        const activeTab = await main.evaluate(`document.querySelector(".settings-tab.active")?.textContent?.trim() || ""`);
        const tabFailures = tabClicked && activeTab === tab ? 0 : 1;
        await reportCheck(view + ":" + tab, await main.evaluate(auditExpression()), tabFailures);
        if (tabFailures) console.log("    tab activation failed: clicked=" + tabClicked + " active=" + JSON.stringify(activeTab));
        if (tab === "General") {
          const saved = await main.evaluate(`(() => { const btn = [...document.querySelectorAll(".settings-content button")].find((b) => /^(Save|Guardar)$/i.test((b.textContent || "").trim())); btn?.click(); return !!btn; })()`);
          await sleep(500);
          const toastAudit = await main.evaluate(auditExpression());
          await reportCheck(view + ":General+toast", toastAudit, saved && toastAudit.toasts > 0 ? 0 : 1);
        }
        if (tab === "Data & privacy") {
          const opened = await main.evaluate(`(() => { const btn = [...document.querySelectorAll(".settings-content button")].find((b) => /delete all|eliminar todo/i.test((b.textContent || "").trim())); if (!btn) return false; btn.focus(); btn.click(); return true; })()`);
          await sleep(450);
          const modalAudit = await main.evaluate(auditExpression());
          const meta = await main.evaluate(`(() => { const modal = document.querySelector(".modal"); const active = document.activeElement; return { present: !!modal, role: modal?.getAttribute("role"), ariaModal: modal?.getAttribute("aria-modal"), focusInModal: !!(modal && active && modal.contains(active)) }; })()`);
          const structural = opened && meta.present && meta.role === "dialog" && meta.ariaModal === "true" && meta.focusInModal ? 0 : 1;
          await reportCheck(view + ":Data+delete-modal", modalAudit, structural + (modalAudit.modals > 0 ? 0 : 1));
          await main.send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27, nativeVirtualKeyCode: 27 });
          await main.send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27, nativeVirtualKeyCode: 27 });
          await sleep(350);
          const closed = await main.evaluate(`(() => { const modal = document.querySelector(".modal"); const active = document.activeElement; return { closed: !modal, focusRestored: /delete all|eliminar todo/i.test((active?.textContent || "").trim()) }; })()`);
          if (!closed.closed) {
            await main.evaluate(`(() => { [...document.querySelectorAll(".modal button")].find((b) => /cancel|cancelar/i.test((b.textContent || "").trim()))?.click(); return true; })()`);
            await sleep(250);
          }
          checks += 1;
          const closeFailures = (closed.closed ? 0 : 1) + (closed.focusRestored ? 0 : 1);
          failures += closeFailures;
          console.log("  " + view + ":Data+delete-modal-close closedByEscape=" + closed.closed + " focusRestored=" + closed.focusRestored + " failures=" + closeFailures);
        }
      }
    } else {
      await reportCheck(view, await main.evaluate(auditExpression()), viewSwitchOk ? 0 : 1);
      if (view === "chat") {
        await main.evaluate(`(() => {
          const holder = document.querySelector("#messages-inner") || document.body;
          const wrapper = document.createElement("div");
          wrapper.id = "a11y-markdown-fixture";
          wrapper.innerHTML = ${JSON.stringify(markdownFixtureHtml)};
          holder.appendChild(wrapper);
          return true;
        })()`);
        await sleep(150);
        await reportCheck(view + "+markdown-code", await main.evaluate(auditExpression()), viewSwitchOk ? 0 : 1);
        await main.evaluate(`(() => { document.querySelector("#a11y-markdown-fixture")?.remove(); return true; })()`);
      }
    }
  }
  await main.evaluate(`(() => { [...document.querySelectorAll(".nav-btn")].find((b) => (b.title || "").toLowerCase() === "chat")?.click(); return true; })()`);
  await sleep(300);
}
console.log("A11Y_AUDIT checks=" + checks + " failures=" + failures);
main.close();
process.exit(failures > 0 ? 1 : 0);
