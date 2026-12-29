// Exercise the actual production bundle in an isolated browser. No dev server,
// native bridge, audio devices, model calls or access to the user's desktop.
import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { chromium } from "playwright";

const dist = new URL("../dist/", import.meta.url);
const origin = "https://opendive.test";
const axe = await readFile(new URL("./vendor/axe.min.js", import.meta.url), "utf8");
const browser = await chromium.launch({ executablePath: process.env.OPENDIVE_CHROMIUM || undefined });
const failures = [];
let contexts = 0;
let audits = 0;

// This function runs only in the isolated browser, never in the app bundle.
function installMock({ language, profile, guideReadiness, pending, failStop, initialVoice, shortcutTest, readyModel, noGlobalShortcuts, microphoneTest }) {
  const handlers = new Map();
  const calls = [];
  const requests = new Map(pending.map(r => [r.id, r]));
  let listener;
  let stopAttempts = 0;
  let shortcutAttempts = 0;
  let companionPauses = 0;
  let microphoneChecks = 0;
  let hold;
  let release;
  const snapshot = {
    settings: {
      execution: { language, theme: "dark", textScale: 1, reduceMotion: true, profile, onboardingDone: true, hotkey: "Alt+Space" },
      platform: { platform: "linux", backend: "fixture" },
      voice: {
        language, mode: "hands_free", speechRate: 1,
        ...(microphoneTest ? { microphone: "Saved headset" } : {}),
      },
    },
    models: readyModel ? [{
      reference: { provider: "ollama", model: "fixture" }, name: "Fixture model",
      capabilities: { text: true }, local: true, source: "discovered",
    }] : [],
    providers: readyModel ? [{
      id: "ollama", name: "Ollama", kind: "ollama", enabled: true, reachable: true, local: true, modelsCount: 1,
    }] : [],
    sessions: [], permissions: [], platform: {}, opencode: null, hex: null, guideReadiness,
    voice: { state: initialVoice, listening: initialVoice !== "idle", partial: "", lastTranscript: "" },
    pendingConfirmations: pending, emergencyActive: false, version: "test",
    hotkeySupported: !noGlobalShortcuts, hotkeyRegistered: !noGlobalShortcuts,
  };
  window.__TAURI_INTERNALS__ = {
    transformCallback(callback) {
      const id = handlers.size + 1;
      handlers.set(id, callback);
      return id;
    },
    async invoke(command, args) {
      calls.push({ command, args });
      if (command === hold) {
        hold = null;
        return new Promise(resolve => { release = resolve; });
      }
      switch (command) {
        case "plugin:event|listen":
          if (args.event === "opendive://open-settings") return 1;
          if (args.event !== "opendive://event") throw Error("Unexpected listener");
          listener = handlers.get(args.handler);
          return 1;
        case "get_snapshot": return structuredClone(snapshot);
        case "get_last_agent_cursor":
        case "get_last_agent_question": return null;
        case "answer_live_question":
        case "start_question_microphone": return;
        case "voice_devices":
          if (!microphoneTest) throw Error("Unexpected microphone check");
          switch (++microphoneChecks) {
            case 1: return { inputStatus: "none_reported", inputs: [], outputs: [] };
            case 2: return { inputStatus: "unavailable", inputs: [], outputs: [] };
            case 3: return {
              inputStatus: "detected", outputs: [],
              inputs: [{ id: "usb", name: "USB microphone", isDefault: true }],
            };
            default: throw Error("Local device bridge unavailable");
          }
        case "update_settings":
          if (microphoneTest && args.patch.voice) {
            Object.assign(snapshot.settings.voice, args.patch.voice);
            return { settings: structuredClone(snapshot.settings), hotkeyRegistered: true };
          }
          if (noGlobalShortcuts) return { settings: structuredClone(snapshot.settings), hotkeyRegistered: false };
          if (!shortcutTest) throw Error("Unexpected settings change");
          if (shortcutAttempts++ === 0) {
            return { settings: structuredClone(snapshot.settings), hotkeyRegistered: false, hotkeyError: "Fixture: system reserved shortcut" };
          }
          snapshot.settings.execution.hotkey = args.patch.execution.hotkey;
          return { settings: structuredClone(snapshot.settings), hotkeyRegistered: true, hotkeyError: null };
        case "start_guide":
          return { guide: { instruction: args.instruction, active: false, steps: [], currentStep: 0 } };
        case "toggle_overlay": return { overlayVisible: true, pinned: false };
        case "companion_resume":
        case "companion_exit": return;
        case "companion_pause":
          if (!companionPauses++) throw Error("Fixture: pause unacknowledged");
          return;
        case "dictation_start": return;
        case "hex_status": return { running: true, installed: true, detail: "Fixture Hex is reachable" };
        case "pending_confirmations": return [...requests.values()].filter(r => r.expiresAtUnixMs > Date.now());
        case "respond_confirmation":
          if (!requests.delete(args.id)) throw Error("Stale response");
          return;
        case "voice_stop":
          if (!stopAttempts++) throw Error("Simulated stop failure");
          return;
        case "status_stop":
          if (failStop) {
            failStop = false;
            throw Error("Simulated unavailable bridge");
          }
          return;
        case "status_bar_visible":
        case "expand_overlay":
        case "hide_overlay": return;
        case "list_models": return structuredClone(snapshot.models);
        case "list_providers": return structuredClone(snapshot.providers);
        case "opencode_accounts": return { integrations: [], credentials: [] };
        case "local_visual_locator_enabled": return false;
        case "configure_local_visual_locator": return true;
        case "locate_local_vision": return [];
        case "preview_command": return null;
        default:
          window.unexpectedCommand = command;
          throw Error("Unexpected mock command: " + command);
      }
    },
  };
  window.fixture = {
    calls,
    get ready() { return !!listener; },
    holdNext(command) {
      if (hold || release) throw Error("Previous mock call is pending");
      hold = command;
    },
    complete(value) {
      if (!release) throw Error("No mock call is pending");
      release(value);
      release = null;
    },
    emit(event) {
      if (event.type === "confirmation_requested") requests.set(event.request.id, event.request);
      if (event.type === "confirmation_resolved") requests.delete(event.id);
      if (event.type === "task_state_changed" && event.state === "cancelled") {
        for (const [id, r] of requests) if (r.taskId === event.taskId) requests.delete(id);
      }
      if (event.type === "emergency_stop") {
        snapshot.emergencyActive = event.active;
        if (event.active) requests.clear();
      }
      listener({ payload: { event } });
    },
  };
}

async function open(view, options = {}) {
  const { language = "es", profile = "offline", guideReadiness = "capture_available", pending = [], failStop = false, initialVoice = "idle", width = 460, shortcutTest = false, readyModel = false, noGlobalShortcuts = false, microphoneTest = false } = options;
  const page = await browser.newPage({
    offline: true, serviceWorkers: "block", permissions: [],
    viewport: view === "statusbar" ? { width, height: 52 }
      : view === "orb" ? { width: 124, height: 124 } : { width: 1080, height: 720 },
  });
  contexts++;
  page.setDefaultTimeout(4000);
  page.on("pageerror", e => failures.push(e.message));
  // Fulfil only the emitted, local bundle. Fail closed even for new asset paths.
  await page.route("**/*", async route => {
    const url = new URL(route.request().url());
    if (url.origin !== origin || !/^\/(index\.html|assets\/[\w.-]+\.(js|css))$/.test(url.pathname)) {
      failures.push("Non-fixture request: " + url.pathname);
      return route.abort();
    }
    const contentType = url.pathname.endsWith(".js") ? "text/javascript" :
      url.pathname.endsWith(".css") ? "text/css" : "text/html";
    await route.fulfill({ contentType, body: await readFile(new URL(url.pathname.slice(1), dist)) });
  });
  await page.addInitScript(installMock, { language, profile, guideReadiness, pending, failStop, initialVoice, shortcutTest, readyModel, noGlobalShortcuts, microphoneTest });
  await page.goto(origin + "/index.html?view=" + view);
  await page.waitForFunction(() => window.fixture.ready);
  return page;
}

const emit = (page, event) => page.evaluate(e => window.fixture.emit(e), event);
const calls = (page, cmd) => page.evaluate(cmd => window.fixture.calls.filter(v => v.command === cmd).map(v => v.args), cmd);
const voice = (page, type, fields = {}) => emit(page, { type: "voice", event: { type, ...fields } });
const request = (id, risk = "privileged") => ({
  id, risk, taskId: "task-" + id, sessionId: "test", category: "test", summary: "Private action " + id,
  consequences: "Only a simulated action", action: { note: "<strong>Do not render as HTML</strong>" },
  createdAtUnixMs: Date.now(), expiresAtUnixMs: Date.now() + 60_000,
});

async function close(page) {
  assert.equal(await page.evaluate(() => window.unexpectedCommand), undefined);
  assert.deepEqual(failures, []);
  await page.close();
}

// Use the same vendored rules as the native WebView audit, but only on the
// visible surfaces under test. Never load scripts from an external origin.
async function checkAccessibility(page, selector) {
  if (!await page.evaluate(() => Boolean(window.axe))) await page.addScriptTag({ content: axe });
  const control = page.locator(selector);
  assert.equal(await control.isVisible(), true, "audit requires visible content");
  const violations = await control.evaluate(async node => {
    const result = await window.axe.run(node, {
      runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"] },
    });
    return result.violations.map(rule => ({
      rule: rule.id, nodes: rule.nodes.map(n => [n.target, n.failureSummary]),
    }));
  });
  assert.deepEqual(violations, [], "accessibility violations on " + selector);
  audits++;
}

async function checkFit(page) {
  assert.equal(await page.locator(".status-pill").evaluate(el => {
    const rect = el.getBoundingClientRect();
    const controls = [...el.querySelectorAll("button")].filter(btn => btn.offsetWidth);
    return rect.left >= 0 && rect.top >= 0 && rect.right <= innerWidth && rect.bottom <= innerHeight &&
      controls.every(btn => {
        const box = btn.getBoundingClientRect();
        return box.width >= 24 && box.height >= 24 && box.left >= rect.left && box.right <= rect.right;
      });
  }), true, "capsule and controls fit the native window");
}

try {
  const page = await open("statusbar", { failStop: true });
  const label = page.getByRole("status");
  const stop = page.getByRole("button", { name: "Detener" });
  assert.equal(await page.locator(".status-pill").isVisible(), false);
  await voice(page, "state_changed", { state: "listening" });
  assert.equal(await label.textContent(), "Escuchando");
  assert.equal(await page.locator("html").getAttribute("data-motion"), "reduce");
  await voice(page, "audio_level", { rms: 0.08 });
  const meter = page.locator(".status-viz i").last();
  assert.ok(await meter.evaluate(el => Number(el.style.getPropertyValue("--h"))) > 0);
  await voice(page, "speech_started");
  await voice(page, "end_of_turn");
  assert.equal(await label.textContent(), "Transcribiendo");
  assert.equal(await meter.evaluate(el => Number(el.style.getPropertyValue("--h"))), 0);
  await voice(page, "partial_transcript", { text: "<em>hola</em>" });
  assert.equal(await page.locator(".status-detail").textContent(), "<em>hola</em>");
  assert.equal(await page.locator(".status-detail em").count(), 0);
  await voice(page, "final_transcript", { text: "hola" });
  assert.match(await label.textContent(), /^Pensando/);
  await voice(page, "speaking_started", { text: "private" });
  assert.equal(await label.textContent(), "Hablando");
  await voice(page, "speaking_finished");
  assert.equal(await label.textContent(), "Escuchando");
  await emit(page, { type: "confirmation_requested", request: request("a") });
  await voice(page, "final_transcript", { text: "sí" });
  assert.equal(await label.textContent(), "Permiso pendiente");
  assert.doesNotMatch(await page.locator(".status-pill").textContent(), /Private|hola|sí/);
  await checkFit(page);
  await checkAccessibility(page, ".status-pill");
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  assert.equal((await calls(page, "expand_overlay")).length, 1);
  assert.deepEqual(await calls(page, "respond_confirmation"), []);
  await emit(page, { type: "confirmation_resolved", id: "a" });
  await stop.focus();
  await page.keyboard.press("Escape");
  assert.equal(await label.textContent(), "No se pudo detener. Reintenta");
  await checkFit(page);
  await stop.press("Enter");
  assert.equal((await calls(page, "status_stop")).length, 2);
  assert.equal(await page.locator(".status-pill").isVisible(), false);
  assert.deepEqual((await calls(page, "status_bar_visible")).map(c => c.visible), [true, false]);
  await close(page);
  console.log("PASS voice, meter, review navigation, failed stop and keyboard retry");

  const restored = await open("statusbar", { language: "en", pending: [request("b")], width: 320 });
  assert.equal(await restored.getByRole("status").textContent(), "Permission needed");
  await checkFit(restored);
  await checkAccessibility(restored, ".status-pill");
  await emit(restored, { type: "task_state_changed", state: "cancelled", taskId: "task-b" });
  assert.equal(await restored.locator(".status-pill").isVisible(), false);
  await voice(restored, "state_changed", { state: "listening" });
  await restored.evaluate(() => window.fixture.holdNext("status_stop"));
  await restored.keyboard.press("Escape");
  await emit(restored, { type: "confirmation_requested", request: request("arrived-during-stop") });
  await restored.evaluate(() => window.fixture.complete());
  assert.equal(await restored.getByRole("status").textContent(), "Permission needed");
  await emit(restored, { type: "emergency_stop", active: true });
  await voice(restored, "state_changed", { state: "listening" });
  assert.equal(await restored.locator(".status-pill").isVisible(), false);
  await close(restored);
  console.log("PASS startup, narrow window and cancellation");

  for (const view of ["main", "overlay"]) {
    const dialogPage = await open(view);
    const toggle = dialogPage.locator(".voice-toggle");
    const strip = dialogPage.locator("#voice-strip");
    await voice(dialogPage, "state_changed", { state: "listening" });
    await voice(dialogPage, "end_of_turn");
    assert.equal(await strip.textContent(), "Transcribiendo");
    await voice(dialogPage, "final_transcript", { text: "hola" });
    assert.match(await strip.textContent(), /^Pensando/);
    await voice(dialogPage, "speaking_started");
    assert.equal(await strip.textContent(), "Hablando");
    assert.equal(await strip.locator(".voice-bars").count(), 0);
    await voice(dialogPage, "speaking_finished");
    await toggle.click();
    assert.equal(await toggle.getAttribute("aria-pressed"), "true", "failed stop must not claim silence");
    await toggle.click();
    assert.equal(await toggle.getAttribute("aria-pressed"), "false");
    assert.equal(await strip.isVisible(), false);
    await voice(dialogPage, "partial_transcript", { text: "late" });
    assert.equal(await strip.isVisible(), false);

    const draft = dialogPage.locator("textarea").first();
    await emit(dialogPage, { type: "dictation", active: true, partial: "hola" });
    await emit(dialogPage, { type: "dictation", active: false, finalText: "hola mundo" });
    assert.equal(await draft.inputValue(), "hola mundo", "a partial must not be appended twice");
    await draft.fill("borrador");
    await emit(dialogPage, { type: "dictation", active: true, partial: "privado" });
    assert.equal(await draft.inputValue(), "borrador privado");
    await checkAccessibility(dialogPage, view === "main" ? ".composer" : ".overlay-composer");
    await emit(dialogPage, { type: "emergency_stop", active: true, reason: "mock" });
    await emit(dialogPage, { type: "dictation", active: true, partial: "tarde" });
    await emit(dialogPage, { type: "dictation", active: false, finalText: "tarde" });
    await voice(dialogPage, "state_changed", { state: "listening" });
    assert.equal(await strip.isVisible(), false);
    assert.equal(await draft.inputValue(), "borrador");
    await emit(dialogPage, { type: "emergency_stop", active: false });
    await emit(dialogPage, { type: "dictation", active: true, partial: "temporal" });
    await draft.fill("edición manual");
    await emit(dialogPage, { type: "dictation", active: false });
    assert.equal(await draft.inputValue(), "edición manual");
    await emit(dialogPage, { type: "dictation", active: false, error: "stale" });
    assert.equal(await draft.inputValue(), "edición manual");
    await emit(dialogPage, { type: "dictation", active: true, partial: "personal" });
    await draft.fill("editado");
    await emit(dialogPage, { type: "dictation", active: true, partial: "otro parcial" });
    await emit(dialogPage, { type: "dictation", active: false, finalText: "texto" });
    assert.equal(await draft.inputValue(), "editado");

    // Exercise both the native completion event and the late IPC return,
    // with an emergency and a fresh capture in between.
    const mic = dialogPage.getByRole("button", { name: "Dictar con Hex" });
    const finish = dialogPage.getByRole("button", { name: "Terminar dictado de Hex" });
    await mic.click();
    await emit(dialogPage, { type: "dictation", active: true, partial: "anterior" });
    await dialogPage.evaluate(() => window.fixture.holdNext("dictation_stop"));
    await finish.click();
    assert.equal(await finish.isDisabled(), true);
    assert.equal(await dialogPage.locator(".dictation-status").textContent(), "Transcribiendo");
    await emit(dialogPage, { type: "emergency_stop", active: true, reason: "mock" });
    assert.equal(await mic.isDisabled(), true);
    assert.equal(await toggle.isDisabled(), true);
    assert.equal(await draft.inputValue(), "editado");
    await emit(dialogPage, { type: "emergency_stop", active: false });
    await mic.click();
    await emit(dialogPage, { type: "dictation", active: true, partial: "nuevo" });
    await dialogPage.evaluate(() => window.fixture.complete("antiguo"));
    assert.equal(await draft.inputValue(), "editado nuevo");
    assert.equal(await finish.getAttribute("aria-pressed"), "true");
    await emit(dialogPage, { type: "dictation", active: false, finalText: "definitivo" });
    assert.equal(await draft.inputValue(), "editado definitivo");
    console.log("PASS " + view + " delayed dictation, draft preservation and emergency stop");

    const question = dialogPage.locator("#live-question-prompt");
    await emit(dialogPage, { type: "agent_question", active: true, questionId: "q-text", question: "¿Azul o verde? <b>literal</b>" });
    await question.getByText("¿Azul o verde? <b>literal</b>", { exact: true }).waitFor();
    assert.equal(await question.locator("b").count(), 0);
    assert.deepEqual(await calls(dialogPage, "start_question_microphone"), []);
    const reply = question.getByRole("textbox", { name: "Responde a la pregunta" });
    await checkAccessibility(dialogPage, "#live-question-prompt");
    await reply.fill("Azul");
    await reply.press("Enter");
    assert.deepEqual(await calls(dialogPage, "answer_live_question"), [{ questionId: "q-text", text: "Azul" }]);
    assert.deepEqual(await calls(dialogPage, "start_question_microphone"), []);
    assert.equal(await draft.inputValue(), "editado definitivo");
    await emit(dialogPage, { type: "agent_question", active: false, questionId: "q-text" });
    await question.waitFor({ state: "hidden" });
    await emit(dialogPage, { type: "agent_question", active: true, questionId: "q-mic", question: "¿Cuál prefieres?" });
    const answerWithMic = question.getByRole("button", { name: "Usar el micrófono" });
    await answerWithMic.press("Enter");
    assert.equal(await answerWithMic.isDisabled(), true);
    assert.deepEqual(await calls(dialogPage, "start_question_microphone"), [{ questionId: "q-mic" }]);
    await emit(dialogPage, { type: "agent_question", active: true, questionId: "q-mic", question: "¿Cuál prefieres?", error: "Micrófono no disponible" });
    await question.getByText("Micrófono no disponible", { exact: true }).waitFor();
    assert.equal(await reply.isEnabled(), true);
    await emit(dialogPage, { type: "agent_question", active: false, questionId: "q-text" });
    assert.equal(await question.isVisible(), true);
    await emit(dialogPage, { type: "emergency_stop", active: true });
    await emit(dialogPage, { type: "dictation", active: true, partial: "respuesta tardía", scope: "question" });
    await question.waitFor({ state: "hidden" });
    await emit(dialogPage, { type: "emergency_stop", active: false });
    console.log("PASS " + view + " keyboard answer, explicit one-question microphone and stale-event isolation");

    const dialog = dialogPage.getByRole("dialog", { name: "Se requiere permiso" });
    const deny = dialog.getByRole("button", { name: "Denegar" });
    await draft.focus();
    await dialogPage.evaluate(() => {
      window.backgroundFocusVisits = 0;
      document.addEventListener("focusin", event => {
        if (!event.target.closest("#modal-root")) window.backgroundFocusVisits++;
      });
    });
    await emit(dialogPage, { type: "confirmation_requested", request: request("first") });
    await dialog.waitFor();
    assert.equal(await deny.evaluate(el => document.activeElement === el), true);
    await checkAccessibility(dialogPage, '[role="dialog"]');
    assert.equal(await dialog.locator(".confirm-action strong").count(), 0);
    assert.equal(await dialog.getByRole("radio", { name: "Permitir siempre" }).isDisabled(), true);
    await emit(dialogPage, { type: "confirmation_requested", request: request("next", "low") });
    await voice(dialogPage, "final_transcript", { text: "aprobar" });
    assert.equal(await dialog.locator(".confirm-summary").textContent(), "Private action first");
    assert.deepEqual(await calls(dialogPage, "respond_confirmation"), []);
    await dialogPage.evaluate(() => window.fixture.holdNext("respond_confirmation"));
    await dialogPage.keyboard.press("Escape");
    await emit(dialogPage, { type: "confirmation_resolved", id: "first" });
    await dialog.getByText("Private action next", { exact: true }).waitFor();
    assert.equal(await dialogPage.evaluate(() => window.backgroundFocusVisits), 0,
      "focus must not jump to the background between queued confirmations");
    assert.equal(await deny.evaluate(el => document.activeElement === el), true);
    await dialogPage.evaluate(() => window.fixture.complete());
    assert.equal(await deny.evaluate(el => document.activeElement === el), true,
      "late IPC for the first confirmation must not change focus or close the next");
    assert.deepEqual(await calls(dialogPage, "respond_confirmation"), [{ id: "first", approved: false, scope: null }]);
    await dialog.getByRole("radio", { name: "Permitir en esta sesión" }).check();
    assert.equal(await dialog.getByRole("button", { name: "Permitir en esta sesión" }).isVisible(), true);
    await emit(dialogPage, { type: "task_state_changed", state: "cancelled", taskId: "task-next" });
    await dialog.waitFor({ state: "detached" });
    await draft.evaluate(el => {
      if (document.activeElement !== el) throw Error("focus did not return to the original composer");
    });
    assert.equal((await calls(dialogPage, "respond_confirmation")).length, 1);
    await emit(dialogPage, { type: "confirmation_requested", request: { ...request("old"), expiresAtUnixMs: 1 } });
    assert.equal(await dialog.count(), 0, "expired requests must not be actionable");
    await emit(dialogPage, { type: "confirmation_requested", request: request("single") });
    await dialog.getByRole("button", { name: "Permitir una vez" }).press("Enter");
    assert.deepEqual((await calls(dialogPage, "respond_confirmation")).at(-1),
      { id: "single", approved: true, scope: "once" });
    await dialog.waitFor({ state: "detached" });
    await emit(dialogPage, { type: "agent_question", active: true, questionId: "q-focus", question: "Foco provisional" });
    const temporaryOpener = question.getByRole("textbox", { name: "Responde a la pregunta" });
    await temporaryOpener.focus();
    await emit(dialogPage, { type: "confirmation_requested", request: request("focus-fallback") });
    await dialog.waitFor();
    await emit(dialogPage, { type: "agent_question", active: false, questionId: "q-focus" });
    await temporaryOpener.waitFor({ state: "detached" });
    // Avoid the separate double-Escape emergency shortcut in this fixture.
    await deny.press("Enter");
    await dialog.waitFor({ state: "detached" });
    await draft.evaluate(el => {
      if (document.activeElement !== el) throw Error("focus did not fall back when the opener disappeared");
    });
    assert.deepEqual((await calls(dialogPage, "respond_confirmation")).at(-1),
      { id: "focus-fallback", approved: false, scope: null });
    await close(dialogPage);
    console.log("PASS " + view + " deny-by-default, queued requests, visible scope and stale prompt cleanup");
  }
  const settingsPage = await open("main", { language: "en" });
  await settingsPage.getByRole("button", { name: "Settings", exact: true }).click();
  await settingsPage.getByRole("tab", { name: "Data & privacy", exact: true }).click();
  const deleteData = settingsPage.getByRole("button", { name: "Delete all local data", exact: true });
  await deleteData.press("Enter");
  const generic = settingsPage.getByRole("dialog");
  await generic.waitFor();
  await settingsPage.waitForFunction(() => document.activeElement?.textContent === "Cancel");
  await settingsPage.keyboard.press("Shift+Tab");
  assert.equal(await generic.evaluate(el => el.contains(document.activeElement)), true);
  await settingsPage.keyboard.press("Escape");
  await generic.waitFor({ state: "detached" });
  assert.equal(await deleteData.evaluate(el => document.activeElement === el), true);
  assert.deepEqual(await calls(settingsPage, "delete_all_data"), [], "No destructive action in the generic modal");
  await close(settingsPage);
  console.log("PASS a generic modal still traps focus and restores its opening button");

  const shortcuts = await open("main", { language: "en", shortcutTest: true });
  const button = shortcuts.getByRole("button", { name: "Open overlay (Alt+Space)", exact: true });
  await button.waitFor();
  await shortcuts.getByRole("button", { name: "Settings", exact: true }).click();
  const field = shortcuts.getByLabel("Overlay shortcut", { exact: true });
  await field.fill("Ctrl+Shift+Space");
  await shortcuts.getByRole("button", { name: "Save", exact: true }).press("Enter");
  await shortcuts.getByText("Could not set the overlay shortcut. Fixture: system reserved shortcut", { exact: true }).waitFor();
  assert.equal(await button.isVisible(), true);
  assert.equal(await shortcuts.getByText("Saved", { exact: true }).count(), 0);
  assert.equal(await field.inputValue(), "Ctrl+Shift+Space");
  await shortcuts.getByRole("button", { name: "Save", exact: true }).press("Enter");
  const updated = shortcuts.getByRole("button", { name: "Open overlay (Ctrl+Shift+Space)", exact: true });
  await updated.click();
  assert.equal((await calls(shortcuts, "toggle_overlay")).length, 1);
  await close(shortcuts);
  console.log("PASS reserved shortcut keeps the current binding; replacement label and manual overlay work");

  for (const language of ["en", "es"]) {
    const page = await open("main", { language, noGlobalShortcuts: true });
    const english = language === "en";
    const buttonNamed = name => page.getByRole("button", { name, exact: true });
    await buttonNamed(english ? "Open overlay" : "Abrir overlay").press("Enter");
    assert.equal((await calls(page, "toggle_overlay")).length, 1);
    assert.doesNotMatch(await page.locator("body").innerText(), /Alt\+Space/);
    await buttonNamed(english ? "Settings" : "Ajustes").click();
    await page.locator("#shortcut-unavailable").waitFor();
    await checkAccessibility(page, "#shortcut-unavailable");
    assert.match(await page.locator("#shortcut-unavailable").innerText(), english ? /Overlay button/ : /botón del overlay/);
    assert.doesNotMatch(await page.locator("body").innerText(), /Alt\+Space/);
    await buttonNamed(english ? "Save" : "Guardar").press("Enter");
    await page.getByText(english ? "Saved" : "Guardado", { exact: true }).waitFor();
    const [change] = await calls(page, "update_settings");
    assert.equal("hotkey" in change.patch.execution, false, "preserve the shortcut for the next X11 session");
    await close(page);
  }
  console.log("PASS EN/ES manual overlay and settings without a global shortcut provider");

  const audio = await open("main", { language: "en", microphoneTest: true });
  await audio.getByRole("button", { name: "Settings", exact: true }).click();
  await audio.getByRole("tab", { name: "Voice", exact: true }).click();
  const status = audio.locator("#mic-probe-status");
  const checkMic = audio.getByRole("button", { name: "Check microphones", exact: true });
  const selected = audio.getByLabel("Microphone", { exact: true });
  const spoken = audio.getByLabel("Spoken language", { exact: true });
  assert.equal((await calls(audio, "voice_devices")).length, 0, "Opening Settings does not probe audio");
  assert.match(await status.innerText(), /not been checked/);
  assert.equal(await selected.inputValue(), "Saved headset");
  await spoken.fill("en-GB");
  await checkMic.press("Enter");
  await audio.getByText(/system reported no microphone inputs/).waitFor();
  await checkMic.press("Enter");
  await audio.getByText(/Could not check microphone inputs/).waitFor();
  await checkAccessibility(audio, "#settings-content");
  assert.equal(await selected.inputValue(), "Saved headset");
  assert.equal(await spoken.inputValue(), "en-GB", "A probe must not replace the settings form");
  await checkMic.press("Enter");
  await audio.getByText(/Recording has not been tested/).waitFor();
  await selected.selectOption("USB microphone");
  await checkMic.press("Enter");
  await audio.getByText(/Could not check microphone inputs/).waitFor();
  assert.equal(await selected.inputValue(), "USB microphone");
  assert.equal(await audio.evaluate(() => document.activeElement?.textContent?.trim()), "Check microphones");
  assert.equal((await calls(audio, "voice_devices")).length, 4);
  for (const command of ["voice_start", "voice_push", "dictation_start", "start_question_microphone"]) {
    assert.deepEqual(await calls(audio, command), [], "A device probe must not start capture");
  }
  await audio.getByRole("button", { name: "Save", exact: true }).press("Enter");
  await audio.getByText("Saved", { exact: true }).waitFor();
  assert.equal((await calls(audio, "update_settings"))[0].patch.voice.microphone, "USB microphone");
  await close(audio);
  console.log("PASS microphone check distinguishes empty and failed detection, preserves settings and never starts audio");

  const firstRun = await open("main");
  const setupModel = firstRun.getByRole("button", { name: "Configurar un modelo", exact: true });
  await setupModel.waitFor();
  await checkAccessibility(firstRun, "#model-setup");
  assert.deepEqual(await calls(firstRun, "list_models"), [], "Offline bootstrap must not discover models");
  assert.deepEqual(await calls(firstRun, "hex_status"), []);
  assert.deepEqual(await calls(firstRun, "opencode_status"), []);
  assert.deepEqual(await calls(firstRun, "voice_start"), []);
  await setupModel.press("Enter");
  await firstRun.getByRole("tab", { name: "Modelos", selected: true }).waitFor();
  assert.deepEqual(await calls(firstRun, "list_models"), [], "Opening Settings does not discover models");
  assert.deepEqual(await calls(firstRun, "test_provider"), []);
  assert.deepEqual(await calls(firstRun, "opencode_accounts"), []);
  await firstRun.getByRole("button", { name: "Descubrir modelos", exact: true }).first().press("Enter");
  await firstRun.waitForFunction(() => window.fixture.calls.filter(call => call.command === "get_snapshot").length >= 2);
  assert.deepEqual(await calls(firstRun, "list_models"), [{ refresh: true }]);
  await firstRun.locator("#opencode-accounts-host").getByRole("button", { name: "Actualizar", exact: true }).press("Enter");
  await firstRun.waitForFunction(() => window.fixture.calls.some(call => call.command === "opencode_accounts"));
  assert.equal((await calls(firstRun, "opencode_accounts")).length, 1);
  await firstRun.getByRole("tab", { name: "Voz", exact: true }).click();
  await firstRun.getByText("Actualizar consulta el servicio local de Hex. No graba audio.").waitFor();
  assert.deepEqual(await calls(firstRun, "hex_status"), []);
  await firstRun.getByRole("button", { name: "Actualizar", exact: true }).press("Enter");
  await firstRun.getByText("Fixture Hex is reachable").waitFor();
  assert.equal((await calls(firstRun, "hex_status")).length, 1);
  assert.deepEqual(await calls(firstRun, "dictation_start"), []);
  await close(firstRun);
  const knownModel = await open("main", { language: "en", readyModel: true });
  await knownModel.locator(".composer-model").waitFor();
  assert.equal(await knownModel.getByRole("button", { name: "Set up a model" }).count(), 0);
  assert.match(await knownModel.locator(".composer-model").inputValue(), /ollama\/fixture/);
  assert.deepEqual(await calls(knownModel, "list_models"), []);
  await close(knownModel);
  const free = await open("main", { profile: "free" });
  await free.waitForFunction(() => window.fixture.calls.some(call => call.command === "list_providers"));
  assert.deepEqual(await calls(free, "list_models"), [{ refresh: true }]);
  await close(free);
  console.log("PASS Offline startup makes no discovery or audio calls, cached models work and service checks are explicit");

  for (const [guideReadiness, language, hint, canStart] of [
    ["unavailable", "en", /Neither screen capture nor accessible window controls/, false],
    ["unavailable", "es", /ni captura de pantalla ni controles accesibles/, false],
    ["accessible_only", "en", /Guide may use accessible window controls instead/, true],
    ["limited_capture", "es", /La captura de pantalla tiene limitaciones/, true],
    ["capture_available", "en", null, true],
  ]) {
    const page = await open("main", { guideReadiness, language });
    const english = language === "en";
    await page.getByRole("button", { name: english ? "Settings" : "Ajustes", exact: true }).click();
    await page.locator("#open-guide-panel").press("Enter");
    const start = page.getByRole("button", { name: english ? "Show me" : "Enséñame", exact: true });
    const panel = page.getByRole("heading", { name: english ? "Guide Mode" : "Modo Guía", exact: true });
    await panel.waitFor();
    const notice = page.locator("#guide-readiness");
    if (hint) {
      await notice.waitFor();
      assert.match(await notice.innerText(), hint);
      if (guideReadiness === "unavailable") await checkAccessibility(page, "#guide-readiness");
    } else assert.equal(await notice.count(), 0);
    const instruction = page.locator("#guide-instruction");
    assert.equal(await instruction.isEnabled(), canStart);
    assert.equal(await start.isEnabled(), canStart);
    const noSideEffects = async () => {
      for (const command of ["capture_preview", "pending_confirmations", "start_live", "voice_start"]) {
        assert.deepEqual(await calls(page, command), [], "Opening Guide must not invoke " + command);
      }
    };
    await noSideEffects();
    assert.deepEqual(await calls(page, "start_guide"), []);
    if (canStart) {
      await instruction.fill("How do I save this document?");
      await instruction.press("Enter");
      assert.deepEqual(await calls(page, "start_guide"), [{ instruction: "How do I save this document?" }]);
      await noSideEffects();
    }
    await close(page);
  }
  console.log("PASS Guide capability warnings are passive, in EN/ES; unavailable Guide never starts");

  const hud = await open("livehud", { language: "en" });
  await emit(hud, { type: "task_created", task: { id: "task-hud" } });
  await emit(hud, { type: "agent_cursor", active: true, taskId: "task-hud", pacingMs: 0, kind: "click", label: "Click", x: 500, y: 300, toX: null, toY: null, actionId: "act-hud-1" });
  const hudCursor = hud.locator(".hud-cursor.visible");
  await hudCursor.waitFor();
  const cursorBox = await hudCursor.boundingBox();
  assert.ok(cursorBox && Math.abs(cursorBox.x - 495.7) < 12 && Math.abs(cursorBox.y - 297.3) < 12, "agent cursor appears at the action target");
  const hudCaption = hud.locator(".hud-caption.visible");
  await hudCaption.waitFor();
  assert.match(await hudCaption.innerText(), /click/i);
  const captionBox = await hudCaption.boundingBox();
  assert.ok(captionBox && captionBox.x > 500 && captionBox.x < 1000 && captionBox.y > 300 && captionBox.y < 700, "action caption is a bubble beside the agent cursor");
  await emit(hud, { type: "agent_cursor", active: true, taskId: "task-hud", pacingMs: 0, kind: "click", label: "Click", x: 760, y: 460, toX: null, toY: null, actionId: "act-hud-2" });
  await hud.waitForFunction(() => (document.querySelector(".hud-cursor")?.style.transform || "").includes("755.7"));
  const movedBox = await hudCursor.boundingBox();
  assert.ok(movedBox && movedBox.x > 740 && movedBox.y > 440, "agent cursor moves to the next action target");
  await hud.waitForFunction(() => Number.parseFloat(document.querySelector(".hud-caption")?.style.left || "0") > 760);
  const movedCaption = await hudCaption.boundingBox();
  assert.ok(movedCaption && movedCaption.x > 760 && movedCaption.y > 460, "caption follows the cursor");
  await emit(hud, { type: "agent_question", active: true, questionId: "q-hud", question: "Which label?", x: 120, y: 120 });
  await hud.getByText("Waiting for your answer", { exact: true }).waitFor();
  assert.equal(await hud.getByText("Listening…", { exact: true }).count(), 0);
  assert.deepEqual(await calls(hud, "start_question_microphone"), []);
  await emit(hud, { type: "dictation", active: true, scope: "question", partial: "" });
  await hud.getByText("Listening…", { exact: true }).waitFor();
  await close(hud);
  console.log("PASS floating question does not say Listening before the capture starts");
  const orbMode = await open("orb", { language: "en" });
  const orb = orbMode.locator("#orb");
  await orb.waitFor();
  assert.equal(await orb.getAttribute("aria-pressed"), "false");
  assert.deepEqual(await calls(orbMode, "companion_resume"), []);
  await checkAccessibility(orbMode, "#app");
  await orb.press("Space");
  await orbMode.waitForFunction(() => document.getElementById("orb").getAttribute("aria-pressed") === "true");
  await orb.press("Space");
  await orbMode.getByText(/Could not confirm pause/).waitFor();
  assert.equal(await orb.getAttribute("aria-pressed"), "true");
  await orb.press("Space");
  await orbMode.waitForFunction(() => document.getElementById("orb").getAttribute("aria-pressed") === "false");
  await orbMode.evaluate(() => window.fixture.holdNext("companion_resume"));
  await orb.press("Space");
  await orbMode.waitForFunction(() => window.fixture.calls.filter(call => call.command === "companion_resume").length === 2);
  await emit(orbMode, { type: "emergency_stop", active: true });
  await orbMode.evaluate(() => window.fixture.complete());
  await emit(orbMode, { type: "emergency_stop", active: false });
  await voice(orbMode, "state_changed", { state: "listening" });
  assert.equal(await orb.getAttribute("aria-pressed"), "false");
  await orb.press("Escape");
  assert.equal((await calls(orbMode, "companion_exit")).length, 1);
  assert.equal((await calls(orbMode, "companion_resume")).length, 2);
  await close(orbMode);
  console.log("PASS orb opens without starting audio, preserves failed pause, discards late Start and exits by Escape");
  console.log("PASS " + audits + " focused axe checks for the capsule, composers, permission dialogs and orb");
  console.log("PASS " + contexts + " isolated browser contexts; no native actions or network requests");
} catch (error) {
  if (failures.length) console.error(failures);
  throw error;
} finally {
  await browser.close();
}
