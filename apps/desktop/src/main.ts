import { getCurrentWindow } from "@tauri-apps/api/window";
import { nearBottom, streamPainter } from "./streamPaint";
import "./styles.css";
import pointerUrl from "./agent-pointer.svg";
import { api, isTauri, onEvent } from "./bridge";
import { escapeHtml, renderMarkdown } from "./markdown";
import { getLang, riskLabel, setLang, stateLabel, t } from "./i18n";
import { localVisionMarker } from "./localVisionCore";
import { suggestAutomaticModel } from "./modelChoice";
import {
  ANNOTATION_LIFETIME_MS, annotationColor, annotationVisibleOnMonitor,
  captionPosition, clampQuestionPosition, cursorTransforms, deriveOrbState, deriveStatus,
  initialStatusTracker, isDoubleEscape, isOnMonitor, isOrbVoiceActive,
  isSendEnter, mergeDictation, monitorCssSize, normalizeHudKind, normalizeMicLevel,
  orbPrimaryAction, questionStatusFromDictation, reduceStatusEvent,
  resolveQuestionAnchor, resultMatchesAction, shouldHandleCursorEvent, statusFromSnapshot,
  statusFromVoice, toLocalPoint,
} from "./liveHudCore";
import type { HudAnnotation } from "./liveHudCore";
import type * as T from "./types";

// ---------------------------------------------------------------------------
// Tiny DOM helper
// ---------------------------------------------------------------------------
type Child = Node | string | number | null | undefined | false;
function h(tag: string, attrs: Record<string, unknown> = {}, ...children: Child[]): any {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs)) {
    if (value === undefined || value === null || value === false) continue;
    if (key === "class") node.className = String(value);
    else if (key === "html") node.innerHTML = String(value);
    else if (key === "text") node.textContent = String(value);
    else if (key.startsWith("on") && typeof value === "function") {
      node.addEventListener(key.slice(2).toLowerCase(), value as EventListener);
    } else if (key === "value") (node as HTMLInputElement).value = String(value);
    else if (key === "checked") (node as HTMLInputElement).checked = Boolean(value);
    else if (key === "disabled") (node as HTMLButtonElement).disabled = Boolean(value);
    else if (key === "selected") (node as HTMLOptionElement).selected = Boolean(value);
    else node.setAttribute(key, String(value));
  }
  for (const child of children) {
    if (child === null || child === undefined || child === false) continue;
    node.append(typeof child === "number" ? document.createTextNode(String(child)) : typeof child === "string" ? document.createTextNode(child) : child);
  }
  return node;
}
const $ = <E extends Element = HTMLElement>(sel: string, root: ParentNode = document) => root.querySelector(sel) as E | null;

// Minimal line icons (16px, 1.75 stroke) used across the interface.
const ICONS: Record<string, string> = {
  arrow: '<path d="M5 12h14M13 6l6 6-6 6"/>',
  chat: '<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"/>',
  live: '<circle cx="12" cy="12" r="9"/><circle cx="12" cy="12" r="2.4" fill="currentColor" stroke="none"/>',
  guide: '<path d="M12 2v4M12 18v4M2 12h4M18 12h4"/><circle cx="12" cy="12" r="5"/>',
  code: '<path d="m8 6-6 6 6 6M16 6l6 6-6 6"/>',
  settings: '<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .34 1.87l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.7 1.7 0 0 0-1.87-.34 1.7 1.7 0 0 0-1 1.55V21a2 2 0 1 1-4 0v-.09a1.7 1.7 0 0 0-1-1.55 1.7 1.7 0 0 0-1.87.34l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06A1.7 1.7 0 0 0 4.6 15a1.7 1.7 0 0 0-1.55-1H3a2 2 0 1 1 0-4h.09a1.7 1.7 0 0 0 1.55-1 1.7 1.7 0 0 0-.34-1.87l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06A1.7 1.7 0 0 0 9 4.6a1.7 1.7 0 0 0 1-1.55V3a2 2 0 1 1 4 0v.09a1.7 1.7 0 0 0 1 1.55 1.7 1.7 0 0 0 1.87-.34l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06A1.7 1.7 0 0 0 19.4 9c.14.6.66 1.02 1.27 1H21a2 2 0 1 1 0 4h-.09a1.7 1.7 0 0 0-1.55 1z"/>',
  plus: '<path d="M12 5v14M5 12h14"/>',
  search: '<circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/>',
  mic: '<rect x="9" y="2" width="6" height="12" rx="3"/><path d="M5 10a7 7 0 0 0 14 0M12 17v4M8 21h8"/>',
  attach: '<path d="M21.4 11.05 12.25 20.2a5 5 0 0 1-7.07-7.07l9.2-9.2a3.5 3.5 0 0 1 4.95 4.95l-9.2 9.2a2 2 0 0 1-2.83-2.83l8.5-8.5"/>',
  send: '<path d="M12 19V5M5 12l7-7 7 7"/>',
  stop: '<rect x="6" y="6" width="12" height="12" rx="2" fill="currentColor" stroke="none"/>',
  pin: '<path d="M12 17v5M9 10.8V4h6v6.8l2 2.2H7z"/>',
  expand: '<path d="M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7"/>',
  close: '<path d="M18 6 6 18M6 6l12 12"/>',
  check: '<path d="M20 6 9 17l-5-5"/>',
  window: '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 9h18"/>',
  folder: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
  book: '<path d="M4 19.5A2.5 2.5 0 0 1 6.5 17H20V3H6.5A2.5 2.5 0 0 0 4 5.5z"/>',
  refresh: '<path d="M21 12a9 9 0 1 1-2.6-6.4M21 3v6h-6"/>',
  listen: '<path d="M4 10v4M8 7v10M12 4v16M16 7v10M20 10v4"/>',
};
function icon(name: string, cls = "icon"): HTMLElement {
  const span = document.createElement("span");
  span.style.display = "inline-flex";
  span.innerHTML = `<svg class="${cls}" viewBox="0 0 24 24" aria-hidden="true">${ICONS[name] ?? ""}</svg>`;
  return span;
}
function brandMarkSvg(cls = "brand-mark"): HTMLElement {
  // The old square OpenDive mark is retired; the pointer-cursor mark is used
  // everywhere (sidebar, welcome screen, overlay, status pill and orb).
  return cursorMarkSvg(cls.includes("cursor-mark") ? cls : `${cls} cursor-mark`);
}
function cursorMarkSvg(cls = "brand-mark cursor-mark"): HTMLElement {
  const span = document.createElement("span");
  span.className = cls;
  span.append(h("img", { src: pointerUrl, alt: "", draggable: "false" }));
  return span;
}

function iconButton(label: string, glyph: string, onClick: () => void, extra: Record<string, unknown> = {}): HTMLButtonElement {
  return h("button", { class: "btn btn-ghost btn-icon", title: label, "aria-label": label, onclick: onClick, ...extra }, glyph) as HTMLButtonElement;
}

// ---------------------------------------------------------------------------
// App state
// ---------------------------------------------------------------------------
type ViewName = "chat" | "live" | "guide" | "code" | "settings";

const params = new URLSearchParams(location.search);
const WINDOW_VIEW = params.get("view") ?? "main";
const GUIDE_MONITOR = {
  id: Number(params.get("monitor") ?? "-1"),
  x: Number(params.get("mx") ?? "0"),
  y: Number(params.get("my") ?? "0"),
  width: Number(params.get("mw") ?? "1920"),
  height: Number(params.get("mh") ?? "1080"),
  scale: Number(params.get("scale") ?? "1"),
};
// Live HUD windows: whether this overlay covers the primary monitor.
const HUD_PRIMARY = params.get("primary") === "1";

interface StreamDeltaState { messageId: string; sessionId: string; text: string; }
interface LiveLogEntry { id: string; kind: "state" | "proposed" | "result" | "info"; text: string; ok?: boolean; risk?: string; time: number; }
interface CodeEntry { id: string; role: string; text: string; }
interface DictationState { active: boolean; baseText: string; partial: string; busy: boolean; phase: "idle" | "starting" | "listening" | "stopping"; }
interface ComposerCtl { get: () => string; set: (v: string) => void; focus: () => void; update: () => void; }
interface LiveQuestion {
  id: string;
  text: string;
  draft: string;
  microphone: "ready" | "requested" | "listening" | "finished";
  submitting: boolean;
  error: string;
}

const state = {
  snapshot: null as T.AppSnapshot | null,
  models: [] as T.ModelInfo[],
  opencodeAccounts: null as T.OpenCodeAccounts | null,
  opencodeAccountsError: null as string | null,
  sessions: [] as T.SessionSummary[],
  search: "",
  view: "chat" as ViewName,
  settingsTab: "general",
  confirmation: null as T.ConfirmationRequest | null,
  liveQuestion: null as LiveQuestion | null,
  streaming: null as StreamDeltaState | null,
  pendingAttachments: [] as T.Attachment[],
  dictation: { active: false, baseText: "", partial: "", busy: false, phase: "idle" } as DictationState,
  composerCtl: null as ComposerCtl | null,
  tasks: {} as Record<string, T.TaskInfo>,
  liveLog: [] as LiveLogEntry[],
  liveSessionId: null as string | null,
  livePreview: null as T.PreviewResult | null,
  guide: null as T.GuideSession | null,
  guideMonitorId: GUIDE_MONITOR.id,
  doctor: null as T.DoctorReport | null,
  devices: null as T.VoiceDevices | null,
  code: {
    status: null as T.OpenCodeStatus | null,
    sessions: [] as T.OpenCodeSession[],
    activeSessionId: null as string | null,
    agents: [] as T.OpenCodeAgent[],
    models: [] as T.OpenCodeModel[],
    entries: [] as CodeEntry[],
    providerId: "",
    modelId: "",
    agent: "",
  },
  overlay: {
    sessionId: null as string | null,
    messages: [] as T.ChatMessage[],
    pinned: false,
    streaming: null as StreamDeltaState | null,
  },
};

const paintChat = streamPainter(() => state.streaming, ".messages", "data-msg-id", ".msg-body");
const paintOverlay = streamPainter(() => state.overlay.streaming, "#overlay-messages", "data-overlay-id", ".markdown");

function applyAppearance(): void {
  const exec = state.snapshot?.settings.execution;
  if (!exec) return;
  document.documentElement.dataset.theme = exec.theme === "system"
    ? (window.matchMedia?.("(prefers-color-scheme: light)").matches ? "light" : "dark")
    : exec.theme;
  document.documentElement.dataset.motion = exec.reduceMotion ? "reduce" : "full";
  document.documentElement.style.setProperty("--scale", String(exec.textScale || 1));
  setLang(exec.language === "es" ? "es" : "en");
}

function toast(message: string, kind: "info" | "ok" | "error" = "info"): void {
  const stack = $("#toast-stack");
  if (!stack) return;
  const item = h("div", { class: `toast ${kind}`, role: "status" }, message);
  stack.append(item);
  setTimeout(() => item.remove(), 5000);
}

function friendlyError(raw: string): string {
  const text = raw.trim();
  const lower = text.toLowerCase();
  if (lower.includes("provider 'opencode' is disabled") || lower.includes("provider \"opencode\" is disabled")) {
    return getLang() === "es"
      ? "OpenCode está desactivado. Ve a Ajustes → Modelos, marca «OpenCode habilitado» y pulsa Guardar (o reconecta el servicio local de OpenCode)."
      : "OpenCode is disabled. Go to Settings → Models, enable OpenCode and click Save (or reconnect the local OpenCode service).";
  }
  if (lower.includes("opencode") && (lower.includes("network error") || lower.includes("error sending request"))) {
    return getLang() === "es"
      ? "No se pudo conectar con el servicio local de OpenCode. Comprueba que OpenCode esté en marcha (Ajustes → Modelos → Probar) o reconéctalo en Ajustes → Modelos."
      : "Could not reach the local OpenCode service. Check that OpenCode is running (Settings → Models → Test) or reconnect it in Settings → Models.";
  }
  if (lower.includes("no reachable tool-capable model")) {
    return getLang() === "es"
      ? "No hay ningún modelo con herramientas disponible para ejecutar acciones. Revisa Ajustes → Modelos y vincula OpenCode Go o inicia un modelo local."
      : "No tool-capable model is available to run desktop actions. Check Settings → Models and link OpenCode Go or start a local model.";
  }
  return text;
}
function errorMessage(err: unknown): string {
  if (err === "backend-unavailable") return t("backendUnavailable");
  if (typeof err === "string") return friendlyError(err);
  if (err instanceof Error) return friendlyError(err.message);
  try { return friendlyError(JSON.stringify(err)); } catch { return friendlyError(String(err)); }
}

function formatTime(ms: number): string {
  const d = new Date(ms);
  return d.toLocaleString(getLang() === "es" ? "es-ES" : "en-US", { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
}

function shortModel(ref?: T.ModelRef | null): string {
  return ref ? `${ref.provider}/${ref.model}` : "";
}

function modelOptions(select: HTMLSelectElement, selected: string | null, allowNone = true): void {
  select.innerHTML = "";
  if (allowNone) select.append(h("option", { value: "" }, t("model") + "…"));
  const groups = new Map<string, HTMLOptGroupElement>();
  for (const m of state.models) {
    const provider = m.reference.provider;
    let group = groups.get(provider);
    if (!group) {
      group = document.createElement("optgroup");
      group.label = provider;
      groups.set(provider, group);
      select.append(group);
    }
    const tags: string[] = [];
    if (m.local) tags.push(t("localTag"));
    if (m.free) tags.push(t("freeTag"));
    if (m.capabilities.vision) tags.push("vision");
    if (m.capabilities.tool_calling) tags.push("tools");
    const opt = h("option", { value: `${m.reference.provider}/${m.reference.model}` }, `${m.name}${tags.length ? ` [${tags.join(", ")}]` : ""}`);
    if (`${m.reference.provider}/${m.reference.model}` === selected) opt.selected = true;
    group.append(opt);
  }
  if (selected && !Array.from(select.querySelectorAll("option")).some((o) => (o as HTMLOptionElement).value === selected)) {
    select.append(h("option", { value: selected, selected: true }, selected));
  }
}

// ---------------------------------------------------------------------------
// Bootstrap
// ---------------------------------------------------------------------------
async function snapshotWithRetry(): Promise<T.AppSnapshot> {
  let lastError: unknown = null;
  for (let attempt = 0; attempt < 40; attempt++) {
    try {
      return await api.snapshot();
    } catch (err) {
      lastError = err;
      const message = errorMessage(err);
      if (!message.includes("state not managed") && !message.includes("not managed")) break;
      await new Promise((resolve) => setTimeout(resolve, 150));
    }
  }
  throw lastError ?? new Error("snapshot unavailable");
}

async function bootstrap(): Promise<void> {
  if (!isTauri()) {
    const root = $("#app")!;
    root.replaceChildren(h("div", { class: "center-note" }, h("h2", {}, t("appName")), h("p", {}, t("backendUnavailable"))));
    return;
  }
  if (WINDOW_VIEW === "overlay") { await initOverlay(); return; }
  if (WINDOW_VIEW === "guide") { await initGuideOverlay(); return; }
  if (WINDOW_VIEW === "livehud") { await initLiveHud(); return; }
  if (WINDOW_VIEW === "statusbar") { await initStatusBar(); return; }
  if (WINDOW_VIEW === "orb") { await initOrb(); return; }
  if (WINDOW_VIEW === "consent") { await initConsent(); return; }
  try {
    const snapshot = await snapshotWithRetry();
    state.snapshot = snapshot;
    state.models = snapshot.models;
    state.sessions = snapshot.sessions;
    state.guide = snapshot.guide ?? null;
    state.code.status = snapshot.opencode ?? null;
    applyAppearance();
    await buildShell();
    await onEvent(handleEvent);
    void restoreLiveQuestion();
    if (snapshot.session) {
      state.view = "chat";
    }
    renderView();
    renderSidebar();
    renderTopbar();
    await api.onOpenSettings(() => switchView("settings"));
    // Populate liveLog with any already-active task.
    const pending = snapshot.pendingConfirmations ?? [];
    if (pending.length) openConfirmation(pending[0]);
    // Offline startup uses cached models. Discovery is explicit there,
    // from Settings → Models.
    if (snapshot.settings.execution.profile !== "offline") {
      void api.listModels(true).then(async (models) => {
        const providers = await api.listProviders();
        state.models = models;
        if (state.snapshot) state.snapshot.providers = providers;
        const sel = document.querySelector(".composer-model") as HTMLSelectElement | null;
        if (sel) modelOptions(sel, sel.value || state.snapshot?.settings.execution.defaultModel || preferredModelRef());
        const label = document.querySelector(".sidebar-foot .status-line .label");
        if (label) label.textContent = modelLabelForFooter();
        if (state.view === "chat" && !state.snapshot?.session?.messages.length
          && !$("#model-setup")?.contains(document.activeElement)) {
          void renderMessages();
        }
      }).catch(() => {});
    }
  } catch (err) {
    const root = $("#app")!;
    root.replaceChildren(h("div", { class: "center-note" }, h("h2", {}, t("appName")), h("p", {}, errorMessage(err))));
  }
}

let confirmKeyHandler: ((ev: KeyboardEvent) => void) | null = null;
let confirmationExpiry: number | null = null;
let confirmationRevision = 0;
let modalFocusReturn: { opener: HTMLElement | null } | null = null;

function showModal(content: HTMLElement, wide = false): HTMLElement {
  let container: HTMLElement | null = $("#modal-root");
  if (!container) {
    const created = h("div", { id: "modal-root" }) as HTMLElement;
    document.body.append(created);
    container = created;
  }
  const root = container;
  const active = document.activeElement;
  const opener = active instanceof HTMLElement && active !== document.body
    && active !== document.documentElement && !root.contains(active) ? active : null;
  // When one dialog replaces another, keep the opener outside the modal.
  // If the user moved focus during a delayed queue read, remember that instead.
  if (!modalFocusReturn || opener) modalFocusReturn = { opener };

  const backdrop = h("div", { class: "modal-backdrop" }, h("div", { class: `modal${wide ? " wide" : ""}`, role: "dialog", "aria-modal": "true" }, content));
  root.replaceChildren(backdrop);
  // Move keyboard focus into the dialog and make Escape close generic modals.
  // Confirmation modals install their own Escape handler (deny).
  root.onkeydown = (ev: KeyboardEvent) => {
    if (ev.key === "Escape" && !confirmKeyHandler) {
      ev.preventDefault();
      ev.stopPropagation();
      closeModal();
      return;
    }
    if (ev.key === "Tab") {
      const focusables = Array.from(content.querySelectorAll<HTMLElement>(
        'button:not(:disabled), [href], input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])',
      )).filter((el) => el.offsetParent !== null || el === document.activeElement);
      if (focusables.length === 0) return;
      const first = focusables[0];
      const last = focusables[focusables.length - 1];
      if (ev.shiftKey && document.activeElement === first) {
        ev.preventDefault();
        last.focus();
      } else if (!ev.shiftKey && document.activeElement === last) {
        ev.preventDefault();
        first.focus();
      }
    }
  };
  setTimeout(() => {
    if (confirmKeyHandler) return; // openConfirmation focuses Deny explicitly.
    const first = content.querySelector<HTMLElement>(
      'button:not(:disabled), [href], input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])',
    );
    first?.focus();
  }, 20);
  return backdrop;
}
function closeModal(keepFocusForQueue = false): void {
  if (confirmationExpiry !== null) {
    window.clearTimeout(confirmationExpiry);
    confirmationExpiry = null;
  }
  $("#modal-root")?.replaceChildren();
  const root = $("#modal-root");
  if (root) root.onkeydown = null;
  if (confirmKeyHandler) { document.removeEventListener("keydown", confirmKeyHandler); confirmKeyHandler = null; }
  if (!keepFocusForQueue) restoreModalFocus();
}

function restoreModalFocus(): void {
  if (!modalFocusReturn || $("#modal-root")?.childElementCount) return;
  const { opener } = modalFocusReturn;
  modalFocusReturn = null;
  const active = document.activeElement;
  // Don't steal focus if the user moved on while the queue was loading.
  if (active && active !== document.body && active !== document.documentElement) return;
  const candidates = [
    opener,
    $(".composer textarea, .overlay-composer textarea"),
    $('.settings-tabs [aria-selected="true"]'),
    $(".new-chat-btn"),
  ];
  for (const target of candidates) {
    if (!target?.isConnected || target.matches(":disabled") || target.closest("[hidden], [inert]")) continue;
    target.focus({ preventScroll: true });
    if (document.activeElement === target) return;
  }
}

function dismissConfirmation(keepFocusForQueue = false): void {
  if (!state.confirmation) return;
  state.confirmation = null;
  closeModal(keepFocusForQueue);
}

let questionRevision = 0;

function renderLiveQuestion(host = $("#live-question-prompt")): void {
  if (!host) return;
  const question = state.liveQuestion;
  const focused = host.contains(document.activeElement) ? (document.activeElement as HTMLElement)?.id : "";
  if (!question || state.snapshot?.emergencyActive) {
    host.hidden = true;
    host.replaceChildren();
    if (focused && !state.confirmation) state.composerCtl?.focus();
    return;
  }
  const input = h("input", {
    id: "live-question-answer", class: "input", type: "text", value: question.draft,
    "aria-describedby": "live-question-content",
    maxlength: 4000, autocomplete: "off", disabled: question.submitting,
  }) as HTMLInputElement;
  const reply = h("button", {
    id: "live-question-reply", class: "btn btn-primary btn-sm", type: "submit",
    disabled: question.submitting || !question.draft.trim(),
  }, t("questionReply")) as HTMLButtonElement;
  input.oninput = () => {
    question.draft = input.value;
    reply.disabled = !input.value.trim();
  };
  const microphone = h("button", {
    id: "live-question-mic", class: "btn btn-sm", type: "button",
    disabled: question.submitting || question.microphone !== "ready",
    onclick: async () => {
      if (state.liveQuestion !== question || state.snapshot?.emergencyActive || state.confirmation
        || question.microphone !== "ready" || question.submitting) return;
      question.microphone = "requested";
      renderLiveQuestion();
      try {
        await api.startQuestionMicrophone(question.id);
      } catch (error) {
        if (state.liveQuestion !== question) return;
        question.microphone = "finished";
        question.error = errorMessage(error);
        renderLiveQuestion();
      }
    },
  }, t("questionSpeak"));
  const status = question.error || (question.microphone === "listening" ? t("questionListening")
    : question.microphone === "requested" ? t("questionMicOpening") : "");
  host.replaceChildren(h("form", { class: "live-question-form", onsubmit: async (event: Event) => {
    event.preventDefault();
    const text = input.value.trim();
    if (!text || state.liveQuestion !== question || state.snapshot?.emergencyActive || state.confirmation || question.submitting) return;
    question.submitting = true;
    renderLiveQuestion();
    try {
      await api.answerLiveQuestion(question.id, text);
    } catch (error) {
      if (state.liveQuestion !== question) return;
      question.submitting = false;
      question.error = errorMessage(error);
      renderLiveQuestion();
    }
  } },
  h("p", { id: "live-question-content", class: "live-question-text", role: "status" }, question.text),
  h("label", { for: input.id }, t("questionAnswerLabel")),
  h("div", { class: "row" }, input, reply, microphone),
  h("span", { class: "muted live-question-status", role: "status" }, status)));
  host.hidden = false;
  if (focused && !state.confirmation) {
    const target = document.getElementById(focused) as HTMLInputElement | HTMLButtonElement | null;
    if (target && !target.disabled) target.focus();
    else if (!input.disabled) input.focus();
  }
}

function liveQuestionHost(): HTMLElement {
  const host = h("div", { id: "live-question-prompt", class: "live-question", hidden: true });
  renderLiveQuestion(host);
  return host;
}

function applyLiveQuestion(event: Record<string, unknown>, revision = ++questionRevision): void {
  if (revision !== questionRevision || typeof event.questionId !== "string") return;
  if (event.active === true && !state.snapshot?.emergencyActive) {
    if (state.liveQuestion?.id !== event.questionId) {
      state.liveQuestion = {
        id: event.questionId, text: String(event.question ?? ""), draft: "",
        microphone: "ready", submitting: false, error: "",
      };
    }
    if (event.error && state.liveQuestion) {
      state.liveQuestion.microphone = "finished";
      state.liveQuestion.error = String(event.error);
    }
    renderLiveQuestion();
  } else if (state.liveQuestion?.id === event.questionId) {
    state.liveQuestion = null;
    renderLiveQuestion();
  }
}

async function restoreLiveQuestion(): Promise<void> {
  const revision = questionRevision;
  try {
    const last = await api.getLastAgentQuestion();
    if (last?.active) applyLiveQuestion(last, revision);
  } catch { /* the window still receives live question events */ }
}

// A cancellation may not emit confirmation_resolved. Invalidate in-flight
// queue reads as well, so they cannot bring a stale dialog back.
function handleWindowLifecycle(ev: any): void {
  const request = state.confirmation;
  if (ev.type === "agent_question") {
    applyLiveQuestion(ev);
  } else if (ev.type === "dictation" && ev.scope === "question" && state.liveQuestion) {
    const next = ev.active ? "listening" : "finished";
    if (next !== state.liveQuestion.microphone) {
      state.liveQuestion.microphone = next;
      renderLiveQuestion();
    }
  } else if (ev.type === "confirmation_resolved") {
    confirmationRevision++;
    if (request?.id === ev.id) dismissConfirmation(true);
    if (!state.confirmation) void refreshConfirmations();
  } else if (ev.type === "emergency_stop") {
    if (state.snapshot) state.snapshot.emergencyActive = ev.active;
    if (ev.active) {
      confirmationRevision++;
      questionRevision++;
      state.liveQuestion = null;
      renderLiveQuestion();
      dismissConfirmation();
      restoreModalFocus(); // also covers a cancelled in-flight queue read
      discardDictation();
      void handleVoiceEvent({ type: "state_changed", state: "idle" });
    }
    state.composerCtl?.update();
  } else if (ev.type === "task_finished" ||
    (ev.type === "task_state_changed" && ["completed", "failed", "cancelled"].includes(ev.state))) {
    questionRevision++;
    state.liveQuestion = null;
    renderLiveQuestion();
    confirmationRevision++;
    if (ev.taskId && request?.taskId === ev.taskId) dismissConfirmation(true);
    if (!state.confirmation && modalFocusReturn && !$("#modal-root")?.childElementCount) {
      void refreshConfirmations();
    }
  }
}

function isVisualRequest(text: string): boolean {
  return /^\/vision(?:\s|$)/i.test(text.trimStart());
}

async function releaseOverlayFocus(): Promise<void> {
  await getCurrentWindow().hide();
  for (let i = 0; i < 20 && document.hasFocus(); i++) {
    await new Promise(resolve => setTimeout(resolve, 16));
  }
  if (document.hasFocus()) throw new Error(t("overlayFocusError"));
}

function openConfirmation(request: T.ConfirmationRequest, returnFocus = false): void {
  // Never replace a decision underneath a click or a keyboard shortcut.
  // The runtime owns the queue and returns the oldest live request first.
  if (state.confirmation || state.snapshot?.emergencyActive ||
      !Number.isFinite(request.expiresAtUnixMs) || request.expiresAtUnixMs <= Date.now()) return;
  state.confirmation = request;
  confirmationRevision++;
  const privileged = request.risk === "privileged";
  type Scope = "once" | "session" | "always";
  const labels = { once: t("approveOnce"), session: t("approveSession"), always: t("approveAlways") };
  let selected: Scope = "once";
  let responding = false;
  const deny = h("button", { class: "btn", type: "button", onclick: () => void respond(false) }, t("deny"));
  const approve = h("button", {
    class: "btn btn-primary", type: "button", onclick: () => void respond(true),
  }, labels.once);
  const scopeRadio = (scope: Scope) => h("label", { class: "scope-option" },
    h("input", {
      type: "radio", name: "confirmation-scope", value: scope,
      checked: scope === "once", disabled: privileged && scope !== "once",
      onchange: () => {
        if (privileged || responding) return;
        selected = scope;
        approve.textContent = labels[scope];
      },
    }), labels[scope]);

  async function respond(approved: boolean): Promise<void> {
    if (responding || state.confirmation !== request) return;
    if (Date.now() >= request.expiresAtUnixMs) {
      dismissConfirmation(true);
      void refreshConfirmations();
      return;
    }
    responding = true;
    deny.disabled = approve.disabled = true;
    try {
      if (approved && returnFocus) await releaseOverlayFocus();
      await api.respondConfirmation(request.id, approved, approved ? (privileged ? "once" : selected) : undefined);
      if (approved) toast("Permission granted", "ok");
    } catch (err) {
      if (returnFocus) await getCurrentWindow().show().catch(() => {});
      toast(errorMessage(err), "error");
    } finally {
      // The resolution event can arrive before IPC returns and already have
      // opened another request. Never close or approve that next dialog.
      if (state.confirmation === request) {
        dismissConfirmation(true);
        void refreshConfirmations();
      }
    }
  }
  const content = h("div", {},
    h("div", { class: "modal-head" },
      h("span", { class: `risk risk_${request.risk}` }, riskLabel(request.risk)),
      h("h2", { id: "confirmation-title" }, t("confirmTitle")),
      h("span", { class: "spacer" }),
      h("span", { class: "eyebrow mono" }, request.category),
    ),
    h("div", { class: "confirm-summary", id: "confirmation-summary" }, request.summary),
    h("div", { class: "confirm-consequences", id: "confirmation-consequences" }, request.consequences),
    h("div", { class: "confirm-action mono" }, JSON.stringify(request.action, null, 2)),
    h("div", { class: "scope-options", role: "radiogroup", "aria-label": t("permissionScope") },
      scopeRadio("once"), scopeRadio("session"), scopeRadio("always")),
    privileged ? h("div", { class: "confirm-warning" }, t("privilegedWarning")) : null,
    h("div", { class: "modal-actions" }, deny, approve),
  );
  const backdrop = showModal(content);
  const dialog = backdrop.querySelector('[role="dialog"]')!;
  dialog.setAttribute("aria-labelledby", "confirmation-title");
  dialog.setAttribute("aria-describedby", "confirmation-summary confirmation-consequences");
  backdrop.addEventListener("mousedown", (ev) => { if (ev.target === backdrop) void respond(false); });
  confirmKeyHandler = (ev: KeyboardEvent) => {
    if (ev.key === "Escape" && !ev.repeat && !ev.isComposing) {
      ev.preventDefault();
      ev.stopPropagation();
      void respond(false);
    }
  };
  document.addEventListener("keydown", confirmKeyHandler);
  deny.focus();
  confirmationExpiry = window.setTimeout(() => {
    if (state.confirmation !== request) return;
    dismissConfirmation(true);
    void refreshConfirmations();
  }, Math.max(0, request.expiresAtUnixMs - Date.now()));
}

async function refreshConfirmations(): Promise<void> {
  const revision = ++confirmationRevision;
  try {
    const pending = await api.pendingConfirmations();
    if (confirmationRevision === revision && !state.confirmation && pending.length) openConfirmation(pending[0]);
  } catch { /* No local grant or fallback on a failed queue read. */ }
  finally {
    if (confirmationRevision === revision && !state.confirmation) restoreModalFocus();
  }
}

async function refreshSessions(): Promise<void> {
  try {
    state.sessions = await api.listSessions(state.search || undefined, 120);
    renderSessionList();
  } catch { /* ignore */ }
}

function resetDictation(): void {
  state.dictation = { active: false, baseText: "", partial: "", busy: false, phase: "idle" };
}
function currentComposerText(): string {
  return state.composerCtl?.get() ?? "";
}
function ownsDictationPreview(): boolean {
  const d = state.dictation;
  return currentComposerText() === mergeDictation(d.baseText, d.partial);
}
function discardDictation(): void {
  applyFinalDictation("");
}
function applyFinalDictation(finalText: string): void {
  const d = state.dictation;
  if (!d.active) return;
  // Only replace our own preview. The initial draft can legitimately be empty,
  // and a manual edit made while waiting for Hex always takes precedence.
  const replacePreview = ownsDictationPreview();
  resetDictation();
  if (replacePreview) state.composerCtl?.set(mergeDictation(d.baseText, finalText));
  state.composerCtl?.update();
}
function handleDictationEvent(ev: any): void {
  if (!ev || state.snapshot?.emergencyActive) return;
  const d = state.dictation;
  if (ev.active) {
    if (!d.active) {
      d.active = true;
      d.baseText = currentComposerText();
      d.phase = "listening";
    }
    if (d.phase === "stopping") return; // keep the last stable text until finish resolves
    if (d.phase === "starting") { d.phase = "listening"; d.busy = false; }
    if (ownsDictationPreview()) {
      d.partial = ev.partial ?? "";
      state.composerCtl?.set(mergeDictation(d.baseText, d.partial));
    }
    state.composerCtl?.update();
    return;
  }
  if (ev.finalText) {
    // If our own stop request is in flight, apply the transcript here once;
    // toggleHexDictation sees the reset state and skips a second insertion.
    if (d.active) applyFinalDictation(String(ev.finalText));
    else state.composerCtl?.update();
    return;
  }
  if (ev.error && d.active) toast(String(ev.error), "error");
  discardDictation();
}
async function toggleHexDictation(): Promise<void> {
  if (state.dictation.busy || state.confirmation || state.snapshot?.emergencyActive) return;
  const ctl = state.composerCtl;
  const d = state.dictation;
  if (d.active) {
    d.phase = "stopping";
    d.busy = true;
    ctl?.update();
    try {
      const finalText = await api.dictationStop();
      // A completion event may have settled this request, or the user may
      // already have started another capture. Never change its contents.
      if (state.dictation !== d) return;
      if (finalText) applyFinalDictation(finalText);
      else discardDictation();
    } catch (err) {
      if (state.dictation !== d) return;
      toast(errorMessage(err), "error");
      discardDictation();
    }
  } else {
    state.dictation = { active: true, baseText: currentComposerText(), partial: "", busy: true, phase: "starting" };
    const current = state.dictation;
    ctl?.update();
    try {
      await api.dictationStart();
      if (state.dictation !== current) return;
      if (state.dictation.phase === "starting") {
        state.dictation.phase = "listening";
        state.dictation.busy = false;
      }
      api.hexStatus().then((h) => { if (state.snapshot) state.snapshot.hex = h; }).catch(() => {});
    } catch (err) {
      if (state.dictation !== current) return;
      discardDictation();
      toast(errorMessage(err), "error");
    }
    ctl?.update();
  }
  if (!state.confirmation) ctl?.focus();
}

function continuousVoiceActive(): boolean {
  const v = state.snapshot?.voice;
  if (!v) return false;
  return Boolean(v.listening) || ["listening", "capturing", "transcribing", "thinking", "speaking"].includes(String(v.state || "").toLowerCase());
}
function updateVoiceButtons(): void {
  const active = continuousVoiceActive();
  const label = active ? t("voiceAlwaysStop") : t("voiceAlwaysStart");
  document.querySelectorAll<HTMLButtonElement>(".voice-toggle").forEach((btn) => {
    btn.classList.toggle("active", active);
    btn.disabled = Boolean(state.snapshot?.emergencyActive);
    btn.setAttribute("aria-pressed", String(active));
    btn.title = label + " (Ctrl+Shift+V)";
    btn.setAttribute("aria-keyshortcuts", "Control+Shift+V");
    btn.setAttribute("aria-label", label);
  });
}
function updateComposerVoiceControls(mic: HTMLButtonElement, status: HTMLElement): void {
  updateVoiceButtons();
  const d = state.dictation;
  mic.classList.toggle("active", d.active);
  mic.setAttribute("aria-pressed", String(d.active));
  const label = d.active ? t("dictationStopTitle") : t("dictationTitle");
  mic.title = label;
  mic.setAttribute("aria-label", label);
  mic.disabled = d.busy || Boolean(state.snapshot?.emergencyActive);
  status.classList.toggle("hidden", !d.active);
  // Don't re-announce a stable phase for every new word or typed character.
  const text = !d.active ? "" : d.phase === "starting" ? t("dictationStarting")
    : d.phase === "stopping" ? t("transcribing") : t("dictationListening");
  if (status.textContent === text) return;
  status.replaceChildren();
  if (text) status.append(
    h("span", { class: d.phase === "starting" ? "dot pulse" : "dot", "aria-hidden": "true" }),
    h("span", {}, text),
  );
}
function makeVoiceToggleButton(): HTMLButtonElement {
  return h("button", {
    class: "btn btn-ghost btn-icon voice-toggle", type: "button",
    title: t("voiceAlwaysStart"), "aria-label": t("voiceAlwaysStart"), "aria-pressed": "false",
    onclick: () => void toggleContinuousVoice(),
  }, icon("listen")) as HTMLButtonElement;
}
let togglingVoice = false;
async function toggleContinuousVoice(): Promise<void> {
  if (togglingVoice || (state.dictation.active && !continuousVoiceActive())) return;
  togglingVoice = true;
  try {
    await changeContinuousVoice();
  } finally {
    togglingVoice = false;
  }
}
async function changeContinuousVoice(): Promise<void> {
  if (state.snapshot?.emergencyActive) return;
  if (continuousVoiceActive()) {
    try { await api.voiceStop(); } catch (err) {
      // Do not show the microphone as off before the runtime acknowledges it.
      toast(errorMessage(err), "error");
      return;
    }
    await handleVoiceEvent({ type: "state_changed", state: "idle" });
    return;
  }
  try {
    // The overlay can outlive a settings change in the main window.
    // Let the runtime read the latest language without persisting an override.
    await api.voiceStart({ mode: "hands_free" });
    if (state.snapshot?.emergencyActive) return;
    if (state.snapshot) { state.snapshot.voice.listening = true; state.snapshot.voice.state = "listening"; }
    await refreshSnapshot();
    updateVoiceStrip();
    updateVoiceButtons();
    toast(t("voiceAlwaysOn"), "ok");
  } catch (err) {
    const msg = errorMessage(err).toLowerCase();
    toast(msg.includes("speech recognition") || msg.includes("asr") ? t("voiceAlwaysNeedsAsr") : errorMessage(err), "error");
  }
}

async function handleEvent(envelope: T.CompanionEventEnvelope): Promise<void> {
  const ev = envelope.event as any;
  handleWindowLifecycle(ev);
  switch (ev.type) {
    case "session_created":
    case "session_updated":
    case "session_deleted":
      await refreshSessions();
      if (ev.type === "session_deleted" && state.snapshot?.session?.id === ev.sessionId) {
        state.snapshot!.session = undefined;
        closeSessionView();
      }
      break;
    case "message_started": {
      if (state.snapshot?.session && ev.sessionId === state.snapshot.session.id) {
        const msg: T.ChatMessage = {
          id: ev.messageId, role: ev.role, content: "", attachments: [], toolCalls: [],
          createdAtUnixMs: Date.now(), model: ev.model ?? null,
        };
        if (!state.snapshot.session.messages.some((m) => m.id === msg.id)) {
          state.snapshot.session.messages.push(msg);
        }
        state.streaming = { messageId: ev.messageId, sessionId: ev.sessionId, text: "" };
        state.composerCtl?.update();
        renderMessages();
      }
      break;
    }
    case "message_delta": {
      if (state.streaming && state.streaming.messageId === ev.messageId) {
        state.streaming.text += ev.delta;
        const msg = state.snapshot?.session?.messages.find((m) => m.id === ev.messageId);
        if (msg) msg.content = state.streaming.text;
        paintChat();
      }
      break;
    }
    case "message_completed": {
      if (state.snapshot?.session && ev.sessionId === state.snapshot.session.id) {
        const msg = state.snapshot.session.messages.find((m) => m.id === ev.messageId);
        if (msg) msg.content = ev.content;
        state.streaming = null;
        state.composerCtl?.update();
        renderMessages();
      }
      await refreshSessions();
      break;
    }
    case "message_failed": {
      const friendly = friendlyError(String(ev.error || ""));
      if (state.snapshot?.session && ev.sessionId === state.snapshot.session.id) {
        const msg = state.snapshot.session.messages.find((m) => m.id === ev.messageId);
        if (msg) { msg.content = msg.content || `⚠︎ ${friendly}`; msg.error = friendly; }
        state.streaming = null;
        state.composerCtl?.update();
        renderMessages();
      }
      toast(friendly, "error");
      break;
    }
    case "generation_cancelled": {
      if (state.streaming && state.streaming.sessionId === ev.sessionId) {
        state.streaming = null;
        state.composerCtl?.update();
        renderMessages();
      }
      break;
    }
    case "confirmation_requested": {
      openConfirmation(ev.request as T.ConfirmationRequest);
      break;
    }
    case "permissions_changed": {
      if (state.view === "settings" && state.settingsTab === "permissions") renderView();
      break;
    }
    case "task_created": {
      const task = ev.task as T.TaskInfo;
      state.tasks[task.id] = task;
      if (state.view === "live") renderView();
      break;
    }
    case "task_state_changed": {
      const task = state.tasks[ev.taskId];
      if (task) { task.state = ev.state; task.updatedAtUnixMs = Date.now(); }
      pushLiveLog({ id: `state-${Date.now()}`, kind: "state", text: `${stateLabel(ev.state)} — ${ev.detail}`, time: Date.now() });
      if (state.view === "live") renderView();
      if (state.view === "chat") state.composerCtl?.update();
      break;
    }
    case "task_progress": {
      const task = state.tasks[ev.taskId];
      if (task) task.steps = ev.step;
      pushLiveLog({ id: `step-${ev.taskId}-${ev.step}`, kind: "state", text: ev.note, time: Date.now() });
      if (state.view === "live") renderView();
      break;
    }
    case "task_action_proposed": {
      pushLiveLog({ id: `prop-${ev.actionId}`, kind: "proposed", text: `${ev.summary} [${riskLabel(ev.risk)}]`, risk: ev.risk, time: Date.now() });
      if (state.view === "live") renderView();
      break;
    }
    case "task_action_result": {
      pushLiveLog({ id: `res-${ev.actionId}-${Date.now()}`, kind: "result", text: `${ev.ok ? "Completed" : "Not completed"} — ${ev.message} (${ev.durationMs} ms)`, ok: ev.ok, time: Date.now() });
      if (ev.taskId === state.liveSessionId) { /* noop */ }
      if (state.view === "live") renderView();
      break;
    }
    case "task_finished": {
      const task = state.tasks[ev.taskId];
      if (task) task.state = ev.state;
      pushLiveLog({ id: `fin-${Date.now()}`, kind: "info", text: `${stateLabel(ev.state)} — ${ev.summary}`, ok: ev.state === "completed", time: Date.now() });
      await refreshSessions();
      // If the desktop task ran in the active chat session, show its assistant message.
      if (state.snapshot?.session && state.liveSessionId === state.snapshot.session.id) {
        await loadSession(state.snapshot.session.id, false);
      }
      if (state.view === "live") renderView();
      if (state.view === "chat") {
        state.composerCtl?.update();
        await renderMessages();
      }
      break;
    }
    case "voice": await handleVoiceEvent(ev.event as any); break;
    case "dictation": if (!ev.scope || ev.scope === "composer") handleDictationEvent(ev); break;
    case "agent_cursor": break; // rendered by the Live HUD overlay windows
    case "guide_updated": {
      state.guide = ev.guide as T.GuideSession;
      if (state.view === "guide") renderView();
      break;
    }
    case "open_code_status":
    case "opencode_status": {
      state.code.status = { available: ev.available, baseUrl: ev.baseUrl, detail: ev.detail, cliVersion: state.code.status?.cliVersion ?? null };
      if (state.view === "code") renderView();
      break;
    }
    case "open_code_event":
    case "opencode_event": {
      handleOpenCodeEvent(ev.payload);
      break;
    }
    case "emergency_stop": {
      renderBanner();
      if (ev.active) { toast(`Stop: ${ev.reason}`, "error"); }
      break;
    }
    case "notice": {
      toast(ev.message, ev.level === "error" ? "error" : "info");
      break;
    }
    case "error": {
      toast(ev.message, "error");
      break;
    }
    default: break;
  }
}

function pushLiveLog(entry: LiveLogEntry): void {
  state.liveLog.push(entry);
  if (state.liveLog.length > 200) state.liveLog.shift();
}

async function handleVoiceEvent(ev: any): Promise<void> {
  if (!state.snapshot) return;
  if (state.snapshot.emergencyActive && !(ev.type === "state_changed" && ev.state === "idle")) return;
  if (ev.type === "audio_level") {
    updateVoiceStripLevel(Number(ev.rms || 0));
    return;
  }
  const voice = state.snapshot.voice;
  if (ev.type === "output_muted") {
    voice.muted = Boolean(ev.muted);
    toast(getLang() === "es" ? (ev.muted ? "Voz silenciada" : "Voz activada") : (ev.muted ? "Voice output muted" : "Voice output unmuted"), "info");
    const output = $("#voice-output-mute") as HTMLButtonElement | null;
    if (output) { output.setAttribute("aria-pressed", String(Boolean(ev.muted))); output.textContent = voiceOutputMuteLabel(Boolean(ev.muted)); }
  }
  const next = reduceStatusEvent(statusFromVoice(voice), { type: "voice", event: ev });
  voice.state = next.voicePhase;
  voice.speaking = next.voicePhase === "speaking";
  voice.listening = next.voiceActive;
  voice.partial = next.voiceDetail;
  if (ev.type === "final_transcript" && next.voiceActive) voice.lastTranscript = next.voiceDetail;
  if (ev.type === "error") toast(ev.message, "error");
  if (ev.type === "emergency_command") toast(`Emergency command: ${ev.phrase}`, "error");
  updateVoiceButtons();
  updateVoiceStrip();
}

// ---------------------------------------------------------------------------
// Shell
// ---------------------------------------------------------------------------
async function buildShell(): Promise<void> {
  const root = $("#app")!;
  root.replaceChildren();
  root.append(
    h("div", { class: "app-shell", id: "shell" },
      h("aside", { class: "sidebar" }, h("div", { id: "sidebar-content", class: "col", style: "height:100%; min-height:0;" })),
      h("main", { class: "main" },
        h("div", { id: "banner-root" }),
        h("header", { class: "topbar", id: "topbar" }),
        h("section", { class: "view", id: "view-root" }),
      ),
    ),
    h("div", { id: "toast-stack", class: "toast-stack", "aria-live": "polite" }),
  );
  renderBanner();
}

async function renderSidebar(): Promise<void> {
  const container = $("#sidebar-content");
  if (!container) return;
  const snap = state.snapshot;
  if (!snap) return;
  const exec = snap.settings.execution;
  const profileSelect = h("select", {
    class: "select profile-select", "aria-label": t("profile"),
    onchange: async (e: Event) => {
      const value = (e.target as HTMLSelectElement).value as T.ExecutionSettings["profile"];
      try {
        await api.updateSettings({ execution: { profile: value } });
        await refreshSnapshot();
        toast(`${t("profile")}: ${profileLabel(value)}`, "ok");
      } catch (err) { toast(errorMessage(err), "error"); }
    },
  },
    h("option", { value: "offline", selected: exec.profile === "offline" }, t("profileOffline")),
    h("option", { value: "free", selected: exec.profile === "free" }, t("profileFree")),
    h("option", { value: "private_cloud", selected: exec.profile === "private_cloud" }, t("profilePrivate")),
    h("option", { value: "hybrid", selected: exec.profile === "hybrid" }, t("profileHybrid")),
  );
  const searchInput = h("input", {
    class: "input", type: "search", placeholder: t("searchSessions"), "aria-label": t("searchSessions"),
    value: state.search,
    oninput: (e: Event) => {
      state.search = (e.target as HTMLInputElement).value;
      void refreshSessions();
    },
  });
  const providerModel = modelLabelForFooter();
  container.replaceChildren(
    h("div", { class: "sidebar-top" },
      h("div", { class: "brand" }, brandMarkSvg(), h("span", { class: "brand-name" }, "OpenDive"),
        h("span", { class: "spacer" }),
        h("button", { class: "btn btn-ghost btn-icon brand-mini", type: "button", title: t("companionMinimal"), "aria-label": t("companionMinimal"), onclick: () => void api.companionEnter().catch((err) => toast(errorMessage(err), "error")) }, icon("listen"))),
      h("button", { class: "btn new-chat-btn", onclick: () => newChat() }, icon("plus"), h("span", {}, t("newChat"))),
      h("div", { class: "sidebar-search" }, icon("search", "icon icon-sm"), searchInput),
    ),
    h("div", { class: "sessions", "aria-label": t("sessions") || "Sessions" }),
    h("div", { class: "sidebar-foot" },
      profileSelect,
      h("div", { class: "status-line" }, h("span", { class: "dot " + statusDot() }), h("span", { class: "label truncate", title: providerModel }, providerModel)),
      h("div", { class: "status-line" },
        h("button", { class: "btn btn-ghost btn-sm", title: t("settings"), onclick: () => switchView("settings") }, icon("settings", "icon icon-sm"), h("span", {}, t("settings"))),
        h("span", { class: "spacer" }),
        h("span", { class: "mono faint" }, "v" + snap.version),
      ),
    ),
  );
  renderSessionList();
}

function profileLabel(p: string): string {
  return p === "offline" ? t("profileOffline") : p === "free" ? t("profileFree") : p === "private_cloud" ? t("profilePrivate") : t("profileHybrid");
}

function preferredModelRef(): string {
  const snap = state.snapshot;
  const preferred = snap && suggestAutomaticModel(state.models, snap.providers, snap.settings.execution.profile);
  return preferred ? shortModel(preferred.reference) : "";
}
function modelLabelForFooter(): string {
  const exec = state.snapshot?.settings.execution;
  const def = exec?.defaultModel || "";
  if (def) return def;
  const preferred = preferredModelRef();
  return preferred ? preferred + " (auto)" : t("noModel");
}

function statusDot(): string {
  const snap = state.snapshot;
  if (!snap) return "";
  if (snap.emergencyActive) return "danger";
  if (snap.permissions.length > 0) return "warn";
  if (snap.voice.listening) return "ok pulse";
  return snap.settings.execution.profile === "offline" ? "ok" : "";
}

function renderSessionList(): void {
  const container = $(".sessions");
  if (!container) return;
  container.replaceChildren();
  if (state.sessions.length === 0) {
    container.append(h("div", { class: "empty-line", style: "padding: 10px 8px" }, t("noSessions")));
    return;
  }
  for (const s of state.sessions) {
    const active = state.snapshot?.session?.id === s.id && state.view === "chat";
    const item = h("div", { class: `session-item${active ? " active" : ""}` },
      h("button", { class: "session-open", type: "button", onclick: () => void openSession(s.id) },
        h("span", { class: "row" },
          s.pinned ? h("span", { class: "faint", title: "Pinned" }, "★") : null,
          h("span", { class: "title" }, s.title || t("newChat")),
        ),
        h("span", { class: "meta" },
          s.ephemeral ? h("span", { class: "badge badge-accent" }, t("ephemeral")) : null,
          state.snapshot?.session?.id === s.id && s.id === state.liveSessionId ? h("span", { class: "badge" }, t("live")) : null,
          h("span", {}, formatTime(s.updatedAtUnixMs)),
        ),
      ),
      h("button", { class: "session-del", type: "button", title: t("deleteAll"), "aria-label": t("deleteAll"), onclick: (ev: Event) => { ev.stopPropagation(); void deleteSession(s.id); } }, icon("close", "icon icon-sm")),
    );
    container.append(item);
  }
}

function overlayShortcut(snap = state.snapshot): string {
  return snap?.hotkeyRegistered ? (snap.settings.execution.hotkey ?? "") : "";
}

function composerShortcutHint(snap = state.snapshot): string {
  const key = overlayShortcut(snap);
  return t("enterHint") + (key ? ` · ${key} ${t("overlayLabel")}` : "");
}

function renderTopbar(): void {
  const bar = $("#topbar");
  if (!bar) return;
  const titles: Record<ViewName, string> = { chat: t("chat"), live: t("live"), guide: t("guide"), code: t("code"), settings: t("settingsTitle") };
  const snap = state.snapshot;
  const key = overlayShortcut(snap);
  const overlayTitle = t("overlayHint") + (key ? ` (${key})` : "");
  bar.replaceChildren(
    h("span", { class: "topbar-title" }, titles[state.view]),
    h("span", { class: "topbar-meta truncate" }, state.view === "chat" && snap?.session ? `· ${snap.session.title}` : ""),
    h("span", { class: "spacer" }),
    h("span", { class: "badge" + (snap?.settings.execution.profile === "offline" ? " badge-ok" : " badge-accent") }, profileLabel(snap?.settings.execution.profile ?? "free")),
    h("button", {
      class: "btn btn-sm", title: overlayTitle, "aria-label": overlayTitle, onclick: async () => { try { await api.toggleOverlay(); } catch (err) { toast(errorMessage(err), "error"); } },
    }, icon("window", "icon icon-sm"), h("span", {}, t("overlayLabel"))),
    h("button", {
      class: "btn btn-danger btn-sm",
      title: snap?.globalStopKey ? t("stopKeyActive", { key: snap.globalStopKey }) : t("emergency"),
      onclick: async () => { try { await api.emergencyStop(); } catch (err) { toast(errorMessage(err), "error"); } },
    }, icon("stop", "icon icon-sm"), h("span", {}, t("emergency"))),
  );
}

function renderBanner(): void {
  const root = $("#banner-root");
  if (!root || !state.snapshot) return;
  root.replaceChildren();
  if (state.snapshot.hotkeyError) {
    const key = state.snapshot.activeHotkey;
    root.append(h("div", { class: "row shortcut-warning", role: "status" },
      h("span", { class: "spacer" }, key ? t("shortcutFallback", { key }) : t("shortcutMissing")),
      h("button", { class: "btn btn-sm", onclick: () => { state.settingsTab = "general"; switchView("settings"); } }, t("settings")),
    ));
  }
  if (state.snapshot.emergencyActive) {
    root.append(h("div", { class: "emergency-banner", role: "alert" },
      h("strong", {}, "● " + t("emergencyActive")),
      h("span", { class: "spacer" }),
      h("button", { class: "btn btn-sm", onclick: async () => { try { await api.clearEmergency(); await refreshSnapshot(); } catch (err) { toast(errorMessage(err), "error"); } } }, t("unlockActions")),
    ));
  }
}

function switchView(view: ViewName): void {
  state.view = view;
  renderSidebar();
  renderTopbar();
  renderView();
}

function closeSessionView(): void {
  if (state.snapshot) state.snapshot.session = undefined;
  state.streaming = null;
  state.view = "chat";
  renderSidebar();
  renderTopbar();
  renderView();
}

function newChat(): void {
  if (state.snapshot) state.snapshot.session = undefined;
  state.streaming = null;
  state.liveSessionId = null;
  state.liveLog = [];
  state.view = "chat";
  renderSidebar();
  renderTopbar();
  renderView();
}

async function openSession(id: string): Promise<void> {
  await loadSession(id, true);
}

async function loadSession(id: string, switchToChat: boolean): Promise<void> {
  try {
    const detail = await api.getSession(id);
    state.snapshot!.session = detail;
    // Keep the live streaming cursor when (re)loading the session that is
    // currently generating; only clear it when switching to a quiet session.
    if (state.streaming?.sessionId !== id) state.streaming = null;
    if (switchToChat) state.view = "chat";
    renderSidebar();
    renderTopbar();
    if (switchToChat) renderView(); else renderMessages();
  } catch (err) {
    toast(errorMessage(err), "error");
  }
}

async function deleteSession(id: string): Promise<void> {
  try {
    await api.deleteSession(id);
    if (state.snapshot?.session?.id === id) closeSessionView();
    await refreshSessions();
  } catch (err) { toast(errorMessage(err), "error"); }
}

async function refreshSnapshot(): Promise<void> {
  try {
    const snap = await api.snapshot();
    // Keep ephemeral live UI state that isn't part of the snapshot.
    snap.session = state.snapshot?.session ?? snap.session;
    state.snapshot = snap;
    state.models = snap.models;
    state.sessions = snap.sessions;
    applyAppearance();
    renderSidebar();
    renderTopbar();
    renderBanner();
    const hint = $("#composer-keyhint");
    if (hint) hint.textContent = composerShortcutHint(snap);
    updateVoiceStrip();
  } catch { /* ignore */ }
}

const voiceLevelHistory = [0, 0, 0, 0];
function updateVoiceStripLevel(rms: number): void {
  const strip = $("#voice-strip");
  if (!strip?.classList.contains("listening")) return;
  voiceLevelHistory.shift();
  voiceLevelHistory.push(normalizeMicLevel(rms));
  strip.querySelectorAll<HTMLElement>(".voice-bars i").forEach((bar, i) => {
    bar.style.setProperty("--h", (voiceLevelHistory[i] ?? 0).toFixed(3));
  });
}
function updateVoiceStrip(): void {
  const strip = $("#voice-strip");
  if (!strip || !state.snapshot) return;
  const status = deriveStatus(statusFromVoice(state.snapshot.voice));
  const metering = status.active && status.mode === "listening";
  strip.classList.toggle("hidden", !status.active);
  strip.classList.toggle("listening", metering);
  if (!metering) voiceLevelHistory.fill(0);
  if (!status.active) {
    strip.replaceChildren();
    return;
  }
  strip.replaceChildren(
    h("span", { class: "voice-indicator" },
      metering ? h("span", { class: "voice-bars", "aria-hidden": "true" }, h("i"), h("i"), h("i"), h("i")) : null,
      t(status.mode),
    ),
    h("span", { class: "truncate muted", style: "flex:1", dir: "auto" }, status.detail),
  );
  strip.querySelectorAll<HTMLElement>(".voice-bars i").forEach((bar, i) => {
    bar.style.setProperty("--h", (voiceLevelHistory[i] ?? 0).toFixed(3));
  });
}

// ---------------------------------------------------------------------------
// View router
// ---------------------------------------------------------------------------
function renderView(): void {
  const root = $("#view-root");
  if (!root) return;
  state.composerCtl = null;
  switch (state.view) {
    case "chat": root.replaceChildren(renderChatView()); break;
    case "live": root.replaceChildren(renderLiveView()); break;
    case "guide": root.replaceChildren(renderGuidePanel()); break;
    case "code": root.replaceChildren(renderCodeView()); break;
    case "settings": root.replaceChildren(renderSettingsView()); break;
  }
}

// ---------------------------------------------------------------------------
// Chat view
// ---------------------------------------------------------------------------
function renderChatView(): HTMLElement {
  const snap = state.snapshot!;
  const view = h("div", { class: "chat-view" });
  const messages = h("div", { class: "messages", role: "log", "aria-live": "polite", tabindex: "0" }, h("div", { class: "messages-inner", id: "messages-inner" }));
  view.append(messages);

  const strip = h("div", { class: "voice-strip hidden", id: "voice-strip" });
  const composerWrap = h("div", { class: "composer-wrap" });
  let sending = false;
  let dictationEl: HTMLElement;
  let micBtn: HTMLButtonElement;
  let sendBtn: HTMLButtonElement;
  let textarea: HTMLTextAreaElement;

  function streamingHere(): boolean {
    return Boolean(state.streaming && snap.session?.id && state.streaming.sessionId === snap.session.id);
  }
  function activeTaskForSession(): T.TaskInfo | null {
    const sid = snap.session?.id;
    if (!sid) return null;
    return Object.values(state.tasks).find((task) => task.sessionId === sid && !["completed", "failed", "cancelled"].includes(task.state)) ?? null;
  }
  function taskRunningHere(): boolean {
    return Boolean(activeTaskForSession());
  }
  function updateChrome(): void {
    if (!micBtn || !sendBtn) return;
    updateComposerVoiceControls(micBtn, dictationEl);
    const streaming = streamingHere();
    const task = activeTaskForSession();
    const stopping = streaming || Boolean(task);
    sendBtn.classList.toggle("stop", stopping);
    sendBtn.replaceChildren(icon(stopping ? "stop" : "send"));
    const sendLabel = stopping ? t("stopTitle") : t("send");
    sendBtn.title = sendLabel;
    sendBtn.setAttribute("aria-label", sendLabel);
    sendBtn.disabled = sending ? true : stopping ? false : (!textarea.value.trim() && getPendingAttachments().length === 0);
    const status = $("#composer-status");
    if (status) {
      status.textContent = task
        ? `${stateLabel(task.state)} — ${task.objective}`
        : (snap.session?.ephemeral ? t("ephemeralHint") : "");
    }
  }

  textarea = h("textarea", {
    class: "textarea", rows: "1", placeholder: t("composerPlaceholder"), "aria-label": t("composerPlaceholder"),
    onkeydown: (ev: KeyboardEvent) => {
      if (isSendEnter(ev.key, ev.shiftKey, ev.isComposing)) {
        ev.preventDefault();
        if (streamingHere() || taskRunningHere()) return;
        void submit();
      }
    },
    oninput: () => { autoGrow(textarea); updateChrome(); },
  }) as HTMLTextAreaElement;
  const modelSel = h("select", { class: "select composer-model", "aria-label": t("model") }) as HTMLSelectElement;
  modelOptions(modelSel, snap.session?.model ? shortModel(snap.session.model) : (snap.settings.execution.defaultModel || preferredModelRef()));
  modelSel.onchange = async () => {
    const value = modelSel.value;
    try { await api.updateSettings({ execution: { defaultModel: value || "" } }); await refreshSnapshot(); } catch (err) { toast(errorMessage(err), "error"); }
  };
  const fileInput = h("input", { type: "file", multiple: true, class: "hidden", onchange: (ev: Event) => void addFiles((ev.target as HTMLInputElement).files) }) as HTMLInputElement;
  const attachmentsBox = h("div", { class: "composer-attachments" });
  const attachBtn = h("button", { class: "btn btn-ghost btn-icon", title: t("attach"), "aria-label": t("attach"), onclick: () => fileInput.click() }, icon("attach")) as HTMLButtonElement;
  micBtn = h("button", { class: "btn btn-ghost btn-icon", type: "button", title: t("dictationTitle"), "aria-label": t("dictationTitle"), onclick: () => void toggleHexDictation() }, icon("mic")) as HTMLButtonElement;
  const listenBtn = makeVoiceToggleButton();
  dictationEl = h("span", { class: "dictation-status hidden", "aria-live": "polite" });
  sendBtn = h("button", { class: "send-btn", type: "button", title: t("send"), "aria-label": t("send"), onclick: () => void onSendClick() }, icon("send")) as HTMLButtonElement;
  const composer = h("div", { class: "composer" },
    attachmentsBox,
    textarea,
    h("div", { class: "composer-bar" },
      attachBtn, micBtn, listenBtn, modelSel, dictationEl,
      h("span", { class: "spacer" }),
      sendBtn,
    ),
    fileInput,
  );
  composerWrap.append(liveQuestionHost(), composer, h("div", { class: "composer-foot" },
    h("span", { id: "composer-keyhint" }, composerShortcutHint(snap)),
    h("span", { id: "composer-status" }, snap.session?.ephemeral ? t("ephemeralHint") : ""),
  ));
  view.append(strip, composerWrap);
  updateVoiceStrip();

  state.composerCtl = {
    get: () => textarea.value,
    set: (v: string) => { textarea.value = v; autoGrow(textarea); },
    focus: () => textarea.focus(),
    update: updateChrome,
  };

  // Defer until the view is attached to the document (renderMessages queries it by id).
  setTimeout(() => { autoGrow(textarea); updateChrome(); void renderMessages(); }, 0);

  async function addFiles(files: FileList | null): Promise<void> {
    if (!files) return;
    const pending = getPendingAttachments();
    for (const file of Array.from(files).slice(0, 6)) {
      if (file.size > 8 * 1024 * 1024) { toast(`File too large: ${file.name}`, "error"); continue; }
      const isText = file.type.startsWith("text/") || /\.(md|txt|json|csv|log)$/i.test(file.name);
      const isImage = file.type.startsWith("image/");
      let dataBase64: string | undefined;
      if (isText || isImage) dataBase64 = (await fileToBase64(file)).split(",")[1] ?? "";
      pending.push({ id: crypto.randomUUID(), name: file.name, mime: file.type || (isText ? "text/plain" : "application/octet-stream"), sizeBytes: file.size, dataBase64: dataBase64 ?? null });
    }
    state.pendingAttachments = pending;
    renderAttachmentChips();
    updateChrome();
  }
  function renderAttachmentChips(): void {
    const pending = getPendingAttachments();
    attachmentsBox.replaceChildren(...pending.map((a) =>
      h("span", { class: "composer-attachment" }, a.name, h("button", { "aria-label": "Remove " + a.name, onclick: () => { state.pendingAttachments = state.pendingAttachments.filter((x) => x.id !== a.id); renderAttachmentChips(); updateChrome(); } }, icon("close", "icon icon-sm"))),
    ));
  }
  async function onSendClick(): Promise<void> {
    const running = activeTaskForSession();
    if (running) {
      try { await api.cancelLive(running.id); } catch (err) { toast(errorMessage(err), "error"); }
      return;
    }
    if (streamingHere()) {
      const sid = snap.session?.id;
      if (sid) {
        try { await api.cancelGeneration(sid); } catch (err) { toast(errorMessage(err), "error"); }
      }
      return;
    }
    await submit();
  }
  async function submit(): Promise<void> {
    if (sending) return;
    const text = textarea.value.trim();
    const attachments = getPendingAttachments();
    if (!text && attachments.length === 0) return;
    sending = true;
    updateChrome();
    try {
      // One surface: every text message goes through the desktop agent
      // (deterministic intents or the tool-calling planner) so it can both
      // answer and act; if no tool-capable model is available, fall back to
      // plain streaming chat instead of refusing.
      if (isVisualRequest(text) && attachments.length) throw new Error(t("visionAttachments"));
      if (!attachments.length) {
        let started: T.LiveStartResult | undefined;
        try {
          started = await api.startLive(text, snap.session?.id ?? null);
        } catch (liveErr) {
          if (isVisualRequest(text) || !await api.allowsChatFallback(text)) throw liveErr;
        }
        if (started) {
          state.liveSessionId = started.task.sessionId;
          state.tasks[started.task.id] ??= started.task;
          state.liveLog = [];
          state.livePreview = null;
          if (state.dictation.active) { void api.dictationCancel().catch(() => {}); resetDictation(); }
          textarea.value = "";
          autoGrow(textarea);
          state.pendingAttachments = [];
          renderAttachmentChips();
          await loadSession(started.task.sessionId, false);
          await refreshSessions();
          state.composerCtl?.update();
          return;
        }
      }
      const response = await api.sendChat({
        sessionId: snap.session?.id ?? null,
        content: text,
        model: modelSel.value || null,
        ephemeral: snap.settings.execution.ephemeralByDefault,
        attachments: attachments.map((a) => ({ name: a.name, path: a.path ?? null, mime: a.mime, sizeBytes: a.sizeBytes, dataBase64: a.dataBase64 ?? null })),
      });
      if (state.dictation.active) { void api.dictationCancel().catch(() => {}); resetDictation(); }
      textarea.value = "";
      autoGrow(textarea);
      state.pendingAttachments = [];
      renderAttachmentChips();
      if (!snap.session) {
        await loadSession(response.sessionId, false);
      }
      await refreshSessions();
      state.composerCtl?.update();
    } catch (err) {
      toast(errorMessage(err), "error");
    } finally {
      sending = false;
      updateChrome();
      if (!state.confirmation) textarea.focus();
    }
  }
  setTimeout(() => { if (!state.confirmation) textarea.focus(); }, 30);
  return view;
}

function getPendingAttachments(): T.Attachment[] {
  return state.pendingAttachments;
}
function fileToBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(reader.error ?? new Error("read failed"));
    reader.readAsDataURL(file);
  });
}
function autoGrow(textarea: HTMLTextAreaElement): void {
  textarea.style.height = "auto";
  textarea.style.height = Math.min(190, textarea.scrollHeight) + "px";
}

// Cache only sanitized markup and only for the lifetime of a message.
// Streaming text always uses textContent and never enters this cache.
const formattedReplies = new WeakMap<T.ChatMessage, { source: string; html: string }>();
function formattedReply(message: T.ChatMessage): string {
  const source = message.content || "";
  const previous = formattedReplies.get(message);
  if (previous?.source === source) return previous.html;
  const html = renderMarkdown(source);
  formattedReplies.set(message, { source, html });
  return html;
}

async function renderMessages(): Promise<void> {
  const inner = $("#messages-inner");
  if (!inner) return;
  const snap = state.snapshot;
  if (!snap) return;
  const session = snap.session;
  const box = inner.parentElement;
  const follow = !box || inner.dataset.session !== session?.id || nearBottom(box);
  inner.dataset.session = session?.id ?? "";
  inner.replaceChildren();
  if (!session || session.messages.length === 0) {
    const hints: [string, string][] = getLang() === "es"
      ? [["folder", "Busca mi currículum en Descargas"], ["window", "¿Qué ventanas tengo abiertas?"], ["live", "Abre Firefox y busca una receta de tortilla"], ["book", "Enséñame cómo guardar este archivo"]]
      : [["folder", "Find my CV in Downloads"], ["window", "What windows do I have open?"], ["live", "Open Firefox and search for a tortilla recipe"], ["book", "Show me how to save this file"]];
    const needsModel = !session?.model && !snap.settings.execution.defaultModel?.trim() && !preferredModelRef();
    inner.append(h("div", { class: "welcome" },
      brandMarkSvg("welcome-mark"),
      h("h1", {}, t("emptyChatTitle")),
      h("p", {}, needsModel ? t("firstModelHint") : t("emptyChatBody")),
      needsModel ? h("div", { id: "model-setup" },
        h("button", { class: "btn btn-primary", type: "button", onclick: () => {
          state.settingsTab = "models";
          switchView("settings");
          $("#settings-content .btn")?.focus();
        } }, t("setUpModels")),
      ) : null,
      h("button", { class: "launch-overlay", type: "button", onclick: () => void api.toggleOverlay().catch(err => toast(errorMessage(err), "error")) },
        icon("window"), t("tryOverlay"), snap.activeHotkey ? h("kbd", {}, snap.activeHotkey) : null),
      h("div", { class: "hints" }, ...(needsModel ? hints.slice(0, 2) : hints).map(([iconName, text]) => h("button", {
        class: "hint-card", type: "button",
        onclick: () => { state.composerCtl?.set(text); state.composerCtl?.focus(); state.composerCtl?.update(); },
      }, icon(iconName), h("span", {}, text)))),
    ));
    return;
  }
  for (const msg of session.messages) {
    const roleClass = msg.role === "user" ? "user" : msg.role === "assistant" ? "assistant" : "tool";
    const isStreaming = state.streaming?.messageId === msg.id;
    const body = h("div", { class: "msg-body" });
    if (msg.role === "assistant") {
      if (isStreaming) body.textContent = msg.content || "";
      else body.innerHTML = formattedReply(msg);
      body.classList.add("markdown");
    } else {
      body.textContent = msg.content;
    }
    const head = h("div", { class: "msg-head" },
      h("span", { class: "msg-role" }, msg.role),
      msg.model ? h("span", { class: "mono faint" }, shortModel(msg.model)) : null,
      msg.taskId ? h("span", { class: "badge" }, t("live")) : null,
      h("span", { class: "faint" }, formatTime(msg.createdAtUnixMs)),
    );
    const el = h("article", { class: `msg ${roleClass}${isStreaming ? " streaming" : ""}${msg.error ? " error" : ""}`, "data-msg-id": msg.id },
      head, body,
      msg.attachments?.length ? h("div", { class: "msg-attachments" }, ...msg.attachments.map((a) => h("span", { class: "attachment-chip" }, a.name))) : null,
    );
    inner.append(el);
  }
  if (box && follow) box.scrollTop = box.scrollHeight;
}

// ---------------------------------------------------------------------------
// Live view
// ---------------------------------------------------------------------------
function activeLiveTask(): T.TaskInfo | null {
  const tasks = Object.values(state.tasks);
  if (tasks.length === 0) return null;
  const active = tasks.find((t2) => !["completed", "failed", "cancelled"].includes(t2.state));
  return active ?? tasks[tasks.length - 1];
}

function renderLiveView(): HTMLElement {
  const page = h("div", { class: "page", id: "live-page" });
  const inner = h("div", { class: "page-inner" });
  const objective = h("textarea", { class: "textarea", rows: "2", placeholder: t("livePlaceholder"), "aria-label": t("objective") }) as HTMLTextAreaElement;
  const startBtn = h("button", { class: "btn btn-primary", onclick: async () => {
    const text = objective.value.trim();
    if (!text) return;
    startBtn.disabled = true;
    try {
      const res = await api.startLive(text, state.snapshot?.session?.id ?? null);
      state.liveSessionId = res.task.sessionId;
      state.tasks[res.task.id] = res.task;
      state.liveLog = [];
      state.livePreview = null;
      objective.value = "";
      await refreshSessions();
      await renderLiveState();
    } catch (err) { toast(errorMessage(err), "error"); }
    finally { startBtn.disabled = false; }
  } }, t("start"));
  const form = h("div", { class: "panel" },
    h("div", { class: "page-head" }, h("h2", {}, t("liveTitle")), h("p", {}, t("liveHint"))),
    objective,
    h("div", { class: "row" },
      startBtn,
      h("button", { class: "btn btn-danger", onclick: async () => { try { await api.cancelLive(); } catch (err) { toast(errorMessage(err), "error"); } } }, t("stop")),
      h("button", { class: "btn", onclick: async () => { try { state.livePreview = await api.preview(); await renderLiveState(); } catch (err) { toast(errorMessage(err), "error"); } } }, t("preview")),
    ),
    h("div", { class: "hint muted" }, getLang() === "es"
      ? "Mientras Live Mode se ejecuta verás un cursor visible y un rótulo con cada acción dibujados sobre el escritorio; los clics y arrastres dejan un rastro."
      : "While Live Mode runs, a visible agent cursor and an action caption are drawn over your desktop; clicks and drags leave a trail."),
  );
  const statePanel = h("div", { class: "panel", id: "live-state-panel" });
  const logPanel = h("div", { class: "panel", id: "live-log-panel" });
  inner.append(form, statePanel, logPanel);
  page.append(inner);
  setTimeout(() => void renderLiveState(), 0);
  return page;
}

async function renderLiveState(): Promise<void> {
  const statePanel = $("#live-state-panel");
  const logPanel = $("#live-log-panel");
  if (!statePanel || !logPanel) return;
  const task = activeLiveTask();
  if (!task) {
    statePanel.replaceChildren(h("div", { class: "panel-head" }, h("span", { class: "eyebrow" }, t("taskState"))), h("div", { class: "empty-line" }, t("noActiveTask")));
    logPanel.replaceChildren(h("div", { class: "panel-head" }, h("span", { class: "eyebrow" }, t("actionHistory"))), h("div", { class: "empty-line" }, "—"));
    return;
  }
  statePanel.replaceChildren(
    h("div", { class: "panel-head" },
      h("span", { class: "eyebrow" }, t("taskState")),
      h("span", { class: `state-chip ${task.state}` }, stateLabel(task.state)),
      h("span", { class: "spacer" }),
      h("span", { class: "mono faint" }, task.id),
    ),
    h("dl", { class: "kv" },
      h("dt", {}, t("objective")), h("dd", {}, task.objective),
      h("dt", {}, t("steps")), h("dd", {}, String(task.steps)),
      h("dt", {}, t("actions")), h("dd", {}, String(task.actionsExecuted)),
      task.lastError ? h("dt", {}, t("error")) : null, task.lastError ? h("dd", {}, task.lastError) : null,
    ),
    state.livePreview ? h("div", { class: "preview-box" },
      state.livePreview.dataUrl ? h("img", { src: state.livePreview.dataUrl, alt: "Screen preview" }) : h("div", { class: "empty-line", style: "padding:8px" }, state.livePreview.error ?? "No preview"),
    ) : null,
  );
  if (state.liveLog.length === 0) {
    logPanel.replaceChildren(h("div", { class: "panel-head" }, h("span", { class: "eyebrow" }, t("actionHistory"))), h("div", { class: "empty-line" }, "—"));
  } else {
    logPanel.replaceChildren(
      h("div", { class: "panel-head" }, h("span", { class: "eyebrow" }, t("actionHistory"))),
      h("div", { class: "task-timeline" }, ...state.liveLog.map((entry) =>
        h("div", { class: `timeline-item ${entry.ok === true ? "ok" : entry.ok === false ? "fail" : ""}` },
          h("div", { class: "timeline-mark", "aria-hidden": "true" }, entry.kind === "result" ? (entry.ok ? "✓" : "✗") : entry.kind === "proposed" ? "→" : "·"),
          h("div", { class: "timeline-main" },
            h("div", { class: "timeline-title" }, entry.text),
            h("div", { class: "timeline-sub" }, new Date(entry.time).toLocaleTimeString(getLang() === "es" ? "es-ES" : "en-US")),
          ),
          entry.risk ? h("span", { class: `risk risk_${entry.risk}` }, riskLabel(entry.risk)) : h("span"),
        ),
      )),
    );
  }
}

// ---------------------------------------------------------------------------
// Guide panel (main window)
// ---------------------------------------------------------------------------
/** A separate, opt-in visual experiment; does not launch a Live task. */
function renderLocalVisionPanel(): HTMLElement {
  const local = (es: string, en: string) => getLang() === "es" ? es : en;
  const file = h("input", { class: "input", type: "file", accept: "image/png,.png" }) as HTMLInputElement;
  const target = h("input", { class: "input", maxlength: 1024, placeholder: local("Botón Guardar", "Save button") }) as HTMLInputElement;
  const port = h("input", { class: "input", type: "number", min: 1, max: 65535, value: 8081 }) as HTMLInputElement;
  const model = h("input", { class: "input", value: "echo-vision-1", maxlength: 200 }) as HTMLInputElement;
  const result = h("div", { class: "hint", role: "status", "aria-live": "polite" });
  const image = h("img", { alt: local("Imagen seleccionada por ti", "Your selected image") }) as HTMLImageElement;
  const marker = h("span", { class: "local-vision-marker", "aria-hidden": "true", hidden: true }) as HTMLElement;
  const preview = h("div", { class: "local-vision-preview", hidden: true }, image, marker) as HTMLElement;
  const controls = [file, target, port, model];
  const submit = h("button", { class: "btn btn-primary", onclick: async () => {
    const chosen = file.files?.[0];
    const endpoint = Number(port.value);
    const instruction = target.value.trim();
    const alias = model.value.trim();
    if (!chosen || chosen.size > 4 * 1024 * 1024 || !chosen.name.toLowerCase().endsWith(".png") ||
        !instruction || !alias || !Number.isInteger(endpoint) || endpoint < 1 || endpoint > 65535) {
      result.textContent = local("Elige un PNG de hasta 4 MiB, el objetivo, el modelo y un puerto válido.",
        "Select a PNG up to 4 MiB, a target, a model and a valid port.");
      return;
    }
    submit.disabled = true;
    controls.forEach(control => control.disabled = true);
    result.textContent = local("Buscando en el modelo local…", "Locating with the local model…");
    marker.hidden = true;
    preview.hidden = true;
    try {
      const bytes = new Uint8Array(await chosen.arrayBuffer());
      // The Rust adapter validates the PNG bytes and dimensions again.
      const prediction = await api.locateLocalVision(Array.from(bytes), endpoint, alias, instruction);
      if (!prediction.length) throw new Error(local("No se encontró el objetivo.", "No target found."));
      const url = URL.createObjectURL(chosen);
      try {
        image.src = url;
        await image.decode();
        const point = prediction[0].rect;
        const position = localVisionMarker(point.x, point.y, image.naturalWidth, image.naturalHeight);
        if (!position) {
          throw new Error(local("El modelo devolvió un punto no válido.", "The model returned an invalid point."));
        }
        marker.style.left = position.left;
        marker.style.top = position.top;
        marker.hidden = false;
        preview.hidden = false;
        result.textContent = local("Punto estimado", "Estimated point") + ` (${point.x}, ${point.y}) · ` +
          local("Sin clic automático", "No automatic click");
      } finally { URL.revokeObjectURL(url); }
    } catch (err) {
      result.textContent = errorMessage(err);
      image.removeAttribute("src");
    } finally {
      submit.disabled = false;
      controls.forEach(control => control.disabled = false);
    }
  } }, local("Buscar elemento", "Locate element")) as HTMLButtonElement;
  file.addEventListener("change", () => {
    marker.hidden = true;
    preview.hidden = true;
    image.removeAttribute("src");
    result.textContent = "";
  });
  let liveEnabled = false;
  const liveToggle = h("button", { class: "btn btn-sm", disabled: true, "aria-pressed": "false" }) as HTMLButtonElement;
  const updateLiveToggle = () => {
    liveToggle.textContent = liveEnabled ? local("Desactivar guía visual en vivo", "Disable live visual guidance") : local("Activar guía visual en vivo", "Enable live visual guidance");
    liveToggle.setAttribute("aria-pressed", String(liveEnabled));
    liveToggle.disabled = false;
  };
  void api.localVisualLocatorEnabled().then(value => { liveEnabled = value; updateLiveToggle(); }).catch(() => { liveToggle.textContent = local("No disponible", "Unavailable"); });
  liveToggle.onclick = async () => {
    const endpoint = Number(port.value);
    const alias = model.value.trim();
    if (!liveEnabled && (!alias || !Number.isInteger(endpoint) || endpoint < 1 || endpoint > 65535)) return;
    liveToggle.disabled = true;
    try { liveEnabled = await api.configureLocalVisualLocator(liveEnabled ? null : endpoint, alias); }
    catch (err) { result.textContent = errorMessage(err); }
    finally { updateLiveToggle(); }
  };
  return h("div", { class: "panel" },
    h("div", { class: "panel-head" }, h("h3", {}, local("Visión local", "Local vision")), h("span", { class: "badge" }, "127.0.0.1")),
    h("p", { class: "hint" }, local(
      "Prueba Echo Vision con un PNG elegido por ti. Necesitas un llama-server en este equipo. No se captura el escritorio ni se hace clic, y la imagen se envía solo al puerto local seleccionado.",
      "Try Echo Vision with a PNG you choose. A local llama-server is required. No desktop capture or click occurs; the image is sent only to your selected loopback port.")),
    field(local("Imagen PNG (máx. 4 MiB)", "PNG image (max. 4 MiB)"), file),
    field(local("Elemento a localizar", "Element to locate"), target),
    h("div", { class: "form-grid" }, field(local("Puerto local", "Local port"), port), field(local("Alias del modelo", "Model alias"), model)),
    h("div", { class: "row" }, submit, result), preview,
    h("hr", { class: "divider" }),
    h("p", { class: "hint" }, local("Opcional. Durante esta sesión, permite al agente marcar un elemento visible si se lo pides. Captura solo al utilizar la herramienta y envía la imagen al servidor local; nunca hace clic a partir de esa predicción.", "Optional. For this session, lets the agent highlight a visible element when asked. Captures only when that tool runs and sends the image to the local server; never clicks from this prediction.")),
    h("div", { class: "row" }, liveToggle),
  );
}

function renderGuidePanel(): HTMLElement {
  const page = h("div", { class: "page" });
  const inner = h("div", { class: "page-inner" });
  const readiness = state.snapshot?.guideReadiness;
  const blocked = readiness === "unavailable";
  const hint = blocked ? t("guideUnavailable")
    : readiness === "accessible_only" ? t("guideAccessibleOnly")
    : readiness === "limited_capture" ? t("guideLimitedCapture")
    : "";
  const describedBy = hint ? "guide-readiness" : null;
  const input = h("input", {
    id: "guide-instruction", class: "input", placeholder: t("guidePlaceholder"),
    "aria-label": t("guidePlaceholder"), "aria-describedby": describedBy, disabled: blocked,
  }) as HTMLInputElement;
  const startBtn = h("button", {
    class: "btn btn-primary", disabled: blocked, "aria-describedby": describedBy,
    onclick: async () => {
      const text = input.value.trim();
      if (blocked || !text) return;
      startBtn.disabled = true;
      try {
        const res = await api.startGuide(text);
        state.guide = res.guide;
        input.value = "";
        renderView();
      } catch (err) { toast(errorMessage(err), "error"); }
      finally { startBtn.disabled = false; }
    },
  }, t("guideStart"));
  input.addEventListener("keydown", (ev) => { if (ev.key === "Enter") startBtn.click(); });
  inner.append(
    h("div", { class: "panel" },
      h("div", { class: "page-head" }, h("h2", {}, t("guideTitle")), h("p", {}, t("guideHint"))),
      hint ? h("p", { id: "guide-readiness", class: "hint", role: "status" }, hint) : null,
      h("div", { class: "row" }, input, startBtn),
    ),
  );
  const guide = state.guide;
  if (!guide) {
    inner.append(h("div", { class: "panel" }, h("div", { class: "empty-line" }, t("noGuide"))));
  } else {
    const steps = h("div", {}, ...guide.steps.map((s) =>
      h("div", { class: `guide-step${s.index === guide.currentStep && guide.active ? " current" : ""}${s.completed ? " done" : ""}${s.stale ? " stale" : ""}` },
        h("span", { class: "n" }, String(s.index + 1)),
        h("div", { class: "col", style: "gap:2px" },
          h("div", { class: "g-text" }, s.text),
          h("div", { class: "mono faint" }, `${s.shape} · ${s.rect.width}×${s.rect.height} @ ${s.rect.x},${s.rect.y}${s.monitorId != null ? ` · monitor ${s.monitorId}` : ""}${s.stale ? " · stale" : ""}`),
        ),
      ),
    ));
    inner.append(h("div", { class: "panel" },
      h("div", { class: "panel-head" },
        h("span", { class: "eyebrow" }, t("guideStepOf", { a: Math.min(guide.currentStep + 1, guide.steps.length), b: guide.steps.length })),
        h("span", { class: "spacer" }),
        h("button", { class: "btn btn-sm btn-primary", disabled: !guide.active, onclick: async () => { try { await api.advanceGuide(); const s = await api.snapshot(); state.guide = s.guide ?? null; renderView(); } catch (err) { toast(errorMessage(err), "error"); } } }, t("guideNext")),
        h("button", { class: "btn btn-sm btn-danger", onclick: async () => { try { await api.stopGuide(); state.guide = null; renderView(); } catch (err) { toast(errorMessage(err), "error"); } } }, t("guideStop")),
      ),
      steps,
    ));
  }
  inner.append(renderLocalVisionPanel());
  page.append(inner);
  return page;
}

// ---------------------------------------------------------------------------
// Code view
// ---------------------------------------------------------------------------
function renderCodeView(): HTMLElement {
  const page = h("div", { class: "page" });
  const inner = h("div", { class: "page-inner" });
  const code = state.code;
  const urlInput = h("input", { class: "input", "aria-label": t("codeBaseUrl"), placeholder: "http://127.0.0.1:4096 (empty = env/discovery)", value: code.status?.baseUrl ?? "" }) as HTMLInputElement;
  const pwInput = h("input", { class: "input", type: "password", "aria-label": t("codePassword"), placeholder: t("codePassword") }) as HTMLInputElement;
  const connectBtn = h("button", { class: "btn btn-primary", onclick: async () => {
    connectBtn.disabled = true;
    try {
      const status = await api.opencodeConnect({ url: urlInput.value.trim() || null, password: pwInput.value || null, directory: null });
      state.code.status = status;
      code.sessions = await api.opencodeSessions().catch((err) => {
        toast(errorMessage(err), "error");
        return code.sessions;
      });
      code.agents = await api.opencodeAgents().catch(() => []);
      code.models = await api.opencodeModels().catch(() => []);
      renderView();
      toast(t("codeAvailable"), "ok");
    } catch (err) { toast(errorMessage(err), "error"); }
    finally { connectBtn.disabled = false; }
  } }, t("codeConnect"));
  const statusLine = code.status?.available
    ? h("span", { class: "badge badge-ok" }, "● " + t("codeAvailable"))
    : h("span", { class: "badge" }, "○ " + t("codeUnavailable"));
  inner.append(
    h("div", { class: "panel" },
      h("div", { class: "page-head" }, h("h2", {}, t("codeTitle")), h("p", {}, t("codeHint"))),
      h("div", { class: "row" }, statusLine, h("span", { class: "muted truncate" }, code.status?.detail ?? "")),
      h("div", { class: "form-grid" },
        field(t("codeBaseUrl"), urlInput),
        field(t("codePassword"), pwInput),
      ),
      h("div", { class: "row" }, connectBtn, code.status?.cliVersion ? h("span", { class: "badge" }, `CLI ${code.status.cliVersion}`) : null),
    ),
  );
  if (!code.status?.available) {
    inner.append(h("div", { class: "panel" }, h("div", { class: "empty-line" }, t("codeNoServer"))));
    page.append(inner);
    return page;
  }
  // sessions column
  const sessionList = h("div", { class: "col", style: "gap:2px" });
  const refreshSessionsBtn = h("button", { class: "btn btn-sm", onclick: async () => { try { code.sessions = await api.opencodeSessions(); renderView(); } catch (err) { toast(errorMessage(err), "error"); } } }, t("refresh"));
  sessionList.append(
    h("div", { class: "row" }, h("span", { class: "eyebrow" }, "Sessions"), h("span", { class: "spacer" }), refreshSessionsBtn),
    ...code.sessions.map((s) => h("button", { class: `code-session${s.id === code.activeSessionId ? " active" : ""}`, onclick: async () => {
      code.activeSessionId = s.id;
      code.entries = [];
      try { const msgs = await api.opencodeMessages(s.id); code.entries = msgs.map((m) => ({ id: m.id, role: m.role, text: m.text })); } catch (err) { toast(errorMessage(err), "error"); }
      renderView();
    } }, h("span", { class: "truncate" }, s.title || s.id), h("span", { class: "mono faint" }, s.id.slice(0, 12)))),
    h("button", { class: "btn btn-sm", onclick: async () => {
      try { const s = await api.opencodeCreateSession(null); code.sessions.unshift(s); code.activeSessionId = s.id; code.entries = []; renderView(); } catch (err) { toast(errorMessage(err), "error"); }
    } }, "+ " + t("codeNewSession")),
  );
  // model/agent pickers
  const agentSel = h("select", { class: "select", "aria-label": t("codeAgents") }) as HTMLSelectElement;
  agentSel.append(h("option", { value: "" }, t("codeAgents") + " (default)"));
  for (const a of code.agents) {
    // OpenCode V2 expects the agent id (e.g. "plan"), not its display name.
    const agentValue = a.id || a.name;
    const o = h("option", { value: agentValue }, `${a.name}${a.mode ? ` (${a.mode})` : ""}`);
    if (agentValue === code.agent) o.selected = true;
    agentSel.append(o);
  }
  agentSel.onchange = () => { code.agent = agentSel.value; };
  const modelSel = h("select", { class: "select", "aria-label": t("codeModel") }) as HTMLSelectElement;
  modelSel.append(h("option", { value: "" }, t("codeModel") + " (default)"));
  for (const m of code.models) {
    const value = `${m.providerId}/${m.modelId}`;
    const o = h("option", { value }, `${value}${m.free ? " [free]" : ""}`);
    if (m.providerId === code.providerId && m.modelId === code.modelId) o.selected = true;
    modelSel.append(o);
  }
  modelSel.onchange = () => { const [p, m] = modelSel.value.split("/"); code.providerId = p ?? ""; code.modelId = m ?? ""; };
  const promptInput = h("textarea", { class: "textarea", rows: "3", "aria-label": t("codePromptPlaceholder"), placeholder: t("codePromptPlaceholder") }) as HTMLTextAreaElement;
  const sendBtn = h("button", { class: "btn btn-primary", onclick: async () => {
    const text = promptInput.value.trim();
    if (!text || !code.activeSessionId) { toast(code.activeSessionId ? "Prompt is empty" : t("codeNewSession"), "error"); return; }
    sendBtn.disabled = true;
    try {
      await api.opencodePrompt({ sessionId: code.activeSessionId, text, providerId: code.providerId || null, modelId: code.modelId || null, agent: code.agent || null });
      code.entries.push({ id: crypto.randomUUID(), role: "user", text });
      promptInput.value = "";
      renderCodeStream();
    } catch (err) { toast(errorMessage(err), "error"); }
    finally { sendBtn.disabled = false; }
  } }, t("codeSend"));
  const right = h("div", { class: "col", style: "gap:10px" },
    h("div", { class: "row" }, modelSel, agentSel,
      h("button", { class: "btn btn-sm", disabled: !code.activeSessionId, onclick: async () => { if (!code.activeSessionId) return; try { await api.opencodeInterrupt(code.activeSessionId); toast("Interrupt sent", "ok"); } catch (err) { toast(errorMessage(err), "error"); } } }, t("codeInterrupt")),
    ),
    h("div", { class: "code-stream", id: "code-stream" }),
    promptInput,
    h("div", { class: "row" }, sendBtn),
  );
  inner.append(h("div", { class: "code-grid" }, h("div", { class: "panel", style: "gap:4px" }, sessionList), h("div", { class: "panel" }, right)));
  page.append(inner);
  setTimeout(() => renderCodeStream(), 0);
  return page;
}

function renderCodeStream(): void {
  const box = $("#code-stream");
  if (!box) return;
  const entries = state.code.entries;
  if (entries.length === 0) {
    box.textContent = state.code.activeSessionId ? t("codeStream") + " —" : t("codeNewSession");
    return;
  }
  box.replaceChildren(...entries.map((e) =>
    h("div", { class: `code-msg ${e.role}` }, h("span", { class: "who" }, e.role), h("span", {}, e.text)),
  ));
  box.scrollTop = box.scrollHeight;
}

function handleOpenCodeEvent(payload: unknown): void {
  const code = state.code;
  const raw = payload as { type?: string; data?: any };
  if (!raw || typeof raw !== "object") return;
  const type = raw.type ?? "";
  const data = raw.data ?? {};
  if (!code.activeSessionId && data.sessionID) return;
  if (data.sessionID && code.activeSessionId && data.sessionID !== code.activeSessionId) return;
  if (type === "session.text.delta") {
    const msgId = data.assistantMessageID ?? "assistant";
    let entry = code.entries.find((e) => e.id === msgId);
    if (!entry) { entry = { id: msgId, role: "assistant", text: "" }; code.entries.push(entry); }
    entry.text += data.delta ?? "";
    if (state.view === "code") renderCodeStream();
  } else if (type === "session.tool.called") {
    code.entries.push({ id: `tool-${data.id ?? crypto.randomUUID()}`, role: "tool", text: `tool: ${data.input ?? JSON.stringify(data.input ?? {})}` });
    if (state.view === "code") renderCodeStream();
  } else if (type === "session.execution.succeeded" || type === "session.idle") {
    if (state.view === "code") renderCodeStream();
  } else if (type === "session.execution.failed") {
    toast(`OpenCode: ${data.error?.message ?? "execution failed"}`, "error");
  } else if (type === "permission.asked") {
    toast(`OpenCode asks permission: ${data.message ?? data.action ?? "action"} (${data.action ?? ""})`, "info");
  }
}

// ---------------------------------------------------------------------------
// Settings view
// ---------------------------------------------------------------------------
const KIND_OPTIONS: [string, string][] = [
  ["open_code", "OpenCode (local service)"], ["ollama", "Ollama"], ["llama_cpp", "llama.cpp"], ["lm_studio", "LM Studio"], ["vllm", "vLLM"],
  ["open_ai_compatible", "OpenAI-compatible"], ["open_ai", "OpenAI"], ["anthropic", "Anthropic"],
  ["google", "Google Gemini"], ["open_router", "OpenRouter"], ["deep_seek", "DeepSeek"], ["open_code_zen", "OpenCode Zen"],
];

function renderSettingsView(): HTMLElement {
  const snap = state.snapshot!;
  const exec = snap.settings.execution;
  const voice = snap.settings.voice;
  const page = h("div", { class: "page" });
  const tabs: [string, string][] = [
    ["general", t("tabGeneral")], ["models", t("tabModels")], ["voice", t("tabVoice")],
    ["permissions", t("tabPermissions")], ["data", t("tabData")],
    ["accessibility", t("tabAccessibility")], ["doctor", t("tabDoctor")],
  ];
  const tabBar = h("div", { class: "settings-tabs", role: "tablist", "aria-label": t("settingsTitle") }, ...tabs.map(([id, label]) =>
    h("button", { class: `settings-tab${state.settingsTab === id ? " active" : ""}`, role: "tab", "aria-selected": state.settingsTab === id ? "true" : "false", onclick: () => { state.settingsTab = id; renderView(); } }, label),
  ));
  const content = h("div", { class: "settings-content", id: "settings-content" });
  page.append(h("div", { class: "page-inner", style: "max-width:1080px" }, h("div", { class: "page-head" }, h("h2", {}, t("settingsTitle")), h("p", {}, t("validConfig"))), h("div", { class: "settings-layout" }, tabBar, content)));
  const build = (): void => {
    content.replaceChildren();
    switch (state.settingsTab) {
      case "general": content.append(...settingsGeneral(exec)); break;
      case "models": content.append(...settingsModels()); break;
      case "voice": content.append(...settingsVoice(voice)); break;
      case "permissions": content.append(...settingsPermissions()); break;
      case "data": content.append(...settingsData()); break;
      case "accessibility": content.append(...settingsAccessibility(exec)); break;
      case "doctor": content.append(...settingsDoctor()); break;
    }
  };
  build();
  (page as any).__rebuildSettings = build;
  return page;
}

async function refreshModelsUI(): Promise<void> {
  try { state.models = await api.listModels(true); state.snapshot = await api.snapshot(); renderSidebar(); (document.querySelector("#settings-content") && (window as any).__noop)?.(); if (state.view === "settings") renderView(); } catch (err) { toast(errorMessage(err), "error"); }
}

async function saveExecution(patch: Partial<T.ExecutionSettings>): Promise<boolean> {
  const changesShortcut = patch.hotkey !== undefined && patch.hotkey !== state.snapshot?.settings.execution.hotkey;
  try {
    const result = await api.updateSettings({ execution: patch });
    state.snapshot!.settings = result.settings;
    state.snapshot!.hotkeyRegistered = result.hotkeyRegistered;
    state.snapshot!.hotkeyError = result.hotkeyError;
    applyAppearance();
    await refreshSnapshot();
    if (changesShortcut && !result.hotkeyRegistered) {
      toast(t("hotkeySaveFailed") + (result.hotkeyError ? ` ${result.hotkeyError}` : ""), "error");
      return false;
    }
    toast(t("saved"), "ok");
    return true;
  } catch (err) {
    toast((changesShortcut ? t("hotkeySaveFailed") + " " : "") + errorMessage(err), "error");
    return false;
  }
}
async function saveVoice(patch: Partial<T.VoiceSettings>): Promise<boolean> {
  try {
    const result = await api.updateSettings({ voice: patch });
    state.snapshot!.settings = result.settings;
    await refreshSnapshot();
    toast(t("saved"), "ok");
    return true;
  } catch (err) { toast(errorMessage(err), "error"); return false; }
}

let fieldSeq = 0;
function field(label: string, control: HTMLElement, hint?: string): HTMLElement {
  // Associate labels with their form control for screen readers (the control
  // may be wrapped in a layout container such as .scale-row).
  const target = (control.matches?.("input, select, textarea")
    ? control
    : (control.querySelector?.("input, select, textarea") as HTMLElement | null)) as HTMLElement | null;
  if (!target) {
    return h("div", { class: "field" }, h("label", {}, label), control, hint ? h("span", { class: "hint" }, hint) : null);
  }
  if (!target.id) target.id = `field-${++fieldSeq}`;
  return h("div", { class: "field" }, h("label", { for: target.id }, label), control, hint ? h("span", { class: "hint" }, hint) : null);
}
function checkboxRow(label: string, checked: boolean, onChange: (v: boolean) => void, hint?: string): HTMLElement {
  return h("div", { class: "field" }, h("label", { class: "checkbox-row" },
    h("input", { type: "checkbox", checked, onchange: (e: Event) => onChange((e.target as HTMLInputElement).checked) }),
    h("span", {}, label),
  ), hint ? h("span", { class: "hint" }, hint) : null);
}
function selectOf(options: [string, string][], value: string, onChange: (v: string) => void): HTMLSelectElement {
  const sel = h("select", { class: "select", onchange: (e: Event) => onChange((e.target as HTMLSelectElement).value) }) as HTMLSelectElement;
  for (const [val, label] of options) sel.append(h("option", { value: val, selected: val === value }, label));
  return sel;
}

function settingsGeneral(exec: T.ExecutionSettings): HTMLElement[] {
  const hotkey = state.snapshot?.hotkeySupported === false
    ? null
    : h("input", { class: "input", value: exec.hotkey }) as HTMLInputElement;
  const defaultModelSel = h("select", { class: "select" }) as HTMLSelectElement;
  modelOptions(defaultModelSel, exec.defaultModel ?? "");
  const profileSel = selectOf([
    ["offline", t("profileOffline") + " — " + t("profileOfflineHint")],
    ["free", t("profileFree") + " — local + free models"],
    ["private_cloud", t("profilePrivate") + " — authorized providers"],
    ["hybrid", t("profileHybrid") + " — local perception, remote reasoning"],
  ], exec.profile, () => undefined);
  const save = h("button", { class: "btn btn-primary", onclick: async () => {
    const ok = await saveExecution({
      profile: profileSel.value as T.ExecutionSettings["profile"],
      defaultModel: defaultModelSel.value || "",
      ...(hotkey && hotkey.value.trim() !== exec.hotkey ? { hotkey: hotkey.value.trim() } : {}),
    });
    if (ok) renderView();
  } }, t("save"));
  return [
    h("div", { class: "panel" },
      h("div", { class: "panel-head" }, h("span", { class: "eyebrow" }, t("tabGeneral"))),
      h("div", { class: "form-grid" },
        field(t("profile"), profileSel),
        field(t("defaultModel"), defaultModelSel),
        hotkey
          ? field(t("hotkey"), hotkey, (state.snapshot?.activeHotkey ? t("shortcutActive", { key: state.snapshot.activeHotkey }) : t("hotkeyHint")) + (overlayShortcut() ? "" : " " + t("hotkeyUnavailable")))
          : h("div", { class: "field", id: "shortcut-unavailable" },
              h("strong", {}, t("hotkey")), h("span", { class: "hint" }, t("hotkeyUnsupported"))),
      ),
      state.snapshot?.platform?.platform?.toLowerCase().startsWith("win")
        ? h("p", { class: "hint muted" }, state.snapshot.globalStopKey
          ? t("stopKeyActive", { key: state.snapshot.globalStopKey }) : t("stopKeyBusy"))
        : null,
      checkboxRow(t("ephemeralDefault"), exec.ephemeralByDefault, (v) => void saveExecution({ ephemeralByDefault: v }), t("ephemeralHint")),
      checkboxRow(t("memory"), exec.memoryEnabled, (v) => void saveExecution({ memoryEnabled: v }), t("memoryHint")),
      checkboxRow(t("autostart"), exec.autostart, (v) => void saveExecution({ autostart: v })),
      checkboxRow(getLang() === "es" ? "Interrumpir si uso el ratón o el teclado" : "Interrupt if I use the mouse or keyboard", exec.yieldOnPointerMovement ?? false, (v) => void saveExecution({ yieldOnPointerMovement: v }),
        getLang() === "es" ? "Desactivado por defecto: el agente sigue trabajando mientras tú mueves el ratón o escribes. Si se activa, cancela la planificación al detectar entrada." : "Off by default: the agent keeps working while you move the mouse or type. When enabled, planning stops on detected input."),
      h("div", { class: "row" }, save),
    ),
    h("div", { class: "panel" },
      h("div", { class: "panel-head" }, h("span", { class: "eyebrow" }, "Paths")),
      h("dl", { class: "kv" },
        h("dt", {}, t("configPath")), h("dd", { class: "mono" }, state.snapshot!.settings.configPath),
        h("dt", {}, t("storagePath")), h("dd", { class: "mono" }, state.snapshot!.settings.dataDir),
        h("dt", {}, t("version")), h("dd", { class: "mono" }, state.snapshot!.version),
      ),
      h("div", { class: "muted", style: "font-size:0.9em" }, `Backend: ${state.snapshot!.settings.platform.platform} · ${state.snapshot!.settings.platform.backend} — accessibility: ${state.snapshot!.settings.platform.accessibilityTree}, input: ${state.snapshot!.settings.platform.inputInjection}, capture: ${state.snapshot!.settings.platform.screenCapture}`),
    ),
    h("div", { class: "panel" },
      h("div", { class: "panel-head" }, h("span", { class: "eyebrow" }, getLang() === "es" ? "Herramientas" : "Tools")),
      h("p", { class: "muted", style: "margin:0" }, getLang() === "es"
        ? "El asistente principal ya ejecuta acciones, muestra guías visuales y habla con OpenCode. Paneles avanzados:"
        : "The main assistant already executes actions, shows visual guides and talks to OpenCode. Advanced panels:"),
      h("div", { class: "row" },
        h("button", { class: "btn", id: "open-guide-panel", onclick: () => switchView("guide") }, t("guideTitle")),
        h("button", { class: "btn", id: "open-code-panel", onclick: () => switchView("code") }, t("codeTitle")),
      ),
    ),
  ];
}

async function reloadAfterProviderChange(): Promise<void> {
  try {
    state.snapshot = await api.snapshot();
    state.models = state.snapshot.models;
    state.sessions = state.snapshot.sessions;
    renderSidebar();
    renderTopbar();
    if (state.view === "settings") renderView();
  } catch (err) { toast(errorMessage(err), "error"); }
}

let opencodeOAuth: { integrationId: string; attemptId: string; url: string; instructions: string; status: string; message?: string | null } | null = null;
let opencodeOAuthTimer: number | null = null;
let opencodeAccountsLoading = false;

function openCodeLang(es: string, en: string): string {
  return getLang() === "es" ? es : en;
}

function renderOpenCodeAccountsHost(): void {
  const host = document.getElementById("opencode-accounts-host");
  if (host) renderOpenCodeAccountsInto(host);
}

async function refreshOpenCodeAccountsPanel(): Promise<void> {
  if (opencodeAccountsLoading) return;
  opencodeAccountsLoading = true;
  try {
    state.opencodeAccounts = await api.opencodeAccounts();
    state.opencodeAccountsError = null;
  } catch (err) {
    state.opencodeAccounts = null;
    state.opencodeAccountsError = errorMessage(err);
  } finally {
    opencodeAccountsLoading = false;
  }
  renderOpenCodeAccountsHost();
}

function clearOpenCodeOAuth(): void {
  if (opencodeOAuthTimer !== null) { window.clearTimeout(opencodeOAuthTimer); opencodeOAuthTimer = null; }
  opencodeOAuth = null;
}

function confirmRemoveOpenCodeCredential(cred: T.OpenCodeCredential): void {
  const content = h("div", {},
    h("div", { class: "modal-head" }, h("h2", {}, openCodeLang("Quitar cuenta de OpenCode", "Remove OpenCode account"))),
    h("p", {}, openCodeLang("Se eliminará la credencial guardada en OpenCode: ", "The credential stored in OpenCode will be removed: ") + (cred.label || cred.id) + " (" + cred.integrationId + ")."),
    h("div", { class: "modal-actions" },
      h("button", { class: "btn", onclick: () => closeModal() }, openCodeLang("Cancelar", "Cancel")),
      h("button", { class: "btn btn-danger", onclick: async () => {
        closeModal();
        try {
          state.opencodeAccounts = await api.opencodeRemoveCredential(cred.id);
          toast(openCodeLang("Credencial eliminada", "Credential removed"), "ok");
          await refreshModelsUI();
          await refreshOpenCodeAccountsPanel();
        } catch (err) { toast(errorMessage(err), "error"); }
      } }, openCodeLang("Quitar", "Remove")),
    ),
  );
  showModal(content);
}

async function startOpenCodeOAuth(): Promise<void> {
  clearOpenCodeOAuth();
  try {
    const attempt = await api.opencodeStartOAuth("opencode", "device", "OpenCode account");
    opencodeOAuth = {
      integrationId: "opencode",
      attemptId: attempt.attemptId,
      url: attempt.url,
      instructions: attempt.instructions ?? "",
      status: "pending",
      message: null,
    };
    renderOpenCodeAccountsHost();
    scheduleOpenCodeOAuthPoll();
  } catch (err) { toast(errorMessage(err), "error"); }
}

function scheduleOpenCodeOAuthPoll(): void {
  if (opencodeOAuthTimer !== null) window.clearTimeout(opencodeOAuthTimer);
  opencodeOAuthTimer = window.setTimeout(async () => {
    opencodeOAuthTimer = null;
    const active = opencodeOAuth;
    if (!active) return;
    try {
      const status = await api.opencodeOAuthStatus(active.integrationId, active.attemptId);
      if (opencodeOAuth !== active) return;
      active.status = status.status;
      active.message = status.message ?? null;
      renderOpenCodeAccountsHost();
      if (status.status === "pending") { scheduleOpenCodeOAuthPoll(); return; }
      if (status.status === "complete") {
        clearOpenCodeOAuth();
        toast(openCodeLang("Cuenta de OpenCode vinculada", "OpenCode account linked"), "ok");
        await refreshModelsUI();
        await refreshOpenCodeAccountsPanel();
      }
    } catch (err) {
      if (opencodeOAuth === active) {
        active.status = "failed";
        active.message = errorMessage(err);
        renderOpenCodeAccountsHost();
      }
    }
  }, 2000);
}

async function cancelOpenCodeOAuth(): Promise<void> {
  const active = opencodeOAuth;
  clearOpenCodeOAuth();
  if (active) {
    try { await api.opencodeCancelOAuth(active.integrationId, active.attemptId); } catch { /* attempt may already be gone */ }
  }
  renderOpenCodeAccountsHost();
}

function renderOpenCodeAccountsInto(host: HTMLElement): void {
  host.replaceChildren();
  host.append(h("div", { class: "panel-head" },
    h("span", { class: "eyebrow" }, openCodeLang("Cuenta de OpenCode / OpenCode Go", "OpenCode / OpenCode Go account")),
    h("span", { class: "spacer" }),
    h("button", { class: "btn btn-sm", onclick: () => void refreshOpenCodeAccountsPanel() }, icon("refresh", "icon icon-sm"), h("span", {}, openCodeLang("Actualizar", "Refresh"))),
  ));
  host.append(h("div", { class: "hint muted" }, openCodeLang(
    "Vincula tu cuenta de OpenCode o tu suscripción OpenCode Go mediante el servicio local de OpenCode. La API key se envía una sola vez al servicio local y la guarda OpenCode; OpenDive no la almacena ni la muestra. Tras vincular, pulsa Discover para cargar los modelos de Go (p. ej. opencode/opencode-go/muse-ember-1.1-free).",
    "Link your OpenCode account or OpenCode Go subscription through the local OpenCode service. The API key is sent once to the local service and stored by OpenCode; OpenDive never stores or displays it. After linking, click Discover to load Go models (e.g. opencode/opencode-go/muse-ember-1.1-free).",
  )));
  if (state.opencodeAccountsError) {
    host.append(
      h("div", { class: "hint", style: "color: var(--danger)" }, state.opencodeAccountsError),
      h("div", { class: "hint muted" }, openCodeLang(
        "Conecta el servicio OpenCode en la vista Code o ejecuta 'opencode serve' y pulsa Refresh.",
        "Connect the OpenCode service in the Code view or run 'opencode serve', then click Refresh.",
      )),
    );
    return;
  }
  const accounts = state.opencodeAccounts;
  if (!accounts) {
    host.append(h("div", { class: "hint muted" }, openCodeLang("Pulsa Actualizar para comprobar las cuentas de OpenCode.", "Click Refresh to check OpenCode accounts.")));
    return;
  }
  for (const integration of accounts.integrations) {
    const isGo = integration.id === "opencode-go";
    const creds = accounts.credentials.filter((c) => c.integrationId === integration.id);
    const section = h("div", { class: "col", style: "gap:8px; padding:10px 0; border-top:1px solid var(--border-subtle)" },
      h("div", { class: "row", style: "gap:8px; align-items:center" },
        h("strong", {}, isGo ? "OpenCode Go" : openCodeLang("Cuenta OpenCode", "OpenCode account")),
        h("span", { class: `badge${creds.length ? " badge-ok" : ""}` }, creds.length
          ? openCodeLang("vinculada", "linked")
          : openCodeLang("sin vincular", "not linked")),
      ),
      h("div", { class: "hint muted" }, isGo
        ? openCodeLang(
            "Suscripción OpenCode Go (API key de opencode.ai/console). Incluye modelos gratuitos de Go como Muse Ember.",
            "OpenCode Go subscription (API key from opencode.ai/console). Includes free Go models such as Muse Ember.",
          )
        : openCodeLang(
            "Inicia sesión con tu cuenta de OpenCode (flujo de dispositivo) o vincula una API key.",
            "Sign in with your OpenCode account (device flow) or link an API key.",
          )),
      ...creds.map((cred) => h("div", { class: "row", style: "gap:8px; align-items:center; flex-wrap:wrap" },
        h("span", { class: "mono" }, cred.label || cred.id),
        cred.kind ? h("span", { class: "badge" }, cred.kind) : null,
        cred.active ? h("span", { class: "badge badge-ok" }, openCodeLang("activa", "active")) : null,
        h("span", { class: "spacer" }),
        !cred.active ? h("button", { class: "btn btn-sm", onclick: async (ev: Event) => {
          const btn = ev.currentTarget as HTMLButtonElement;
          btn.disabled = true;
          try {
            state.opencodeAccounts = await api.opencodeActivateCredential(cred.id);
            toast(openCodeLang("Cuenta activa cambiada", "Active account switched"), "ok");
            await refreshModelsUI();
            await refreshOpenCodeAccountsPanel();
          } catch (err) { toast(errorMessage(err), "error"); btn.disabled = false; }
        } }, openCodeLang("Usar", "Use")) : null,
        h("button", { class: "btn btn-sm btn-danger", onclick: () => confirmRemoveOpenCodeCredential(cred) }, openCodeLang("Quitar", "Remove")),
      )),
    );
    if (isGo) {
      const labelInput = h("input", { class: "input", value: "", placeholder: "OpenCode Go", autocomplete: "off" }) as HTMLInputElement;
      const keyInput = h("input", { class: "input", type: "password", value: "", placeholder: "sk-…", autocomplete: "off" }) as HTMLInputElement;
      const connectBtn = h("button", { class: "btn btn-primary btn-sm", onclick: async () => {
        const key = keyInput.value.trim();
        if (!key) {
          toast(openCodeLang("Introduce una API key de OpenCode Go", "Enter an OpenCode Go API key"), "error");
          keyInput.focus();
          return;
        }
        connectBtn.disabled = true;
        try {
          state.opencodeAccounts = await api.opencodeConnectKey("opencode-go", key, labelInput.value.trim() || null);
          keyInput.value = "";
          toast(openCodeLang("OpenCode Go vinculado", "OpenCode Go linked"), "ok");
          await refreshModelsUI();
          await refreshOpenCodeAccountsPanel();
        } catch (err) { toast(errorMessage(err), "error"); connectBtn.disabled = false; }
      } }, openCodeLang("Vincular OpenCode Go", "Link OpenCode Go"));
      section.append(
        h("div", { class: "form-grid" },
          field(openCodeLang("Etiqueta", "Label"), labelInput),
          field(openCodeLang("API key de OpenCode Go", "OpenCode Go API key"), keyInput),
        ),
        h("div", { class: "row", style: "gap:8px; flex-wrap:wrap; align-items:center" },
          connectBtn,
          h("button", { class: "btn btn-sm", onclick: () => void api.openPath("https://opencode.ai/console").catch((err) => toast(errorMessage(err), "error")) }, openCodeLang("Abrir opencode.ai/console", "Open opencode.ai/console")),
        ),
      );
    }
    if (integration.id === "opencode") {
      const oauthMethod = integration.methods.find((method) => method.type === "oauth" && method.id === "device");
      if (oauthMethod) {
        if (opencodeOAuth && opencodeOAuth.integrationId === "opencode") {
          const active = opencodeOAuth;
          const statusLine = active.status === "pending"
            ? openCodeLang("Esperando aprobación en el navegador…", "Waiting for browser approval…")
            : active.status === "complete"
              ? openCodeLang("Cuenta vinculada.", "Account linked.")
              : (active.message || active.status);
          section.append(h("div", { class: "col", style: "gap:6px; padding:8px; border:1px solid var(--border); border-radius: var(--radius)" },
            h("div", { class: "hint" }, statusLine),
            active.instructions ? h("div", { class: "mono", style: "user-select:text" }, active.instructions) : null,
            h("div", { class: "row", style: "gap:8px; flex-wrap:wrap" },
              h("button", { class: "btn btn-sm", onclick: () => void api.openPath(active.url).catch((err) => toast(errorMessage(err), "error")) }, openCodeLang("Abrir en el navegador", "Open in browser")),
              active.status === "pending" ? h("button", { class: "btn btn-sm", onclick: () => void cancelOpenCodeOAuth() }, openCodeLang("Cancelar", "Cancel")) : null,
              active.status !== "pending" ? h("button", { class: "btn btn-sm", onclick: () => { clearOpenCodeOAuth(); renderOpenCodeAccountsHost(); } }, openCodeLang("Cerrar", "Close")) : null,
            ),
          ));
        } else {
          section.append(h("div", { class: "row", style: "gap:8px; flex-wrap:wrap" },
            h("button", { class: "btn btn-sm", onclick: () => void startOpenCodeOAuth() }, openCodeLang("Iniciar sesión con OpenCode", "Sign in with OpenCode")),
          ));
        }
      }
    }
    host.append(section);
  }
  host.append(h("div", { class: "hint muted" }, openCodeLang(
    "Modelos gratuitos de OpenCode Go disponibles tras vincular: opencode/opencode-go/muse-ember-1.1-free, subq-savant-1.4-free, beam-contributor… Selecciónalos en el selector de modelo o en Code Mode.",
    "Free OpenCode Go models available after linking: opencode/opencode-go/muse-ember-1.1-free, subq-savant-1.4-free, beam-contributor… Pick them in the model selector or Code Mode.",
  )));
}

function settingsModels(): HTMLElement[] {
  const snap = state.snapshot!;
  const out: HTMLElement[] = [];
  const saveDefault = h("select", { class: "select" }) as HTMLSelectElement;
  modelOptions(saveDefault, snap.settings.execution.defaultModel ?? "");
  saveDefault.onchange = () => void saveExecution({ defaultModel: saveDefault.value || "" });
  out.push(h("div", { class: "panel" },
    h("div", { class: "panel-head" }, h("span", { class: "eyebrow" }, t("providers")), h("span", { class: "spacer" }), h("button", { class: "btn btn-sm", onclick: () => void refreshModelsUI() }, icon("refresh", "icon icon-sm"), h("span", {}, t("discover")))),
    h("div", { class: "form-grid" }, field(t("defaultModel"), saveDefault)),
    h("div", { class: "hint muted" }, getLang() === "es"
      ? "Las claves API se guardan solo en tu configuración local (o se leen de variables de entorno) y nunca se escriben en los registros."
      : "API keys are stored only in your local config (or read from environment variables) and are never written to logs."),
  ));
  const accountsHost = h("div", { id: "opencode-accounts-host", class: "panel" });
  out.push(accountsHost);
  renderOpenCodeAccountsInto(accountsHost);
  // Checking linked account metadata is an explicit action, not part of
  // drawing the model setup screen.
  for (const p of snap.providers) {
    out.push(renderProviderCard(p, snap));
  }
  out.push(renderProviderCard(null, snap, true));
  const modelsPanel = h("div", { class: "panel" },
    h("div", { class: "panel-head" }, h("span", { class: "eyebrow" }, t("providerModels")), h("span", { class: "spacer" }), h("button", { class: "btn btn-sm", onclick: () => void refreshModelsUI() }, t("discover"))),
    state.models.length === 0
      ? h("div", { class: "empty-line" }, getLang() === "es" ? "Aún no hay modelos descubiertos." : "No models discovered yet.")
      : h("div", { class: "col", role: "region", "aria-label": getLang() === "es" ? "Modelos disponibles" : "Available models", tabindex: "0", style: "gap:2px; max-height:300px; overflow:auto" }, ...state.models.map((m) =>
        h("div", { class: "row", style: "gap:8px; padding:3px 0; border-bottom:1px solid var(--border-subtle)" },
          h("span", { class: "mono", style: "min-width:240px; user-select:text" }, shortModel(m.reference)),
          h("span", { class: "muted truncate", style: "flex:1" }, m.name),
          m.local ? h("span", { class: "badge" }, t("localTag")) : null,
          m.free ? h("span", { class: "badge badge-ok" }, t("freeTag")) : null,
          h("span", { class: "mono faint" }, Object.entries(m.capabilities).filter(([, v]) => v).map(([k]) => k).join(",")),
        ),
      )),
  );
  out.push(modelsPanel);
  return out;
}

function renderProviderCard(p: T.ProviderStatus | null, snap: T.AppSnapshot, isNew = false): HTMLElement {
  const isAdd = p === null;
  const kindVal = p?.kind ?? "open_code";
  const idInput = h("input", { class: "input", value: p?.id ?? "", disabled: !isAdd, placeholder: "my-provider" }) as HTMLInputElement;
  const nameInput = h("input", { class: "input", value: p?.name ?? "", placeholder: "My Provider" }) as HTMLInputElement;
  const kindSel = h("select", { class: "select" }) as HTMLSelectElement;
  for (const [value, label] of KIND_OPTIONS) kindSel.append(h("option", { value, selected: value === kindVal }, label));
  const urlPlaceholder = kindVal === "open_code" ? "auto (service discovery)" : "http://127.0.0.1:11434/v1";
  const urlInput = h("input", { class: "input", value: p?.baseUrl ?? "", placeholder: urlPlaceholder }) as HTMLInputElement;
  const keyEnvInput = h("input", { class: "input", value: p?.apiKeyEnv ?? "", placeholder: "OPENAI_API_KEY" }) as HTMLInputElement;
  const keyInput = h("input", { class: "input", type: "password", value: "", placeholder: p?.hasApiKey ? "••••••••" : "optional", autocomplete: "off" }) as HTMLInputElement;
  const defaultModelInput = h("input", { class: "input", value: p?.defaultModel ?? "", placeholder: "provider/model-id" }) as HTMLInputElement;
  const enabledChk = h("input", { type: "checkbox", checked: p ? p.enabled : true }) as HTMLInputElement;
  const remoteChk = h("input", { type: "checkbox", checked: p?.remoteAuthorized === true }) as HTMLInputElement;
  const buildConfig = (): T.ProviderConfig => ({
    id: isAdd ? idInput.value.trim() : p!.id,
    kind: kindSel.value,
    name: nameInput.value.trim() || (isAdd ? idInput.value.trim() : p!.name),
    baseUrl: urlInput.value.trim() || null,
    apiKeyEnv: keyEnvInput.value.trim() || null,
    apiKey: keyInput.value.trim() || null,
    enabled: enabledChk.checked,
    defaultModels: p?.defaultModels ?? [],
    local: null,
    defaultModel: defaultModelInput.value.trim() || null,
    headers: {},
    remoteAuthorized: remoteChk.checked,
  });
  const saveBtn = h("button", { class: "btn btn-primary btn-sm", onclick: async () => {
    const cfg = buildConfig();
    if (!cfg.id) { toast(t("providerId"), "error"); return; }
    saveBtn.disabled = true;
    try {
      await api.saveProvider(cfg);
      toast(t("saved"), "ok");
      await reloadAfterProviderChange();
    } catch (err) { toast(errorMessage(err), "error"); saveBtn.disabled = false; }
  } }, t("save"));
  const testBtn = h("button", { class: "btn btn-sm", disabled: isAdd, onclick: async () => {
    testBtn.disabled = true;
    try {
      const st = await api.testProvider(p!.id);
      const verdict = st.reachable === true ? t("providerReachable") : st.reachable === false ? t("providerUnreachable") : t("providerUnknown");
      toast(`${st.name || st.id}: ${verdict} · ${st.modelsCount} models${st.error ? " — " + st.error : ""}`, st.reachable ? "ok" : "error");
      await reloadAfterProviderChange();
    } catch (err) { toast(errorMessage(err), "error"); }
    finally { testBtn.disabled = false; }
  } }, t("providerTest"));
  const removeBtn = h("button", { class: "btn btn-sm btn-danger", disabled: isAdd, onclick: async () => {
    try { await api.removeProvider(p!.id); toast(t("saved"), "ok"); await reloadAfterProviderChange(); } catch (err) { toast(errorMessage(err), "error"); }
  } }, t("providerRemove"));
  const reachLabel = p?.reachable === true ? t("providerReachable") : p?.reachable === false ? t("providerUnreachable") : t("providerUnknown");
  return h("div", { class: `provider-item${p && !p.enabled ? " disabled" : ""}` },
    h("div", { class: "provider-title" },
      h("strong", {}, isAdd ? t("addProvider") : p!.name),
      !isAdd ? h("span", { class: "mono faint" }, p!.id) : null,
      !isAdd ? h("span", { class: `badge${p!.reachable === true ? " badge-ok" : p!.reachable === false ? " badge-danger" : ""}` }, reachLabel) : null,
      !isAdd ? h("span", { class: "badge" }, `${p!.modelsCount} models`) : null,
      h("span", { class: "spacer" }),
      testBtn, removeBtn, saveBtn,
    ),
    !isAdd && p!.error ? h("div", { class: "hint muted" }, p!.error) : null,
    h("div", { class: "form-grid" },
      field(t("providerId"), idInput),
      field(t("providerName"), nameInput),
      field(t("providerKind"), kindSel),
      field(t("providerBaseUrl"), urlInput),
      field(t("providerKeyEnv"), keyEnvInput),
      field(t("providerKey"), keyInput, p?.hasApiKey ? t("keepKeyHint") : undefined),
      field(t("defaultModel"), defaultModelInput),
    ),
    h("div", { class: "row", style: "flex-wrap:wrap; gap:14px" },
      h("label", { class: "checkbox-row" }, enabledChk, t("providerEnabled")),
      h("label", { class: "checkbox-row" }, remoteChk, t("authorizeRemote")),
    ),
  );
}

function voiceOutputMuteLabel(muted: boolean): string {
  return getLang() === "es" ? (muted ? "Activar voz" : "Silenciar voz") : (muted ? "Unmute voice output" : "Mute voice output");
}

function microphoneStatus(status?: T.VoiceInputStatus): string {
  switch (status) {
    case "detected": return t("micDetected");
    case "none_reported": return t("micNoneReported");
    case "unavailable": return t("micCheckFailed");
    default: return t("micNotChecked");
  }
}

function settingsVoice(voice: T.VoiceSettings): HTMLElement[] {
  const modeSel = selectOf([["push_to_talk", t("pushToTalk")], ["hands_free", t("handsFree")]], voice.mode, () => undefined);
  const langInput = h("input", { class: "input", value: voice.language }) as HTMLInputElement;
  const asrEngine = selectOf([["none", "None (disabled)"], ["openai_compatible", "OpenAI-compatible endpoint (whisper.cpp server, faster-whisper, speaches)"], ["whisper_cli", "whisper.cpp CLI"], ["hex", "Hex local service (experimental)"], ["echo_local", "Echo local speech (Parakeet service)"]], voice.asrEngine, () => undefined);
  const asrUrl = h("input", { class: "input", value: voice.asrBaseUrl ?? "", placeholder: "http://127.0.0.1:8081/v1" }) as HTMLInputElement;
  const asrModel = h("input", { class: "input", value: voice.asrModel ?? "", placeholder: "whisper-1" }) as HTMLInputElement;
  const ttsEngine = selectOf([["windows_sapi", "Windows SAPI (built-in)"], ["openai_compatible", "OpenAI-compatible endpoint (Kokoro/Piper server)"], ["say", "macOS say"], ["espeak", "espeak-ng"], ["piper", "Piper CLI"], ["echo_local", "Echo local speech (Kokoro/Piper service)"], ["none", "None (disabled)"]], voice.ttsEngine, () => undefined);
  const ttsUrl = h("input", { class: "input", value: voice.ttsBaseUrl ?? "", placeholder: "http://127.0.0.1:8880/v1" }) as HTMLInputElement;
  const ttsModel = h("input", { class: "input", value: voice.ttsModel ?? "", placeholder: "kokoro" }) as HTMLInputElement;
  const ttsVoice = h("input", { class: "input", value: voice.ttsVoice ?? "", placeholder: "af_heart / alloy" }) as HTMLInputElement;
  const rate = h("input", { type: "range", min: "0.5", max: "2", step: "0.05", value: String(voice.speechRate) }) as HTMLInputElement;
  const rateOut = h("output", {}, `${voice.speechRate.toFixed(2)}×`);
  rate.oninput = () => { rateOut.textContent = `${Number(rate.value).toFixed(2)}×`; };
  const micSel = h("select", { class: "select", "aria-describedby": "mic-probe-status" }) as HTMLSelectElement;
  const refreshMicOptions = (selected: string) => {
    const inputs = state.devices?.inputStatus === "detected" ? state.devices.inputs : [];
    micSel.replaceChildren(h("option", { value: "" }, t("defaultMic")));
    for (const d of inputs) {
      micSel.append(h("option", { value: d.name }, d.name + (d.isDefault ? " (" + t("defaultMic") + ")" : "")));
    }
    if (selected && !inputs.some(d => d.name === selected)) {
      micSel.append(h("option", { value: selected }, selected + " (" + t("savedMic") + ")"));
    }
    micSel.value = selected;
  };
  refreshMicOptions(voice.microphone ?? "");
  const probeStatus = h("span", { class: "hint", id: "mic-probe-status", role: "status" }, microphoneStatus(state.devices?.inputStatus));
  const checkMic = h("button", { class: "btn btn-sm", type: "button", "aria-controls": "mic-probe-status", onclick: async () => {
    if (checkMic.getAttribute("aria-disabled") === "true") return;
    checkMic.setAttribute("aria-disabled", "true");
    probeStatus.textContent = t("checkingMicrophones");
    try {
      state.devices = await api.voiceDevices();
    } catch {
      state.devices = { inputs: [], outputs: [], inputStatus: "unavailable" };
    }
    refreshMicOptions(micSel.value);
    probeStatus.textContent = microphoneStatus(state.devices.inputStatus);
    checkMic.removeAttribute("aria-disabled");
  } }, t("checkMicrophones")) as HTMLButtonElement;
  let speakResponses = voice.speakResponses;
  const pause = selectOf([
    ["600", t("pauseQuick")], ["1100", t("pauseNormal")], ["1800", t("pauseLong")],
  ], String(voice.endSilenceMs ?? 1100), () => undefined);
  let wakeWordEnabled = voice.wakeWordEnabled;
  const save = h("button", { class: "btn btn-primary", onclick: async () => {
    const ok = await saveVoice({
      mode: modeSel.value as T.VoiceSettings["mode"], language: langInput.value.trim() || "en-US",
      asrEngine: asrEngine.value, asrBaseUrl: asrUrl.value.trim(), asrModel: asrModel.value.trim(),
      ttsEngine: ttsEngine.value, ttsBaseUrl: ttsUrl.value.trim(), ttsModel: ttsModel.value.trim(), ttsVoice: ttsVoice.value.trim(),
      endSilenceMs: Number(pause.value), speechRate: Number(rate.value), microphone: micSel.value, speakResponses, wakeWordEnabled,
    });
    if (ok) renderView();
  } }, t("save"));
  const hex = state.snapshot!.hex;
  const hexStatusLabel = !hex ? t("hexNotChecked")
    : hex.running ? "Hex"
    : hex.installed ? t("hexNotRunning") : t("hexNotInstalled");
  const hexCard = h("div", { class: "panel" },
    h("div", { class: "panel-head" },
      h("span", { class: "eyebrow" }, t("hexTitle")),
      h("span", { class: "badge" + (hex?.running ? " badge-ok" : "") }, hexStatusLabel),
      h("span", { class: "spacer" }),
      h("button", { class: "btn btn-sm", onclick: async () => {
        try { if (state.snapshot) state.snapshot.hex = await api.hexStatus(); renderView(); } catch (err) { toast(errorMessage(err), "error"); }
      } }, icon("refresh", "icon icon-sm"), h("span", {}, t("refresh"))),
    ),
    h("div", { class: "hex-card" },
      h("span", { class: "dot " + (hex?.running ? "ok" : "off") }),
      h("div", { class: "col", style: "gap:1px; min-width:0; flex:1" },
        h("strong", {}, hex?.running && hex.version ? `Hex ${hex.version}` : hexStatusLabel),
        h("span", { class: "hint muted" }, hex?.detail ?? t("hexCheckHint")),
      ),
    ),
    h("div", { class: "hint muted" }, t("hexNote")),
  );
  return [
    hexCard,
    h("div", { class: "panel" },
      h("div", { class: "panel-head" }, h("span", { class: "eyebrow" }, t("voiceSettings"))),
      h("div", { class: "form-grid" },
        field(t("mode") || "Mode", modeSel),
        field(t("languageVoice"), langInput),
        field(t("microphone"), h("div", { class: "col" }, micSel, checkMic, probeStatus)),
        field(t("pauseLabel"), pause, t("pauseHint")),
      ),
      h("hr", { class: "divider" }),
      h("div", { class: "eyebrow" }, t("asrEngine")),
      h("div", { class: "form-grid" },
        field(t("asrEngine"), asrEngine),
        field(t("asrBaseUrl"), asrUrl),
        field(t("asrModel"), asrModel),
      ),
      h("hr", { class: "divider" }),
      h("div", { class: "row" }, h("div", { class: "eyebrow" }, t("ttsEngine")), h("span", { class: "spacer" }),
        h("button", { id: "voice-output-mute", class: "btn btn-sm", "aria-pressed": String(Boolean(state.snapshot?.voice.muted)), onclick: async () => {
          try { await api.setVoiceOutputMuted(!state.snapshot?.voice.muted); } catch (err) { toast(errorMessage(err), "error"); }
        } }, voiceOutputMuteLabel(Boolean(state.snapshot?.voice.muted)))),
      h("div", { class: "form-grid" },
        field(t("ttsEngine"), ttsEngine),
        field(t("ttsBaseUrl"), ttsUrl),
        field(t("ttsModel"), ttsModel),
        field(t("ttsVoice"), ttsVoice),
      ),
      field(t("speechRate"), h("div", { class: "scale-row" }, rate, rateOut)),
      checkboxRow(t("speakResponses"), speakResponses, value => { speakResponses = value; }),
      checkboxRow(t("wakePhrase"), wakeWordEnabled, value => { wakeWordEnabled = value; }, t("wakeHint")),
      h("div", { class: "hint muted" }, t("voiceNote")),
      h("p", { class: "hint" }, getLang() === "es" ? "Echo local requiere un servidor instalado por separado. Deja su URL vacía para el puerto 8793. El servidor selecciona voz e idioma; no se descargan modelos automáticamente." : "Echo local requires a separately installed speech server. Leave its URL blank for port 8793. The server chooses voice and language; no models are downloaded automatically."),
      h("div", { class: "row" }, save),
    ),
  ];
}

function settingsPermissions(): HTMLElement[] {
  const snap = state.snapshot!;
  const grants = snap.permissions;
  return [
    h("div", { class: "panel" },
      h("div", { class: "panel-head" }, h("span", { class: "eyebrow" }, t("tabPermissions")), h("span", { class: "spacer" }),
        h("button", { class: "btn btn-sm btn-danger", onclick: async () => { try { await api.revokeAllGrants(); await refreshSnapshot(); renderView(); } catch (err) { toast(errorMessage(err), "error"); } } }, t("revokeAll")),
      ),
      grants.length === 0 ? h("div", { class: "empty-line" }, t("noGrants")) : h("div", {}, ...grants.map((g) =>
        h("div", { class: "grant-item" },
          h("div", { class: "grant-main" },
            h("div", { class: "row" }, h("span", { class: `risk risk_${g.riskMax}` }, riskLabel(g.riskMax)), h("span", { class: "mono" }, scopeLabel(g.scope)), g.singleUse ? h("span", { class: "badge" }, "single-use") : null),
            h("div", { class: "grant-cats" }, g.categories.join(", ")),
            g.note ? h("div", { class: "hint muted" }, g.note) : null,
          ),
          h("button", { class: "btn btn-sm", onclick: async () => { try { await api.revokeGrant(g.id); await refreshSnapshot(); renderView(); } catch (err) { toast(errorMessage(err), "error"); } } }, t("revoke")),
        ),
      )),
    ),
    h("div", { class: "panel" },
      h("div", { class: "panel-head" }, h("span", { class: "eyebrow" }, t("confirmationsPending"))),
      snap.pendingConfirmations.length === 0 ? h("div", { class: "empty-line" }, "—") : h("div", {}, ...snap.pendingConfirmations.map((c) => h("div", { class: "grant-item" }, h("div", { class: "grant-main" }, h("div", {}, c.summary), h("div", { class: "hint muted" }, c.consequences)), h("button", { class: "btn btn-sm", onclick: () => openConfirmation(c) }, "Review")))),
    ),
  ];
}
function scopeLabel(scope: T.GrantScope): string {
  switch (scope.type) {
    case "once": return "once";
    case "session": return `session ${scope.session_id.slice(0, 12)}`;
    case "task": return `task ${scope.task_id.slice(0, 12)}`;
    case "global": return "always";
    case "application": return `app ${scope.name}`;
    case "directory": return `dir ${scope.path}`;
    default: return (scope as { type: string }).type;
  }
}

function settingsData(): HTMLElement[] {
  const exportData = async () => {
    try {
      const data = await api.exportData();
      const blob = new Blob([data], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const a = h("a", { href: url, download: `opendive-export-${Date.now()}.json` });
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
      toast("Export ready", "ok");
    } catch (err) { toast(errorMessage(err), "error"); }
  };
  const deleteAll = () => {
    const content = h("div", {},
      h("div", { class: "modal-head" }, h("h2", {}, t("deleteAll"))),
      h("p", {}, t("deleteConfirm")),
      h("div", { class: "modal-actions" },
        h("button", { class: "btn", onclick: () => closeModal() }, t("cancel")),
        h("button", { class: "btn btn-danger", onclick: async () => { closeModal(); try { await api.deleteAllData(); await refreshSnapshot(); state.sessions = []; state.snapshot!.session = undefined; closeSessionView(); toast("Local data deleted", "ok"); } catch (err) { toast(errorMessage(err), "error"); } } }, t("deleteAll")),
      ),
    );
    showModal(content);
  };
  return [
    h("div", { class: "panel" },
      h("div", { class: "panel-head" }, h("span", { class: "eyebrow" }, t("dataTitle"))),
      h("p", { class: "muted", style: "margin:0" }, t("dataHint")),
      h("dl", { class: "kv" },
        h("dt", {}, t("storagePath")), h("dd", { class: "mono" }, state.snapshot!.settings.dataDir),
        h("dt", {}, t("configPath")), h("dd", { class: "mono" }, state.snapshot!.settings.configPath),
      ),
      h("div", { class: "row" },
        h("button", { class: "btn", onclick: () => void exportData() }, t("exportData")),
        h("button", { class: "btn btn-danger", onclick: deleteAll }, t("deleteAll")),
      ),
    ),
  ];
}

function settingsAccessibility(exec: T.ExecutionSettings): HTMLElement[] {
  const themeSel = selectOf([["system", t("themeSystem")], ["light", t("themeLight")], ["dark", t("themeDark")], ["contrast", t("themeContrast")]], exec.theme, (v) => void saveExecution({ theme: v as T.ExecutionSettings["theme"] }).then((ok) => { if (ok) renderView(); }));
  const langSel = selectOf([["en", "English"], ["es", "Español"]], exec.language, (v) => void saveExecution({ language: v as "en" | "es" }).then((ok) => { if (ok) renderView(); }));
  const scale = h("input", { type: "range", min: "0.85", max: "1.4", step: "0.05", value: String(exec.textScale) }) as HTMLInputElement;
  const scaleOut = h("output", {}, Math.round(exec.textScale * 100) + "%");
  scale.oninput = () => { scaleOut.textContent = Math.round(Number(scale.value) * 100) + "%"; document.documentElement.style.setProperty("--scale", scale.value); };
  scale.onchange = () => void saveExecution({ textScale: Number(scale.value) });
  const motion = h("input", { type: "checkbox", checked: exec.reduceMotion }) as HTMLInputElement;
  motion.onchange = () => { document.documentElement.dataset.motion = motion.checked ? "reduce" : "full"; void saveExecution({ reduceMotion: motion.checked }); };
  return [
    h("div", { class: "panel" },
      h("div", { class: "panel-head" }, h("span", { class: "eyebrow" }, t("tabAccessibility"))),
      h("div", { class: "form-grid" },
        field(t("theme"), themeSel),
        field(t("language"), langSel),
        field(t("cursorSpeed"), selectOf([
          ["fast", t("cursorFast")], ["balanced", t("cursorBalanced")], ["deliberate", t("cursorDeliberate")],
        ], exec.cursorSpeed ?? "balanced", (v) => void saveExecution({ cursorSpeed: v as T.ExecutionSettings["cursorSpeed"] }))),
        field(t("textScale"), h("div", { class: "scale-row" }, scale, scaleOut)),
      ),
      h("label", { class: "checkbox-row" }, motion, t("reduceMotion")),
      h("div", { class: "hint muted" }, "Indicators never rely on colour alone; screen readers announce streaming replies, task states and confirmations. Full accessibility notes: docs/accessibility/ACCESSIBILITY.md."),
    ),
  ];
}

function settingsDoctor(): HTMLElement[] {
  const out: HTMLElement[] = [];
  const btn = h("button", { class: "btn btn-primary", onclick: async () => { btn.disabled = true; try { state.doctor = await api.doctor(); renderView(); } catch (err) { toast(errorMessage(err), "error"); } finally { btn.disabled = false; } } }, t("runDoctor"));
  out.push(h("div", { class: "panel" },
    h("div", { class: "panel-head" }, h("span", { class: "eyebrow" }, t("tabDoctor")), h("span", { class: "spacer" }), btn),
    h("div", { class: "hint muted" }, t("doctorNote")),
  ));
  const dataDir = state.snapshot!.settings.dataDir.replace(/[\\/]+$/, "");
  const logPath = `${dataDir}\\opendive.log`;
  out.push(h("div", { class: "panel" },
    h("div", { class: "panel-head" },
      h("span", { class: "eyebrow" }, getLang() === "es" ? "Registros (logs)" : "Logs"),
      h("span", { class: "spacer" }),
      h("button", { class: "btn btn-sm", onclick: () => void api.openPath(dataDir).catch((err) => toast(errorMessage(err), "error")) }, getLang() === "es" ? "Abrir carpeta" : "Open folder"),
    ),
    h("div", { class: "mono faint", style: "user-select:text; overflow-wrap:anywhere" }, logPath),
    h("div", { class: "hint muted" }, getLang() === "es"
      ? "Los errores de proveedores, voz y OpenCode se escriben aquí (máximo ~2 MB)."
      : "Provider, voice and OpenCode errors are written here (capped at ~2 MB)."),
  ));
  const report = state.doctor;
  if (report) {
    out.push(h("div", { class: "panel" },
      h("div", { class: "panel-head" }, h("span", { class: `badge ${report.ok ? "badge-ok" : "badge-danger"}` }, report.ok ? "All checks passed" : "Some checks need attention"), h("span", { class: "mono faint" }, `v${report.version} · ${report.profile}`)),
      h("div", {}, ...report.checks.map((c) =>
        h("div", { class: "doctor-check" },
          h("span", { class: `doctor-mark ${c.ok ? "ok" : "fail"}`, "aria-hidden": "true" }, c.ok ? "✓" : "✗"),
          h("div", { class: "col", style: "gap:1px" }, h("strong", {}, c.name), h("span", { class: "muted", style: "user-select:text" }, c.detail)),
        ),
      )),
      h("dl", { class: "kv" },
        h("dt", {}, "Sessions"), h("dd", {}, String(report.dataCounts.sessions)),
        h("dt", {}, "Messages"), h("dd", {}, String(report.dataCounts.messages)),
        h("dt", {}, "Action log"), h("dd", {}, String(report.dataCounts.actions)),
        h("dt", {}, t("microphone")), h("dd", {}, report.voice.inputs.join(", ") || microphoneStatus(report.voice.inputStatus)),
        h("dt", {}, "OpenCode"), h("dd", {}, report.opencodeDetail),
      ),
    ));
  }
  return out;
}

// ---------------------------------------------------------------------------
// Overlay window
// ---------------------------------------------------------------------------
async function initOverlay(): Promise<void> {
  document.body.classList.add("overlay-body");
  const snap = await snapshotWithRetry();
  state.snapshot = snap;
  state.models = snap.models;
  applyAppearance();
  const timings = new WeakMap<T.ChatMessage, string>();
  let startedAt = 0;
  let route = "";
  let starting = false;
  let sentInBackground = false;
  let visualTask = false;
  let stepNote = "";
  let hexChecked = false;
  let running: T.TaskInfo | null = null;
  let cancelling = false;
  // Tauri may publish the first token or even finish a local task before
  // invoke resolves with the IDs. Only replay events for our own response.
  let early: T.CompanionEventEnvelope[] = [];
  const activity = h("div", { class: "overlay-activity hidden", role: "status", "aria-live": "polite" });
  const messages: HTMLElement = h("div", { class: "overlay-messages", id: "overlay-messages", role: "log", tabindex: "0" });
  const textarea = h("textarea", { class: "textarea", rows: "1", placeholder: t("composerPlaceholder"), "aria-label": t("composerPlaceholder") }) as HTMLTextAreaElement;
  const modelSel = h("select", { class: "select composer-model", "aria-label": t("model") }) as HTMLSelectElement;
  modelOptions(modelSel, snap.settings.execution.defaultModel || preferredModelRef());
  const sendBtn = h("button", { class: "send-btn", type: "button", title: t("send"), "aria-label": t("send") }) as HTMLButtonElement;
  const newBtn = h("button", { class: "btn btn-ghost btn-icon", title: t("newChat"), "aria-label": t("newChat"), onclick: () => { state.overlay.sessionId = null; state.overlay.messages = []; state.overlay.streaming = null; renderOverlayMessages(); updateOverlayChrome(); textarea.focus(); } }, icon("plus")) as HTMLButtonElement;
  const pinBtn = h("button", { class: "btn btn-ghost btn-icon", title: t("pin"), "aria-label": t("pin"), onclick: async () => { try { const mode = await api.setOverlayPinned(!state.overlay.pinned); state.overlay.pinned = mode.pinned; pinBtn.setAttribute("aria-pressed", String(mode.pinned)); } catch (err) { toast(errorMessage(err), "error"); } } }, icon("pin")) as HTMLButtonElement;
  const expandBtn = h("button", { class: "btn btn-ghost btn-icon", title: t("expand"), "aria-label": t("expand"), onclick: () => void api.expandOverlay() }, icon("expand"));
  const closeBtn = h("button", { class: "btn btn-ghost btn-icon", title: t("close"), "aria-label": t("close"), onclick: () => void api.hideOverlay() }, icon("close"));
  const micBtn = h("button", { class: "btn btn-ghost btn-icon", type: "button", title: t("dictationTitle"), "aria-label": t("dictationTitle"), onclick: () => void toggleHexDictation() }, icon("mic")) as HTMLButtonElement;
  const listenBtn = makeVoiceToggleButton();
  const dictationEl = h("span", { class: "dictation-status hidden", "aria-live": "polite" });
  const strip = h("div", { class: "voice-strip hidden", id: "voice-strip", style: "margin:6px 8px 0" });
  const visionHint = h("span", {}, t("overlayKeys"));
  const previewHint = h("span", { class: "command-preview hidden", role: "status", "aria-live": "polite" });
  let previewTimer: number | undefined;
  let previewDraft = "";
  let previewRevision = 0;
  function previewDraftCommand(text: string): void {
    if (text === previewDraft) return;
    previewDraft = text;
    const revision = ++previewRevision;
    window.clearTimeout(previewTimer);
    previewHint.classList.add("hidden");
    previewHint.replaceChildren();
    visionHint.hidden = false;
    if (!text || text.length > 2048) return;
    previewTimer = window.setTimeout(async () => {
      const plan = await api.previewCommand(text).catch(() => null);
      if (!plan || revision !== previewRevision || textarea.value.trim() !== text) return;
      if (plan.kind === "search") {
        previewHint.textContent = snap.settings.execution.profile === "offline"
          ? t("previewOffline") : t("previewSearch", { engine: plan.engine });
      } else {
        previewHint.append(h("span", {}, t(plan.browser ? "previewBrowser" : "previewActive")));
        plan.chords.forEach((keys, index) => {
          if (index) previewHint.append(h("span", { "aria-hidden": "true" }, "→"));
          previewHint.append(h("kbd", {}, keys.join(" + ").toUpperCase()));
        });
      }
      visionHint.hidden = true;
      previewHint.classList.remove("hidden");
    }, 140);
  }
  const visionBtn = h("button", {
    class: "vision-toggle", type: "button", title: t("visionHint"), "aria-label": t("visionHint"),
    onclick: () => {
      textarea.value = isVisualRequest(textarea.value)
        ? textarea.value.trimStart().slice("/vision".length).trimStart()
        : "/vision " + textarea.value;
      textarea.focus();
      updateOverlayChrome();
    },
  }, "/vision") as HTMLButtonElement;
  const stopBanner = h("div", { class: "emergency-banner hidden", role: "alert" },
    h("span", { class: "spacer" }, t("emergencyActive")),
    h("button", {
      type: "button", class: "btn btn-sm", onclick: async () => {
        try { await api.clearEmergency(); } catch (err) { toast(errorMessage(err), "error"); }
      },
    }, t("unlockActions")),
  );
  const shell = h("div", { class: "overlay-shell" },
    h("div", { class: "overlay-bar", "data-tauri-drag-region": "" },
      cursorMarkSvg("brand-mark cursor-mark"),
      h("span", { class: "overlay-title" }, "OpenDive"),
      h("span", { class: "spacer" }),
      newBtn, pinBtn, expandBtn, closeBtn,
    ),
    strip,
    stopBanner,
    messages,
    activity,
    h("div", { class: "overlay-composer" },
      liveQuestionHost(),
      textarea,
      h("div", { class: "row" },
        micBtn, listenBtn, modelSel, dictationEl,
        h("span", { class: "spacer" }),
        sendBtn),
      h("div", { class: "overlay-hint" }, visionHint, previewHint, visionBtn, h("span", { id: "composer-keyhint" }, composerShortcutHint(snap)), h("span", {}, snap.settings.execution.profile)),
    ),
  );
  $("#app")!.replaceChildren(shell, h("div", { id: "toast-stack", class: "toast-stack", "aria-live": "polite" }));
  micBtn.setAttribute("aria-keyshortcuts", "Control+M");
  textarea.setAttribute("aria-keyshortcuts", "Control+Enter");
  const reveal = async () => {
    const win = getCurrentWindow();
    await win.show();
    await win.setFocus();
  };
  window.addEventListener("focus", () => {
    if (state.confirmation) return;
    const answerInput = state.liveQuestion ? $("#live-question-answer") as HTMLInputElement | null : null;
    (answerInput ?? textarea).focus();
  });
  updateVoiceStrip();
  renderOverlayMessages();

  function updateOverlayChrome(): void {
    updateComposerVoiceControls(micBtn, dictationEl);
    const keyhint = $("#composer-keyhint");
    if (keyhint) keyhint.textContent = composerShortcutHint(snap);
    const d = state.dictation;
    const micLabel = d.active ? t("dictationStopTitle") : t("dictationTitle");
    const stopping = Boolean(state.overlay.streaming || running);
    const blocked = Boolean(state.snapshot?.emergencyActive);
    stopBanner.classList.toggle("hidden", !blocked);
    const busy = starting || stopping || cancelling || blocked;
    listenBtn.disabled = blocked;
    const label = running ? t("stop") : stopping ? t("stopTitle") : t("send");
    if (sendBtn.title !== label || !sendBtn.firstChild) {
      sendBtn.classList.toggle("stop", stopping);
      sendBtn.replaceChildren(icon(stopping ? "stop" : "send"));
      sendBtn.title = label;
      sendBtn.setAttribute("aria-label", label);
    }
    sendBtn.disabled = blocked || cancelling || starting || (!stopping && (!textarea.value.trim() || d.active));
    newBtn.disabled = busy || d.active;
    micBtn.disabled = busy || d.busy;
    micBtn.title = micLabel + " (Ctrl+M)";
    const visual = isVisualRequest(textarea.value);
    modelSel.hidden = d.active || visual;
    visionBtn.disabled = busy || d.active;
    visionBtn.setAttribute("aria-pressed", String(visual));
    const windowsTyping = hexChecked && snap.platform?.platform?.toLowerCase().startsWith("win")
      && !snap.hex?.installed && !snap.hex?.available;
    previewDraftCommand(busy || d.active || visual || state.liveQuestion ? "" : textarea.value.trim());
    visionHint.textContent = t(visual ? "visionHint" : windowsTyping ? "windowsVoiceKeys" : "overlayKeys");
    const status = cancelling ? t("stoppingTask") : starting ? t("startingTask") : running ? route + " · " + (stepNote || stateLabel(running.state)) : "";
    activity.classList.toggle("hidden", !status);
    if (activity.textContent !== status) activity.textContent = status;
    for (const btn of messages.querySelectorAll<HTMLButtonElement>(".quick-action, .shortcut-sample")) {
      btn.disabled = busy || d.active || !!textarea.value.trim();
    }
    autoGrow(textarea);
  }
  state.composerCtl = {
    get: () => textarea.value,
    set: (v: string) => { textarea.value = v; autoGrow(textarea); },
    focus: () => textarea.focus(),
    update: updateOverlayChrome,
  };
  sendBtn.onclick = async () => {
    if (starting || cancelling) return;
    const task = running;
    const generation = state.overlay.streaming;
    if (!task && !generation) return submit();
    cancelling = true;
    updateOverlayChrome();
    try {
      if (task) await api.cancelLive(task.id);
      else if (generation) await api.cancelGeneration(generation.sessionId);
    } catch (err) {
      toast(errorMessage(err), "error");
    } finally {
      cancelling = false;
      updateOverlayChrome();
    }
  };
  textarea.addEventListener("input", updateOverlayChrome);

  async function submit(command?: string, background = false): Promise<void> {
    const text = command ?? textarea.value.trim();
    if (!text || state.snapshot?.emergencyActive || state.liveQuestion || starting || running || cancelling || state.overlay.streaming || state.dictation.active || state.confirmation) return;
    starting = true;
    early = [];
    const draft = textarea.value;
    startedAt = performance.now();
    stepNote = "";
    sentInBackground = background;
    updateOverlayChrome();
    try {
      visualTask = isVisualRequest(text);
      if (!background && (visualTask || await api.needsDesktopFocus(text))) {
        background = true;
        sentInBackground = true;
      }
      if (background) {
        await releaseOverlayFocus();
      }
      try {
        const started = await api.startLive(text, state.overlay.sessionId, command !== undefined);
        route = started.direct ? t("localCommand") : t("live");
        running = started.task;
        state.overlay.sessionId = started.task.sessionId;
      } catch (err) {
        // Explicit local shortcuts must never turn into provider requests.
        if (command || background || visualTask || !await api.allowsChatFallback(text)) throw err;
        const response = await api.sendChat({
          sessionId: state.overlay.sessionId, content: text, model: modelSel.value || null,
          ephemeral: snap.settings.execution.ephemeralByDefault,
        });
        state.overlay.sessionId = response.sessionId;
      }
      state.overlay.messages.push({ id: crypto.randomUUID(), role: "user", content: text, attachments: [], toolCalls: [], createdAtUnixMs: Date.now() });
      if (!command && textarea.value === draft) textarea.value = "";
      renderOverlayMessages(true);
      starting = false;
      for (const event of early) receive(event);
    } catch (err) {
      if (background) await reveal().catch(() => {});
      sentInBackground = false;
      toast(errorMessage(err), "error");
    } finally {
      early = [];
      starting = false;
      updateOverlayChrome();
      if (!state.confirmation && !background) textarea.focus();
    }
  }
  textarea.addEventListener("keydown", (ev) => {
    if (isSendEnter(ev.key, ev.shiftKey, ev.isComposing)) {
      ev.preventDefault();
      if (ev.repeat || state.confirmation) return;
      if (state.dictation.active) void toggleHexDictation();
      else void submit(undefined, ev.ctrlKey);
    }
  });
  document.addEventListener("keydown", (ev) => {
    if (state.confirmation || ev.defaultPrevented || ev.isComposing) return;
    if (state.liveQuestion && ev.key !== "Escape") return;
    if (ev.ctrlKey && !ev.altKey && !ev.shiftKey && ev.key.toLowerCase() === "m") {
      ev.preventDefault();
      if (!ev.repeat && !micBtn.disabled) void toggleHexDictation();
    }
    if (ev.key === "Escape" && !ev.repeat) {
      if (state.dictation.active) {
        if (!state.dictation.busy) void toggleHexDictation();
      } else if (running || state.overlay.streaming) {
        sendBtn.click();
      } else if (!starting) void api.hideOverlay();
    }
  });
  updateOverlayChrome();
  await onEvent(receive);
  void api.hexStatus().then((status) => {
    snap.hex = status;
    hexChecked = true;
    updateOverlayChrome();
  }).catch(() => {});
  function receive(envelope: T.CompanionEventEnvelope): void {
    const ev = envelope.event as any;
    handleWindowLifecycle(ev);
    if (ev.type === "settings_changed") {
      void api.snapshot().then(({ settings }) => {
        snap.settings = settings;
        applyAppearance();
        previewDraftCommand("");
        updateOverlayChrome();
      }).catch(() => {});
      return;
    }
    if (starting && ["task_state_changed", "task_progress", "task_finished", "message_started", "message_delta", "message_completed", "message_failed", "generation_cancelled"].includes(ev.type)) {
      if (ev.sessionId && state.overlay.sessionId && ev.sessionId !== state.overlay.sessionId) return;
      const previous = early[early.length - 1]?.event;
      if (ev.type === "message_delta" && previous?.type === "message_delta" && previous.messageId === ev.messageId) {
        previous.delta = String(previous.delta) + ev.delta;
        return;
      }
      early.push(envelope);
      return;
    }
    if (ev.type === "message_started" && !running && ev.sessionId === state.overlay.sessionId) {
      state.overlay.messages.push({ id: ev.messageId, role: "assistant", content: "", attachments: [], toolCalls: [], createdAtUnixMs: Date.now(), model: ev.model ?? null });
      state.overlay.streaming = { messageId: ev.messageId, sessionId: ev.sessionId, text: "" };
      updateOverlayChrome();
      renderOverlayMessages();
    } else if (ev.type === "message_delta" && state.overlay.streaming?.messageId === ev.messageId) {
      const streaming = state.overlay.streaming;
      if (!streaming) return;
      streaming.text += ev.delta;
      const m = state.overlay.messages.find((x) => x.id === ev.messageId);
      if (m) m.content = streaming.text;
      paintOverlay();
    } else if (ev.type === "message_completed" && ev.messageId === state.overlay.streaming?.messageId && ev.sessionId === state.overlay.sessionId) {
      const m = state.overlay.messages.find((x) => x.id === ev.messageId);
      if (m) m.content = ev.content;
      state.overlay.streaming = null;
      updateOverlayChrome();
      renderOverlayMessages();
    } else if (ev.type === "message_failed" && ev.messageId === state.overlay.streaming?.messageId && ev.sessionId === state.overlay.sessionId) {
      state.overlay.streaming = null;
      const m = state.overlay.messages.find((x) => x.id === ev.messageId);
      if (m) m.content = m.content || `⚠︎ ${ev.error}`;
      updateOverlayChrome();
      renderOverlayMessages();
    } else if (ev.type === "generation_cancelled" && ev.sessionId === state.overlay.sessionId) {
      state.overlay.streaming = null;
      updateOverlayChrome();
      renderOverlayMessages();
    } else if (ev.type === "dictation") {
      if (!ev.scope || ev.scope === "overlay") handleDictationEvent(ev);
    } else if (ev.type === "agent_question" || ev.type === "agent_cursor") {
      // agent_question is handled by handleWindowLifecycle above
    } else if (ev.type === "confirmation_requested") {
      const restore = sentInBackground && (starting || running?.id === ev.request.taskId);
      if (restore) void reveal().catch(() => {});
      openConfirmation(ev.request as T.ConfirmationRequest, restore);
    } else if (ev.type === "confirmation_resolved") {
      if (state.confirmation?.id === ev.id) { closeModal(); state.confirmation = null; }
    } else if (running && ev.taskId === running.id && ev.type === "task_progress") {
      stepNote = String(ev.note || "");
      updateOverlayChrome();
    } else if (running && ev.taskId === running.id && (ev.type === "task_state_changed" || ev.type === "task_finished")) {
      running.state = ev.state;
      if (ev.type === "task_finished" || ev.state === "cancelled" || ev.state === "interrupted") {
        running = null;
        if (sentInBackground && (visualTask || ev.state === "failed" || ev.state === "paused")) void reveal().catch(() => {});
        sentInBackground = false;
        const summary = String(ev.summary || stateLabel(ev.state));
        const reply: T.ChatMessage = { id: crypto.randomUUID(), role: "assistant", content: summary, attachments: [], toolCalls: [], createdAtUnixMs: Date.now() };
        const elapsed = performance.now() - startedAt;
        const duration = elapsed < 1000 ? Math.round(elapsed) + " ms" : (elapsed / 1000).toFixed(1) + " s";
        timings.set(reply, route + " · " + duration);
        state.overlay.messages.push(reply);
        renderOverlayMessages();
      }
      updateOverlayChrome();
    } else if (ev.type === "voice") {
      void handleVoiceEvent(ev.event);
    } else if (ev.type === "emergency_stop") {
      if (state.snapshot) state.snapshot.emergencyActive = ev.active;
      updateVoiceStrip();
      updateOverlayChrome();
    }
  }
  function renderOverlayMessages(forceFollow = false): void {
    const follow = forceFollow || nearBottom(messages);
    messages.replaceChildren();
    if (state.overlay.messages.length === 0) {
      const shortcuts = [
        ["window", "quickWindows"], ["live", "quickSystem"], ["code", "quickProcesses"],
      ];
      messages.append(h("div", { class: "quick-list" },
        h("div", { class: "quick-title" }, t("localShortcuts"),
          h("button", {
            type: "button", class: "shortcut-sample",
            onclick: () => {
              if (textarea.value.trim() || starting || running || state.dictation.active || state.liveQuestion) return;
              textarea.value = t("shortcutSample");
              updateOverlayChrome();
              textarea.focus();
            },
          }, t("tryShortcut")),
        ),
        ...shortcuts.map(([glyph, key]) => h("button", {
          type: "button", class: "quick-action",
          onclick: () => void submit(t(key)),
        }, icon(glyph), h("span", {}, t(key)), icon("arrow"))),
      ));
      return;
    }
    for (const m of state.overlay.messages) {
      if (m.role === "user") {
        messages.append(h("div", { class: "overlay-msg user" }, m.content));
      } else {
        const streaming = state.overlay.streaming?.messageId === m.id;
        const body = h("div", { class: "markdown" });
        if (streaming) body.textContent = m.content; else body.innerHTML = formattedReply(m);
        const timing = timings.get(m);
        messages.append(h("div", { class: "overlay-msg assistant", "data-overlay-id": m.id }, body,
          timing ? h("div", { class: "overlay-timing" }, timing) : null));
      }
    }
    if (follow) messages.scrollTop = messages.scrollHeight;
  }
  void restoreLiveQuestion();
  if (snap.pendingConfirmations.length) openConfirmation(snap.pendingConfirmations[0]);
  setTimeout(() => { if (!state.confirmation) textarea.focus(); updateOverlayChrome(); }, 60);
}

// ---------------------------------------------------------------------------
// Live HUD overlay: transparent, click-through, per monitor. Draws a visible
// agent cursor that glides to each action with a ripple, drag trail and an
// action caption with the outcome, like a live operator pointer.
// ---------------------------------------------------------------------------
async function initLiveHud(): Promise<void> {
  document.body.classList.add("hud-body");
  document.documentElement.dataset.theme = "dark";
  document.documentElement.dataset.motion = "full";
  const m = { ...GUIDE_MONITOR, primary: HUD_PRIMARY };
  let { width: W, height: H } = monitorCssSize(m);
  const canvas = h("div", { class: "hud-canvas" });
  const svgNS = "http://www.w3.org/2000/svg";
  const trailSvg = document.createElementNS(svgNS, "svg");
  trailSvg.setAttribute("class", "hud-trail");
  trailSvg.setAttribute("viewBox", "0 0 " + W + " " + H);
  const trailLine = document.createElementNS(svgNS, "line");
  trailLine.setAttribute("x1", "0"); trailLine.setAttribute("y1", "0");
  trailLine.setAttribute("x2", "0"); trailLine.setAttribute("y2", "0");
  trailLine.setAttribute("opacity", "0");
  trailSvg.append(trailLine);
  const halo = h("div", { class: "hud-halo" });
  const cursor = h("div", { class: "hud-cursor" });
  const pointer = h("img", { src: pointerUrl, alt: "", draggable: "false" }) as HTMLImageElement;
  cursor.append(pointer);
  const caption = h("div", { class: "hud-caption", role: "status", "aria-live": "polite" });
  const questionEl = h("div", { class: "hud-question", role: "status", "aria-live": "assertive" });
  const annotationLayer = h("div", { class: "hud-annotation-layer", "aria-hidden": "true" });
  canvas.append(trailSvg, annotationLayer, halo, cursor, caption, questionEl);
  $("#app")!.replaceChildren(canvas);
  const systemMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
  const reduced = () => systemMotion.matches || document.documentElement.dataset.motion === "reduce";
  async function loadHudPreferences(): Promise<void> {
    try {
      const { execution } = (await snapshotWithRetry()).settings;
      setLang(execution.language === "es" ? "es" : "en");
      document.documentElement.dataset.motion = execution.reduceMotion ? "reduce" : "full";
    } catch { /* The overlay remains available with the system preferences. */ }
  }
  await loadHudPreferences();

  const toLocal = (x: number, y: number) => toLocalPoint(m, x, y);
  const onMonitor = (p: { x: number; y: number }) => isOnMonitor(m, p);
  let pos: { x: number; y: number } | null = null;
  let currentActionId: string | null = null;
  let activeQuestionId: string | null = null;
  let activeQuestionText = "";
  let questionPos: { x: number; y: number } | null = null;
  let questionHideTimer: number | null = null;
  let showTimer: number | null = null;
  let ownsTarget = m.primary;
  let hudTask: string | null = null;
  let navigationStep = "";
  let lastKind = "action";
  let lastLabel = "";
  const easing = "cubic-bezier(.22,.7,.21,1)";

  function travel(node: HTMLElement, transform: string, duration: number): void {
    // Animate from the currently displayed position, even if another step
    // interrupts the previous movement. First placement is always instant.
    const start = duration ? getComputedStyle(node).transform : "";
    node.getAnimations().forEach((animation) => animation.cancel());
    node.style.transform = transform;
    if (duration && start && start !== "none") {
      node.animate([{ transform: start }, { transform }], { duration, easing });
    }
  }
  function place(p: { x: number; y: number }, duration = 0): void {
    const ms = pos && !reduced() ? duration : 0;
    const transforms = cursorTransforms(p);
    travel(cursor, transforms.cursor, ms);
    travel(halo, transforms.halo, ms);
    pos = p;
    if (caption.classList.contains("visible")) positionCaption();
  }
  function showCursor(visible: boolean): void {
    cursor.classList.toggle("visible", visible);
    halo.classList.toggle("visible", visible && ["keys", "element", "type"].includes(lastKind));
  }
  function ripple(p: { x: number; y: number }, kind: "action" | "ok" | "fail" = "action"): void {
    const el = h("div", { class: "hud-ripple " + kind });
    if (reduced()) el.classList.add("static");
    el.style.left = p.x + "px";
    el.style.top = p.y + "px";
    canvas.append(el);
    window.setTimeout(() => el.remove(), 750);
  }
  function drawTrail(a: { x: number; y: number }, b: { x: number; y: number }, duration: number): void {
    trailLine.setAttribute("x1", String(a.x)); trailLine.setAttribute("y1", String(a.y));
    trailLine.setAttribute("x2", String(b.x)); trailLine.setAttribute("y2", String(b.y));
    trailLine.setAttribute("opacity", "0.85");
    if (duration) {
      trailLine.setAttribute("pathLength", "1");
      trailLine.setAttribute("stroke-dasharray", "1");
      trailLine.animate([{ strokeDashoffset: "1" }, { strokeDashoffset: "0" }], { duration, easing });
    }
  }
  function clearTimers(): void {
    if (showTimer !== null) { window.clearTimeout(showTimer); showTimer = null; }
    trailLine.getAnimations().forEach((animation) => animation.cancel());
    trailLine.setAttribute("opacity", "0");
    pointer.getAnimations().forEach((animation) => animation.cancel());
    canvas.querySelectorAll(".hud-ripple").forEach((el: Element) => el.remove());
  }
  function hideQuestion(): void {
    if (questionHideTimer !== null) { window.clearTimeout(questionHideTimer); questionHideTimer = null; }
    questionEl.className = "hud-question";
    activeQuestionId = null;
    activeQuestionText = "";
    questionPos = null;
  }
  function positionQuestion(): void {
    const p = questionPos;
    if (!p) return;
    const w = questionEl.offsetWidth || 320;
    const hgt = questionEl.offsetHeight || 130;
    const placed = clampQuestionPosition(p, w, hgt, W, H);
    questionEl.style.left = placed.x + "px";
    questionEl.style.top = placed.y + "px";
  }
  function renderQuestion(questionText: string, status: string, statusKind: string): void {
    questionEl.replaceChildren(
      h("div", { class: "hud-q-head" },
        h("span", { class: "hud-q-kind" }, t("questionHeading")),
        h("span", { class: "hud-q-voice" }, icon("mic", "icon icon-sm")),
      ),
      h("div", { class: "hud-q-text" }, questionText),
      h("div", { class: "hud-q-status " + statusKind }, status),
      h("div", { class: "hud-q-hint" }, t("questionHint")),
    );
    questionEl.className = "hud-question visible";
    requestAnimationFrame(() => positionQuestion());
  }
  function updateQuestionStatus(status: string, statusKind: string): void {
    const el = questionEl.querySelector(".hud-q-status");
    if (el) {
      el.className = "hud-q-status " + statusKind;
      el.textContent = status;
    }
  }
  function applyQuestion(ev: any): void {
    if (!ev) return;
    if (ev.active) {
      const decision = resolveQuestionAnchor(
        m,
        ev,
        Boolean(typeof ev.x === "number" && typeof ev.y === "number" && pos && onMonitor(pos)),
        pos,
      );
      if (!decision) {
        // The question belongs to another monitor's HUD window.
        if (activeQuestionId === ev.questionId) hideQuestion();
        return;
      }
      const anchor = decision.anchor;
      currentActionId = null;
      if (decision.placeCursor) {
        place(anchor);
        showCursor(true);
      }
      clearTimers();
      if (questionHideTimer !== null) { window.clearTimeout(questionHideTimer); questionHideTimer = null; }
      activeQuestionId = ev.questionId;
      activeQuestionText = String(ev.question ?? "");
      questionPos = anchor;
      caption.className = "hud-caption";
      showCursor(true);
      renderQuestion(activeQuestionText, String(ev.error ?? t("questionWaiting")), ev.error ? "error" : "waiting");
    } else if (ev.questionId === activeQuestionId) {
      if (ev.answer) {
        updateQuestionStatus(t("questionYou") + ": " + ev.answer, "answer");
      } else if (ev.error) {
        updateQuestionStatus(String(ev.error), "error");
      }
      const id = activeQuestionId;
      if (questionHideTimer !== null) window.clearTimeout(questionHideTimer);
      questionHideTimer = window.setTimeout(() => {
        questionHideTimer = null;
        if (activeQuestionId === id) hideQuestion();
      }, 1800);
    }
  }
  function applyQuestionDictation(ev: any): void {
    if (!activeQuestionId) return;
    const next = questionStatusFromDictation(ev, {
      listening: t("questionListening"),
      you: t("questionYou"),
    });
    if (next) updateQuestionStatus(next.status, next.kind);
  }
  function hideAll(): void {
    clearTimers();
    caption.className = "hud-caption";
    hideQuestion();
    showCursor(false);
    pos = null;
    currentActionId = null;
  }
  function renderCaption(kind: string, label: string, result?: { ok: boolean }): void {
    const kindText = normalizeHudKind(kind);
    const mark = result ? (result.ok ? "✓" : "✗") : "";
    const resultEl = h("span", { class: "hud-result" + (result ? (result.ok ? " ok" : " fail") : "") }, mark);
    caption.replaceChildren(
      h("span", { class: "hud-live-dot" }),
      h("span", { class: "hud-kind" }, kindText),
      h("span", { class: "hud-label" }, label || ""),
      resultEl,
    );
    caption.className = "hud-caption visible";
    caption.setAttribute("aria-label", ["OpenDive", kindText, label, mark].filter(Boolean).join(" "));
    positionCaption();
  }
  function positionCaption(): void {
    if (!caption.classList.contains("visible")) return;
    const w = caption.offsetWidth || 220;
    const hgt = caption.offsetHeight || 36;
    const placed = captionPosition(pos && onMonitor(pos) ? pos : null, w, hgt, W, H);
    caption.style.left = placed.x + "px";
    caption.style.top = placed.y + "px";
  }

  const annotations = new Map<string, { item: HudAnnotation; timer: number | null }>();
  let annotationExpiryTimer: number | null = null;
  function clearAnnotationExpiry(): void {
    if (annotationExpiryTimer !== null) {
      window.clearTimeout(annotationExpiryTimer);
      annotationExpiryTimer = null;
    }
  }
  function clearAnnotations(): void {
    clearAnnotationExpiry();
    if (annotations.size === 0) return;
    annotations.clear();
    annotationLayer.replaceChildren();
  }
  // A multi-stroke sketch arrives as several annotate calls. Keep every
  // transient annotation until the whole batch has been idle for the lifetime,
  // so earlier strokes do not vanish while later ones are still being drawn.
  function refreshAnnotationExpiry(): void {
    clearAnnotationExpiry();
    const hasTransient = [...annotations.values()].some((entry) => !entry.item.keep);
    if (!hasTransient) return;
    annotationExpiryTimer = window.setTimeout(() => {
      annotationExpiryTimer = null;
      for (const [id, entry] of [...annotations.entries()]) {
        if (!entry.item.keep) annotations.delete(id);
      }
      renderAnnotations();
    }, ANNOTATION_LIFETIME_MS);
  }
  function applyAnnotationEvent(ev: any): void {
    if (ev.clear) { clearAnnotations(); return; }
    if (ev.removeId) {
      annotations.delete(String(ev.removeId));
      refreshAnnotationExpiry();
      renderAnnotations();
      return;
    }
    const item = ev.annotation as HudAnnotation | null | undefined;
    if (!item || !item.id) return;
    annotations.set(item.id, { item, timer: null });
    refreshAnnotationExpiry();
    renderAnnotations();
  }
  function renderAnnotations(): void {
    annotationLayer.replaceChildren();
    if (annotations.size === 0) return;
    const { width: cssW, height: cssH } = monitorCssSize(m);
    const items = [...annotations.values()]
      .map((entry) => entry.item)
      .filter((item) => annotationVisibleOnMonitor(m, item));
    if (items.length === 0) return;
    const svgNS = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(svgNS, "svg");
    svg.setAttribute("class", "hud-ann-svg");
    svg.setAttribute("viewBox", `0 0 ${cssW} ${cssH}`);
    const defs = document.createElementNS(svgNS, "defs");
    svg.append(defs);
    type PendingNote = { el: HTMLElement; x: number; y: number };
    const notes: PendingNote[] = [];
    let markerSeq = 0;
    const defaultAnchor = () => (pos && isOnMonitor(m, pos) ? pos : { x: cssW / 2, y: cssH / 2 });
    const addLabel = (text: string, x: number, y: number, color: string) => {
      const pill = h("div", { class: "hud-ann-note hud-ann-label" },
        h("span", { class: "hud-ann-dot" }), h("span", {}, text));
      pill.style.setProperty("--ann-accent", color);
      notes.push({ el: pill, x, y: y - 26 });
    };
    for (const item of items) {
      const shape = String(item.shape || "").toLowerCase();
      const color = annotationColor(item.color);
      const width = typeof item.strokeWidth === "number" && item.strokeWidth > 0 ? item.strokeWidth : undefined;
      const pts = (item.points ?? []).map((p) => toLocal(p.x, p.y));
      if (shape === "box" || shape === "highlight" || shape === "ellipse") {
        const isHighlight = shape === "highlight";
        if (pts.length < 2) continue;
        const x = Math.min(pts[0].x, pts[1].x);
        const y = Math.min(pts[0].y, pts[1].y);
        const w = Math.max(2, Math.abs(pts[1].x - pts[0].x));
        const hgt = Math.max(2, Math.abs(pts[1].y - pts[0].y));
        if (shape === "ellipse") {
          const el = document.createElementNS(svgNS, "ellipse");
          el.setAttribute("cx", String(x + w / 2));
          el.setAttribute("cy", String(y + hgt / 2));
          el.setAttribute("rx", String(w / 2 + 8));
          el.setAttribute("ry", String(hgt / 2 + 8));
          el.setAttribute("fill", isHighlight ? color : "none");
          el.setAttribute("fill-opacity", isHighlight ? "0.18" : "0");
          el.setAttribute("stroke", color);
          el.setAttribute("stroke-width", String(width ?? 3));
          svg.append(el);
        } else {
          const rect = document.createElementNS(svgNS, "rect");
          rect.setAttribute("x", String(x - 4));
          rect.setAttribute("y", String(y - 4));
          rect.setAttribute("width", String(w + 8));
          rect.setAttribute("height", String(hgt + 8));
          rect.setAttribute("rx", "6");
          rect.setAttribute("fill", color);
          rect.setAttribute("fill-opacity", isHighlight ? "0.20" : "0.06");
          rect.setAttribute("stroke", color);
          rect.setAttribute("stroke-width", String(width ?? (isHighlight ? 2 : 3)));
          svg.append(rect);
        }
        if (item.label) addLabel(String(item.label), x, y, color);
      } else if (shape === "circle") {
        if (pts.length < 1) continue;
        const radius = Math.max(6, (item.radius ?? 40) / (m.scale || 1));
        const el = document.createElementNS(svgNS, "ellipse");
        el.setAttribute("cx", String(pts[0].x));
        el.setAttribute("cy", String(pts[0].y));
        el.setAttribute("rx", String(radius));
        el.setAttribute("ry", String(radius));
        el.setAttribute("fill", color);
        el.setAttribute("fill-opacity", "0.05");
        el.setAttribute("stroke", color);
        el.setAttribute("stroke-width", String(width ?? 3));
        svg.append(el);
        if (item.label) addLabel(String(item.label), pts[0].x - radius, pts[0].y - radius, color);
      } else if (shape === "line" || shape === "arrow") {
        if (pts.length < 2) continue;
        const line = document.createElementNS(svgNS, "line");
        line.setAttribute("x1", String(pts[0].x));
        line.setAttribute("y1", String(pts[0].y));
        line.setAttribute("x2", String(pts[1].x));
        line.setAttribute("y2", String(pts[1].y));
        line.setAttribute("stroke", color);
        line.setAttribute("stroke-width", String(width ?? 3.5));
        line.setAttribute("stroke-linecap", "round");
        if (shape === "arrow") {
          const markerId = `hud-arrow-${markerSeq++}`;
          const marker = document.createElementNS(svgNS, "marker");
          marker.setAttribute("id", markerId);
          marker.setAttribute("markerWidth", "10");
          marker.setAttribute("markerHeight", "8");
          marker.setAttribute("refX", "8");
          marker.setAttribute("refY", "4");
          marker.setAttribute("orient", "auto-start-reverse");
          const head = document.createElementNS(svgNS, "polygon");
          head.setAttribute("points", "0 0, 10 4, 0 8");
          head.setAttribute("fill", color);
          marker.append(head);
          defs.append(marker);
          line.setAttribute("marker-end", `url(#${markerId})`);
        }
        svg.append(line);
        if (item.label) addLabel(String(item.label), pts[0].x, pts[0].y, color);
      } else if (shape === "stroke" || shape === "pen" || shape === "marker") {
        if (pts.length < 2) continue;
        const path = document.createElementNS(svgNS, "path");
        path.setAttribute("d", pts.map((p, i) => `${i === 0 ? "M" : "L"}${p.x} ${p.y}`).join(" "));
        path.setAttribute("fill", "none");
        path.setAttribute("stroke", color);
        path.setAttribute("stroke-width", String(width ?? (shape === "marker" ? 16 : 3.5)));
        path.setAttribute("stroke-linecap", "round");
        path.setAttribute("stroke-linejoin", "round");
        if (shape === "marker") path.setAttribute("stroke-opacity", "0.45");
        svg.append(path);
        if (item.label) addLabel(String(item.label), pts[0].x, pts[0].y, color);
      } else if (shape === "label") {
        if (!item.text) continue;
        const p = pts[0] ?? defaultAnchor();
        addLabel(String(item.text), p.x, p.y, color);
      } else if (shape === "card") {
        if (!item.text) continue;
        const p = pts[0] ?? defaultAnchor();
        const card = h("div", { class: "hud-ann-note hud-ann-card" },
          h("div", { class: "hud-ann-head" }, h("span", { class: "hud-ann-dot" }), h("span", {}, "OpenDive")),
          h("div", { class: "hud-ann-text" }, String(item.text)));
        card.style.setProperty("--ann-accent", color);
        notes.push({ el: card, x: p.x + 18, y: p.y + 16 });
      } else if (shape === "text") {
        if (!item.text) continue;
        const p = pts[0] ?? defaultAnchor();
        const note = h("div", { class: "hud-ann-note hud-ann-text" },
          h("span", { class: "hud-ann-dot" }), h("span", {}, String(item.text)));
        note.style.setProperty("--ann-accent", color);
        notes.push({ el: note, x: p.x + 18, y: p.y + 16 });
      }
    }
    annotationLayer.append(svg);
    for (const pending of notes) {
      annotationLayer.append(pending.el);
      const nw = pending.el.offsetWidth || 220;
      const nh = pending.el.offsetHeight || 44;
      pending.el.style.left = Math.max(8, Math.min(pending.x, Math.max(8, cssW - nw - 8))) + "px";
      pending.el.style.top = Math.max(8, Math.min(pending.y, Math.max(8, cssH - nh - 8))) + "px";
    }
  }
  function applyCursor(ev: any): void {
    if (!ev || !ev.active) { hideAll(); return; }
    const hasPoint = typeof ev.x === "number" && typeof ev.y === "number";
    const hasTarget = typeof ev.toX === "number" && typeof ev.toY === "number";
    const from = hasPoint ? toLocal(ev.x, ev.y) : null;
    const to = hasTarget ? toLocal(ev.toX, ev.toY) : null;
    // Every display sees the event. Remember the same owner across actions
    // without coordinates, including when a drag crosses a display boundary.
    const target = ev.kind === "drag" && to ? to : from;
    if (target) ownsTarget = shouldHandleCursorEvent(m, true, target, false);
    if (!ownsTarget) {
      if (activeQuestionId && !questionHideTimer) hideQuestion();
      clearTimers();
      caption.className = "hud-caption";
      showCursor(false);
      currentActionId = null;
      pos = null;
      return;
    }
    if (questionHideTimer === null) hideQuestion();
    clearTimers();
    lastKind = String(ev.kind ?? "action");
    // Never echo raw action summaries (paths, typed content, UIA IDs).
    lastLabel = lastKind === "keys" || lastKind === "element" ? navigationStep : "";
    currentActionId = ev.actionId ?? null;
    const duration = reduced() ? 0 : Math.max(0, Number(ev.pacingMs ?? 120) - 25);
    if (target) {
      if (lastKind === "drag" && from && onMonitor(from)) {
        place(from);
        showCursor(true);
        ripple(from, "action");
        if (to && onMonitor(to)) drawTrail(from, to, duration);
        place(to ?? target, duration);
      } else {
        place(target, duration);
        showCursor(true);
      }
      if (!reduced() && (lastKind === "click" || lastKind === "scroll" || lastKind === "drag")) {
        const rippleAt = lastKind === "drag" && to ? to : target;
        showTimer = window.setTimeout(() => {
          ripple(rippleAt, "action");
          showTimer = null;
        }, duration);
      }
    } else {
      pos = null;
      // A coordinate-less action with no real anchor is activity, not a
      // pointing gesture. Its caption suffices; do not invent a target.
      showCursor(false);
    }
    renderCaption(lastKind, lastLabel);
  }
  function applyResult(ev: any): void {
    if (!ev) return;
    const ok = resultMatchesAction(ev, currentActionId);
    if (ok === null) return;
    renderCaption(lastKind, lastLabel, { ok });
    if (pos) ripple(pos, ok ? "ok" : "fail");
    if (ok && pos && !reduced() && (lastKind === "click" || lastKind === "drag")) {
      pointer.animate([{ transform: "scale(1)" }, { transform: "scale(.84)" }, { transform: "scale(1)" }],
        { duration: 185, easing: "ease-out" });
    }
  }

  if (isTauri()) {
    try {
      await getCurrentWindow().listen<{
        id: number; bounds: { x: number; y: number; width: number; height: number };
        scaleFactor: number; isPrimary: boolean;
      }>("opendive://hud-monitor", ({ payload }) => {
        if (payload.id !== m.id) return;
        Object.assign(m, payload.bounds, { scale: payload.scaleFactor, primary: payload.isPrimary });
        ({ width: W, height: H } = monitorCssSize(m));
        trailSvg.setAttribute("viewBox", "0 0 " + W + " " + H);
        positionQuestion();
        positionCaption();
      });
    } catch { /* keep the initial geometry if this window cannot subscribe */ }
  }
  await onEvent((envelope) => {
    const ev = envelope.event as any;
    if (!ev) return;
    // A previous task can finish after the next task has already begun.
    if (hudTask && ev.taskId && ev.taskId !== hudTask) return;
    if (ev.type === "settings_changed") {
      void loadHudPreferences();
    } else if (ev.type === "task_progress") {
      navigationStep = String(ev.note ?? "");
    } else if (ev.type === "agent_cursor") {
      applyCursor(ev);
    } else if (ev.type === "agent_question") {
      applyQuestion(ev);
    } else if (ev.type === "screen_annotation") {
      applyAnnotationEvent(ev);
    } else if (ev.type === "dictation" && ev.scope === "question") {
      applyQuestionDictation(ev);
    } else if (ev.type === "task_action_result") {
      applyResult(ev);
    } else if (ev.type === "task_created") {
      hudTask = ev.task?.id ?? null;
      ownsTarget = m.primary;
      navigationStep = "";
      hideAll();
      clearAnnotations();
    } else if ((ev.type === "task_finished" || ev.type === "task_state_changed")
      && ["completed", "failed"].includes(ev.state) && currentActionId) {
      if (showTimer !== null) window.clearTimeout(showTimer);
      showTimer = window.setTimeout(hideAll, ev.state === "failed" ? 1200 : 650);
    } else if (ev.type === "task_finished" || ev.type === "emergency_stop") {
      if (ev.type === "emergency_stop" && !ev.active) return;
      if (ev.type === "emergency_stop") clearAnnotations();
      hideAll();
    } else if (ev.type === "task_state_changed" && ["completed", "failed", "cancelled"].includes(ev.state)) {
      hideAll();
    }
  });
  // Pick up an action that started before this HUD window finished loading.
  try {
    const last = await api.getLastAgentCursor();
    if (last && (last as any).active && !hudTask && !currentActionId && !activeQuestionId) {
      hudTask = (last as any).taskId ?? null;
      applyCursor(last);
    }
  } catch { /* ignore */ }
  try {
    const lastQ = await api.getLastAgentQuestion();
    if (lastQ && (lastQ as any).active) applyQuestion(lastQ);
  } catch { /* ignore */ }
}

// ---------------------------------------------------------------------------
// Minimal companion mode: a single orb with a pointer cursor and one
// pause/resume control. No chat UI. It hears you continuously and routes
// spoken instructions to Live Mode (which sees the screen and acts).
// ---------------------------------------------------------------------------
/** Used only for a pending permission request in minimal mode. */
async function initConsent(): Promise<void> {
  const snapshot = await snapshotWithRetry();
  setLang(snapshot.settings.execution.language === "es" ? "es" : "en");
  document.documentElement.dataset.theme = snapshot.settings.execution.theme === "light" ? "light" : "dark";
  document.body.classList.add("consent-body");
  const local = (es: string, en: string) => getLang() === "es" ? es : en;
  let requestId: string | null = null;
  let generation = 0;
  async function refresh(): Promise<void> {
    const currentGeneration = ++generation;
    const pending = await api.pendingConfirmations();
    if (currentGeneration !== generation) return;
    const request = pending[0];
    const root = $("#app")!;
    if (!request) {
      requestId = null;
      root.replaceChildren(h("p", { class: "hint" }, local("No hay permisos pendientes", "No pending decisions")));
      return;
    }
    // Preserve focus and the exact request being reviewed across unrelated events.
    if (requestId === request.id && root.childElementCount > 0) return;
    requestId = request.id;
    const status = h("p", { role: "status", "aria-live": "polite", class: "hint" });
    const deny = h("button", { class: "btn" }, t("deny")) as HTMLButtonElement;
    const approve = h("button", { class: "btn btn-primary" }, t("approveOnce")) as HTMLButtonElement;
    async function respond(allowed: boolean): Promise<void> {
      deny.disabled = approve.disabled = true;
      try {
        await api.respondConfirmation(request.id, allowed, allowed ? "once" : undefined);
        requestId = null;
        await refresh();
      } catch (err) {
        status.textContent = errorMessage(err);
        deny.disabled = approve.disabled = false;
      }
    }
    deny.onclick = () => void respond(false);
    approve.onclick = () => void respond(true);
    root.replaceChildren(h("section", { class: "consent-sheet", "aria-label": t("confirmTitle") },
      h("div", { class: "row" }, cursorMarkSvg("brand-mark cursor-mark"), h("strong", {}, "OpenDive"), h("span", { class: "spacer" }),
        h("span", { class: `risk risk_${request.risk}` }, riskLabel(request.risk))),
      h("h2", {}, t("confirmTitle")),
      h("p", { class: "confirm-summary" }, request.summary),
      h("p", { class: "confirm-consequences" }, request.consequences),
      h("details", {}, h("summary", {}, local("Detalles de la acción", "Action details")),
        h("pre", { class: "confirm-action mono" }, JSON.stringify(request.action, null, 2))),
      h("div", { class: "row consent-buttons" }, deny, approve), status,
    ));
    deny.focus();
  }
  await onEvent(envelope => {
    if (["confirmation_requested", "confirmation_resolved"].includes(envelope.event.type)) void refresh().catch(() => {});
  });
  await refresh();
}

async function initOrb(): Promise<void> {
  document.documentElement.dataset.theme = "dark";
  document.documentElement.dataset.motion = "full";
  document.body.classList.add("orb-body");
  let lang: "en" | "es" = "en";
  let muted = false;
  let globalStop = false;
  let active = false;
  let taskActive = false;
  let emergency = false;
  let phase = "idle";
  try {
    const snap = await snapshotWithRetry();
    lang = snap.settings.execution.language === "es" ? "es" : "en";
    setLang(lang);
    document.documentElement.dataset.motion = snap.settings.execution.reduceMotion ? "reduce" : "full";
    muted = Boolean(snap.voice.muted);
    globalStop = Boolean(snap.stopHotkeyRegistered);
    emergency = snap.emergencyActive;
    active = !emergency && snap.voice.listening;
    taskActive = !emergency && Boolean(snap.activeTask);
  } catch { /* the orb remains paused if its state is unknown */ }
  const labels = lang === "es"
    ? {
        start: "Companion: empezar a escuchar",
        pause: "Companion: pausar escucha y acciones",
        error: "No se pudo iniciar la voz continua. Configura un motor ASR en Ajustes → Voz, o pulsa para reintentar.",
        pauseError: "No se pudo confirmar la pausa. Vuelve a pulsar para reintentar.",
        exitError: "No se pudo restaurar la ventana. Pulsa Esc para reintentar.",
        exit: "Esc o clic derecho para volver a la ventana principal.",
        stopped: "Parada activa. El micrófono no se reanudará solo.",
      }
    : {
        start: "Companion: start listening",
        pause: "Companion: pause listening and actions",
        error: "Could not start continuous voice. Configure speech recognition in Settings → Voice, or click to retry.",
        pauseError: "Could not confirm pause. Activate the button again to retry.",
        exitError: "Could not restore the main window. Press Escape to retry.",
        exit: "Escape or right-click to return to the main window.",
        stopped: "Emergency stop is active. The microphone will not resume on its own.",
      };
  const orb = h("button", {
    class: "orb", id: "orb", type: "button", "aria-describedby": "orb-announcement",
    "aria-label": labels.start, "aria-pressed": "false",
  }, cursorMarkSvg("orb-mark cursor-mark"), h("span", { class: "orb-ring", "aria-hidden": "true" }), h("span", { class: "orb-badge", "aria-hidden": "true" })) as HTMLButtonElement;
  const announcement = h("span", { id: "orb-announcement", class: "orb-announcement", role: "status", "aria-live": "polite" });
  $("#app")!.replaceChildren(orb, announcement);
  let pending: "resume" | "pause" | "exit" | null = null;
  let revision = 0;
  let lastError = "";
  function render(): void {
    const st = lastError ? "error" : taskActive || pending ? "working" : active ? deriveOrbState(true, false, false, phase) : "paused";
    orb.dataset.state = st;
    orb.classList.toggle("paused", !active);
    orb.classList.toggle("error", Boolean(lastError));
    orb.setAttribute("aria-pressed", String(active));
    orb.setAttribute("aria-busy", String(Boolean(pending)));
    const label = active ? labels.pause : labels.start;
    const muteHint = muted ? (lang === "es" ? " · Voz silenciada" : " · Voice output muted") : "";
    const message = (emergency ? labels.stopped + " " : lastError ? lastError + " " : "") + labels.exit;
    orb.title = label + muteHint + " · " + message + (globalStop ? " · Ctrl+Alt+Esc" : "");
    orb.setAttribute("aria-label", label + muteHint);
    if (announcement.textContent !== message) announcement.textContent = message;
    if (st !== "listening") orb.style.setProperty("--mic", "0");
    const badge = orb.querySelector(".orb-badge");
    if (badge) badge.replaceChildren(h("span", { class: active ? "orb-stop-square" : "orb-play" }));
  }
  async function resume(): Promise<void> {
    if (pending || emergency) return;
    const request = ++revision;
    pending = "resume";
    lastError = "";
    render();
    try {
      await api.companionResume();
      if (request === revision && !emergency) {
        active = true;
        phase = "listening";
      }
    } catch (err) {
      if (request === revision) lastError = labels.error + " " + errorMessage(err);
    } finally {
      if (request === revision) { pending = null; render(); }
    }
  }
  async function pause(): Promise<void> {
    if (pending) return;
    const request = ++revision;
    pending = "pause";
    lastError = "";
    render();
    try {
      await api.companionPause();
      if (request === revision) { active = false; taskActive = false; phase = "idle"; }
    } catch (err) {
      // Keep the last known capture state. A failed IPC reply is not proof
      // the microphone or a pending task has stopped.
      if (request === revision) lastError = labels.pauseError + " " + errorMessage(err);
    } finally {
      if (request === revision) { pending = null; render(); }
    }
  }
  async function leave(): Promise<void> {
    if (pending === "exit") return;
    ++revision;
    pending = "exit";
    lastError = "";
    render();
    try {
      await api.companionExit();
      active = false;
      taskActive = false;
      phase = "idle";
    } catch (err) {
      lastError = labels.exitError + " " + errorMessage(err);
    } finally {
      pending = null;
      render();
    }
  }
  orb.onclick = () => { if (active || taskActive) void pause(); else void resume(); };
  orb.oncontextmenu = (ev: MouseEvent) => { ev.preventDefault(); void leave(); };
  document.addEventListener("keydown", (ev) => {
    if (ev.key === "Escape" && !ev.repeat) { ev.preventDefault(); void leave(); }
  });
  await onEvent((envelope) => {
    const ev = envelope.event as any;
    if (!ev) return;
    if (ev.type === "emergency_stop") {
      emergency = Boolean(ev.active);
      if (emergency) {
        active = false;
        taskActive = false;
        phase = "idle";
        if (pending !== "exit") { ++revision; pending = null; }
      }
    } else if (ev.type === "voice") {
      if (emergency || pending === "exit") return;
      const inner = ev.event ?? {};
      if (inner.type === "audio_level") {
        if (active) orb.style.setProperty("--mic", normalizeMicLevel(Number(inner.rms || 0)).toFixed(3));
        return;
      }
      if (inner.type === "output_muted") {
        muted = Boolean(inner.muted);
      } else if (inner.type === "state_changed") {
        const vst = String(inner.state ?? "");
        phase = vst;
        if (vst === "idle") {
          active = false;
        } else if (active || pending === "resume") {
          active = isOrbVoiceActive(vst);
        }
      } else if (inner.type === "error") {
        active = false;
        phase = "idle";
        lastError = String(inner.message || labels.error);
      }
    } else if (ev.type === "task_created" || ev.type === "task_progress" || ev.type === "task_action_proposed" || ev.type === "agent_cursor") {
      if (!emergency && (ev.type !== "agent_cursor" || ev.active)) taskActive = true;
    } else if (ev.type === "task_state_changed") {
      taskActive = !emergency && !["completed", "failed", "cancelled"].includes(String(ev.state));
    } else if (ev.type === "task_finished") {
      taskActive = false;
    } else if (ev.type === "notice" && ev.level === "error") {
      lastError = String(ev.message || labels.error);
    }
    render();
  });
  // Entering the presentation mode alone does not request microphone access.
  render();
}

// ---------------------------------------------------------------------------
// Minimal top-center working pill (Listening / current reasoning / stop)
// ---------------------------------------------------------------------------
async function initStatusBar(): Promise<void> {
  document.documentElement.dataset.theme = "dark";
  document.documentElement.dataset.motion = "full";
  document.body.classList.add("status-body");
  const mark = cursorMarkSvg("status-mark cursor-mark");
  const dot = h("span", { class: "status-dot", "aria-hidden": "true" });
  const vizBars = [0, 1, 2, 3, 4].map(() => h("i"));
  const vizEl = h("span", { class: "status-viz", "aria-hidden": "true" }, ...vizBars);
  const micHistory = [0, 0, 0, 0, 0];
  const applyMicLevel = (rms: number): void => {
    micHistory.shift();
    micHistory.push(normalizeMicLevel(rms));
    vizBars.forEach((bar, i) => bar.style.setProperty("--h", micHistory[i].toFixed(3)));
  };
  // Announce phase changes, not each token, microphone sample or button label.
  const labelEl = h("span", { class: "status-label", role: "status", "aria-live": "polite", "aria-atomic": "true" });
  const detailEl = h("span", { class: "status-detail", dir: "auto" });
  const reviewBtn = h("button", {
    class: "status-review hidden", type: "button", onclick: () => void reviewRequest(),
  }) as HTMLButtonElement;
  const stopBtn = h("button", {
    class: "status-stop", type: "button", title: "Stop", "aria-label": "Stop", "aria-keyshortcuts": "Escape",
    onclick: () => void stopFromStatusBar(),
  }, h("span", { class: "status-stop-square", "aria-hidden": "true" })) as HTMLButtonElement;
  const pill = h("div", { class: "status-pill" }, mark, dot, vizEl, labelEl, detailEl, reviewBtn, stopBtn);
  $("#app")!.replaceChildren(pill);

  let tracker = initialStatusTracker();
  let visible = false;
  let stopping = false;
  let duringStop: ReturnType<typeof initialStatusTracker> | null = null;
  let failure: "stopFailed" | "reviewFailed" | null = null;
  let visibility = Promise.resolve();
  function render(): void {
    const snap = deriveStatus(tracker);
    const show = snap.active || stopping || !!failure;
    const review = snap.mode === "review" && !stopping;
    const mode = failure ?? (stopping ? "stopping" : snap.mode);
    pill.dataset.mode = mode;
    const label = show ? t(mode) : "";
    if (labelEl.textContent !== label) labelEl.textContent = label;
    const detail = stopping || failure ? "" : snap.detail;
    if (detailEl.textContent !== detail) detailEl.textContent = detail;
    detailEl.classList.toggle("hidden", !detail);
    reviewBtn.classList.toggle("hidden", !review);
    stopBtn.setAttribute("aria-disabled", String(stopping));
    if (mode !== "listening") {
      micHistory.fill(0);
      vizBars.forEach((bar) => bar.style.setProperty("--h", "0"));
    }
    pill.classList.toggle("visible", show);
    if (visible !== show) {
      visible = show;
      // Preserve ordering when short tasks finish before the first IPC returns.
      visibility = visibility.then(() => api.statusBarVisible(show)).catch(() => {
        if (visible === show) visible = !show;
      });
    }
  }

  async function reviewRequest(): Promise<void> {
    if (stopping || !tracker.pending.length) return;
    failure = null;
    render();
    try {
      // Navigation only. Decisions belong exclusively to the main dialog.
      await api.expandOverlay();
    } catch {
      if (tracker.pending.length) failure = "reviewFailed";
      render();
    }
  }

  async function stopFromStatusBar(): Promise<void> {
    if (stopping || !visible) return;
    stopping = true;
    duringStop = initialStatusTracker(tracker.emergencyActive);
    failure = null;
    render();
    try {
      await api.statusStop();
      // An acknowledgement must not erase a newer task or permission.
      tracker = duringStop;
    } catch {
      // Keep Stop reachable when cancellation cannot be confirmed.
      failure = "stopFailed";
    } finally {
      stopping = false;
      duringStop = null;
      render();
    }
  }
  window.addEventListener("keydown", (ev) => {
    if (!visible || ev.key !== "Escape" || ev.repeat || ev.isComposing || ev.ctrlKey || ev.altKey || ev.metaKey || ev.shiftKey) return;
    ev.preventDefault();
    void stopFromStatusBar();
  });

  // Attach before awaiting the (potentially slow) startup snapshot. Replay
  // events received meanwhile, excluding high-frequency meter samples.
  let startup: T.CompanionEventEnvelope["event"][] | null = [];
  await onEvent(({ event: ev }) => {
    if (!ev) return;
    if (ev.type === "voice" && (ev.event as any)?.type === "audio_level") {
      if (pill.dataset.mode === "listening") applyMicLevel(Number((ev.event as any).rms || 0));
      return;
    }
    if (startup) {
      startup.push(ev);
      if (startup.length > 256) startup.shift();
      return;
    }
    // Keep raw paths, URL parameters and UI Automation IDs out of the
    // always-on-top pill. Full details remain in permission requests.
    const statusEvent = ev.type === "agent_cursor"
      ? { ...ev, label: t("hud_" + ev.kind) }
      : ev.type === "task_action_proposed" ? { ...ev, summary: "" } : ev;
    tracker = reduceStatusEvent(tracker, statusEvent);
    if (duringStop) duringStop = reduceStatusEvent(duringStop, statusEvent);
    if (!tracker.pending.length && failure === "reviewFailed") failure = null;
    if (ev.type === "emergency_stop" && ev.active) failure = null;
    render();
  });
  try {
    const snap = await snapshotWithRetry();
    setLang(snap.settings.execution.language === "es" ? "es" : "en");
    document.documentElement.dataset.motion = snap.settings.execution.reduceMotion ? "reduce" : "full";
    tracker = statusFromSnapshot(snap);
  } catch { /* an unavailable startup snapshot must not disable live controls */ }
  for (const ev of startup) tracker = reduceStatusEvent(tracker, ev);
  startup = null;
  stopBtn.title = t("stop");
  stopBtn.setAttribute("aria-label", t("stop"));
  reviewBtn.textContent = t("reviewRequest");
  render();
}

// ---------------------------------------------------------------------------
// Guide overlay window (transparent, click-through, created per monitor)
// ---------------------------------------------------------------------------
async function initGuideOverlay(): Promise<void> {
  document.body.classList.add("guide-body");
  const canvas = h("div", { class: "guide-canvas" });
  $("#app")!.replaceChildren(canvas);
  let guide: T.GuideSession | null = null;
  try {
    const snap = await snapshotWithRetry();
    state.snapshot = snap;
    applyAppearance();
    guide = snap.guide ?? null;
  } catch { /* ignore */ }
  const render = (): void => {
    canvas.replaceChildren();
    if (!guide || !guide.active) return;
    const visible = guide.steps.filter((s) => !s.stale && (s.monitorId == null || s.monitorId === GUIDE_MONITOR.id));
    if (visible.length === 0) return;
    const toLocal = (r: { x: number; y: number; width: number; height: number }) => ({
      x: (r.x - GUIDE_MONITOR.x) / GUIDE_MONITOR.scale,
      y: (r.y - GUIDE_MONITOR.y) / GUIDE_MONITOR.scale,
      width: r.width / GUIDE_MONITOR.scale,
      height: r.height / GUIDE_MONITOR.scale,
    });
    const current = guide.steps.find((s) => s.index === guide!.currentStep);
    const svgNS = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(svgNS, "svg");
    svg.setAttribute("class", "guide-svg");
    svg.setAttribute("viewBox", `0 0 ${GUIDE_MONITOR.width / GUIDE_MONITOR.scale} ${GUIDE_MONITOR.height / GUIDE_MONITOR.scale}`);
    // Dim everything, then cut out the current target.
    if (current && !current.stale && (current.monitorId == null || current.monitorId === GUIDE_MONITOR.id)) {
      const r = toLocal(current.rect);
      const path = document.createElementNS(svgNS, "path");
      const W = GUIDE_MONITOR.width / GUIDE_MONITOR.scale;
      const H = GUIDE_MONITOR.height / GUIDE_MONITOR.scale;
      const pad = 6;
      const x1 = r.x - pad, y1 = r.y - pad, x2 = r.x + r.width + pad, y2 = r.y + r.height + pad;
      path.setAttribute("d", `M0 0 H${W} V${H} H0 Z M${x1} ${y1} V${y2} H${x2} V${y1} Z`);
      path.setAttribute("fill", "rgba(0,0,0,0.32)");
      path.setAttribute("fill-rule", "evenodd");
      svg.append(path);
    }
    for (const step of visible) {
      const r = toLocal(step.rect);
      const isCurrent = step.index === guide.currentStep;
      const stroke = isCurrent ? "#9dbefe" : "rgba(157,190,254,0.55)";
      if (step.shape === "circle") {
        const c = document.createElementNS(svgNS, "ellipse");
        c.setAttribute("cx", String(r.x + r.width / 2));
        c.setAttribute("cy", String(r.y + r.height / 2));
        c.setAttribute("rx", String(r.width / 2 + 8));
        c.setAttribute("ry", String(r.height / 2 + 8));
        c.setAttribute("fill", "none");
        c.setAttribute("stroke", stroke);
        c.setAttribute("stroke-width", isCurrent ? "3" : "2");
        svg.append(c);
      } else {
        const rect = document.createElementNS(svgNS, "rect");
        const pad = 5;
        rect.setAttribute("x", String(r.x - pad));
        rect.setAttribute("y", String(r.y - pad));
        rect.setAttribute("width", String(r.width + pad * 2));
        rect.setAttribute("height", String(r.height + pad * 2));
        rect.setAttribute("rx", "4");
        rect.setAttribute("fill", isCurrent ? "rgba(157,190,254,0.12)" : "none");
        rect.setAttribute("stroke", stroke);
        rect.setAttribute("stroke-width", isCurrent ? "3" : "2");
        svg.append(rect);
        if (isCurrent && step.shape === "arrow") {
          const ax = Math.max(20, r.x - 46), ay = r.y + r.height / 2;
          const line = document.createElementNS(svgNS, "line");
          line.setAttribute("x1", String(ax - 26)); line.setAttribute("y1", String(ay));
          line.setAttribute("x2", String(ax + 14)); line.setAttribute("y2", String(ay));
          line.setAttribute("stroke", stroke); line.setAttribute("stroke-width", "3");
          line.setAttribute("marker-end", "url(#arrowhead)");
          const defs = document.createElementNS(svgNS, "defs");
          defs.innerHTML = `<marker id="arrowhead" markerWidth="8" markerHeight="6" refX="7" refY="3" orient="auto"><polygon points="0 0, 8 3, 0 6" fill="${stroke}"/></marker>`;
          svg.append(defs, line);
        }
      }
    }
    canvas.append(svg);
    if (current && !current.stale) {
      const idx = guide.steps.indexOf(current);
      canvas.append(h("div", { class: "guide-caption" },
        h("span", { class: "step-no" }, `${idx + 1}/${guide.steps.length}`),
        h("span", { class: "g-text" }, current.text),
      ));
    }
  };
  await onEvent((envelope) => {
    const ev = envelope.event as any;
    if (ev.type === "guide_updated") {
      guide = ev.guide as T.GuideSession;
      render();
    }
  });
  render();
}

// ---------------------------------------------------------------------------
// Global shortcuts & start
// ---------------------------------------------------------------------------
window.addEventListener("keydown", (ev) => {
  if ((WINDOW_VIEW === "main" || WINDOW_VIEW === "overlay") && state.snapshot
      && (ev.ctrlKey || ev.metaKey) && ev.shiftKey && !ev.altKey && !ev.isComposing) {
    const key = ev.key.toLowerCase();
    if (key === "e" || (key === "v" && !state.confirmation)) {
      ev.preventDefault();
      if (!ev.repeat) {
        if (key === "e") void stopAllActivity();
        else void toggleContinuousVoice();
      }
      return;
    }
  }
  if (WINDOW_VIEW !== "main" || !state.snapshot) return;
  if (state.confirmation && !((ev.ctrlKey || ev.metaKey) && ev.shiftKey && ev.key.toLowerCase() === "e")) return;
  if (ev.key === "Escape" && !state.confirmation) {
    const modalRoot = $("#modal-root");
    if (modalRoot && modalRoot.childElementCount > 0) {
      ev.preventDefault();
      closeModal();
      return;
    }
    if (state.view !== "chat") switchView("chat");
  }
  if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "k") {
    ev.preventDefault();
    ($(".sidebar-search input") as HTMLInputElement | null)?.focus();
  }
  if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "n") {
    ev.preventDefault();
    newChat();
  }
  if ((ev.ctrlKey || ev.metaKey) && ev.shiftKey && ev.key.toLowerCase() === "l") {
    ev.preventDefault();
    switchView("live");
  }
  if ((ev.ctrlKey || ev.metaKey) && ev.shiftKey && ev.key.toLowerCase() === "m") {
    ev.preventDefault();
    void api.companionEnter().catch((err) => toast(errorMessage(err), "error"));
  }
});
let lastEscapeAt: number | null = null;
async function stopAllActivity(): Promise<void> {
  try {
    await api.emergencyStop();
    toast(getLang() === "es" ? "Actividad detenida" : "Activity stopped", "ok");
  } catch (err) { toast(errorMessage(err), "error"); }
}
// Kill switch: pressing Esc twice within one second stops everything
// (adapted from Freefall's double-Esc kill switch). Capture phase so it works
// even when a modal or input is focused; the single Esc behaviour is unchanged.
window.addEventListener("keydown", (ev) => {
  if (WINDOW_VIEW !== "main" && WINDOW_VIEW !== "overlay") return;
  if (ev.key !== "Escape" || ev.repeat || ev.ctrlKey || ev.altKey || ev.metaKey || ev.shiftKey) return;
  const now = performance.now();
  if (isDoubleEscape(lastEscapeAt, now)) {
    lastEscapeAt = null;
    ev.preventDefault();
    ev.stopImmediatePropagation();
    void stopAllActivity();
    return;
  }
  lastEscapeAt = now;
}, true);
if (window.matchMedia) {
  window.matchMedia("(prefers-color-scheme: light)").addEventListener?.("change", () => {
    if (state.snapshot?.settings.execution.theme === "system") applyAppearance();
  });
}
void bootstrap();