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
    ["live", null],
    ["guide", null],
    ["code", null],
    ["settings", ["General", "Models", "Voice", "Permissions", "Data", "Accessibility", "Doctor"]],
  ];
  for (const [view, tabs] of plan) {
    if (view === "settings") {
      await main.evaluate(`(() => { [...document.querySelectorAll("button")].find((b) => (b.title || "").toLowerCase() === "settings")?.click(); return true; })()`);
    } else {
      await main.evaluate(`(() => { [...document.querySelectorAll(".nav-btn")].find((b) => (b.title || "").toLowerCase() === ${JSON.stringify(view)})?.click(); return true; })()`);
    }
    await sleep(450);
    if (tabs) {
      for (const tab of tabs) {
        await main.evaluate(`(() => { [...document.querySelectorAll(".settings-tab")].find((x) => x.textContent.trim() === ${JSON.stringify(tab)})?.click(); return true; })()`);
        await sleep(tab === "Models" ? 1400 : 350);
        const result = await main.evaluate(auditExpression());
        const bad = result.unnamed.length + result.placeholderOnly.length + result.dupIds.length + result.contrastFailureCount;
        checks += 1;
        failures += bad;
        console.log("  " + view + ":" + tab + " interactive=" + result.interactive + " unnamed=" + result.unnamed.length + " placeholderOnly=" + result.placeholderOnly.length + " dupIds=" + result.dupIds.length + " contrastFailures=" + result.contrastFailureCount + (bad ? " " + JSON.stringify(result) : ""));
      }
    } else {
      const result = await main.evaluate(auditExpression());
      const bad = result.unnamed.length + result.placeholderOnly.length + result.dupIds.length + result.contrastFailureCount;
      checks += 1;
      failures += bad;
      console.log("  " + view + " interactive=" + result.interactive + " unnamed=" + result.unnamed.length + " placeholderOnly=" + result.placeholderOnly.length + " dupIds=" + result.dupIds.length + " contrastFailures=" + result.contrastFailureCount + (bad ? " " + JSON.stringify(result) : ""));
    }
  }
  await main.evaluate(`(() => { [...document.querySelectorAll(".nav-btn")].find((b) => (b.title || "").toLowerCase() === "chat")?.click(); return true; })()`);
  await sleep(300);
}
console.log("A11Y_AUDIT checks=" + checks + " failures=" + failures);
main.close();
process.exit(failures > 0 ? 1 : 0);
