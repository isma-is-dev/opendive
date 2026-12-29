// Pure geometry and state helpers for the Live HUD overlay and composer
// keyboard/dictation handling. Kept DOM-free so they can be unit-tested with
// Node's built-in test runner (apps/desktop/tests/liveHudCore.test.ts).

export interface HudMonitor {
  id: number;
  x: number;
  y: number;
  width: number;
  height: number;
  scale: number;
  primary: boolean;
}

export interface HudPoint {
  x: number;
  y: number;
}

export interface QuestionAnchorDecision {
  anchor: HudPoint;
  placeCursor: boolean;
}

export interface QuestionLabels {
  listening: string;
  you: string;
}

/** Local CSS-pixel point inside a monitor for a physical screen coordinate. */
export function toLocalPoint(monitor: HudMonitor, x: number, y: number): HudPoint {
  const scale = monitor.scale || 1;
  return { x: (x - monitor.x) / scale, y: (y - monitor.y) / scale };
}

export function monitorCssSize(monitor: HudMonitor): { width: number; height: number } {
  const scale = monitor.scale || 1;
  return { width: monitor.width / scale, height: monitor.height / scale };
}

/** Half-open bounds ensure a point on a shared edge belongs to one monitor. */
export function isOnMonitor(monitor: HudMonitor, point: HudPoint, margin = 0): boolean {
  const { width, height } = monitorCssSize(monitor);
  return (
    point.x >= -margin &&
    point.y >= -margin &&
    point.x < width + margin &&
    point.y < height + margin
  );
}

/**
 * Whether this monitor's HUD window should render a cursor event. Coordinate
 * actions belong to the monitor that contains the point; coordinate-less
 * actions (typing, observing, opening apps) stay on the monitor that already
 * has the cursor or on the primary monitor.
 */
export function shouldHandleCursorEvent(
  monitor: HudMonitor,
  hasCoordinates: boolean,
  localPoint: HudPoint | null,
  hasCurrentPosition: boolean,
): boolean {
  if (hasCoordinates) {
    return localPoint !== null && isOnMonitor(monitor, localPoint);
  }
  if (hasCurrentPosition) {
    return true;
  }
  return monitor.primary;
}

/** Keep the caption clear of the pointer and inside the current display. */
export function captionPosition(
  target: HudPoint | null, width: number, height: number, screenW: number, screenH: number,
): HudPoint {
  const edge = 10;
  if (!target) return { x: (screenW - width) / 2, y: screenH - height - 32 };
  const x = target.x + 23 + width + edge <= screenW ? target.x + 23 : target.x - width - 14;
  const y = target.y + 27 + height + edge <= screenH ? target.y + 27 : target.y - height - 14;
  return {
    x: Math.max(edge, Math.min(x, screenW - width - edge)),
    y: Math.max(edge, Math.min(y, screenH - height - edge)),
  };
}

export function cursorTransforms(point: HudPoint): { cursor: string; halo: string } {
  return {
    cursor: `translate3d(${point.x - 4.3}px, ${point.y - 2.7}px, 0)`,
    halo: `translate3d(${point.x - 15}px, ${point.y - 15}px, 0)`,
  };
}

/**
 * Decide where a floating question should appear on this monitor.
 * `null` means the question belongs to another monitor's HUD window.
 */
export function resolveQuestionAnchor(
  monitor: HudMonitor,
  event: { x?: number | null; y?: number | null },
  hasCurrentPosition: boolean,
  currentPosition: HudPoint | null,
): QuestionAnchorDecision | null {
  const hasCoordinates = typeof event.x === "number" && typeof event.y === "number";
  if (hasCoordinates) {
    const local = toLocalPoint(monitor, event.x as number, event.y as number);
    if (!isOnMonitor(monitor, local)) {
      return null;
    }
    if (hasCurrentPosition && currentPosition && isOnMonitor(monitor, currentPosition)) {
      return { anchor: currentPosition, placeCursor: false };
    }
    return { anchor: local, placeCursor: true };
  }
  if (hasCurrentPosition && currentPosition && isOnMonitor(monitor, currentPosition)) {
    return { anchor: currentPosition, placeCursor: false };
  }
  if (monitor.primary) {
    const { width, height } = monitorCssSize(monitor);
    return { anchor: { x: width / 2, y: height / 2 }, placeCursor: true };
  }
  return null;
}

/** Place the question bubble next to the cursor, clamped inside the monitor. */
export function clampQuestionPosition(
  anchor: HudPoint,
  bubbleWidth: number,
  bubbleHeight: number,
  monitorWidth: number,
  monitorHeight: number,
): HudPoint {
  return {
    x: Math.min(Math.max(12, anchor.x + 22), Math.max(12, monitorWidth - bubbleWidth - 12)),
    y: Math.min(Math.max(12, anchor.y + 20), Math.max(12, monitorHeight - bubbleHeight - 12)),
  };
}

/** Translate a scoped Hex dictation event into the HUD question status line. */
export function questionStatusFromDictation(
  event: { active?: boolean; partial?: string; finalText?: string | null; error?: string | null },
  labels: QuestionLabels,
): { status: string; kind: "listening" | "answer" | "error" } | null {
  if (event.active) {
    const partial = String(event.partial ?? "");
    return { status: partial || labels.listening, kind: "listening" };
  }
  if (event.finalText) {
    return { status: `${labels.you}: ${event.finalText}`, kind: "answer" };
  }
  if (event.error) {
    return { status: String(event.error), kind: "error" };
  }
  return null;
}

/** Only the action result matching the currently displayed action updates the caption. */
export function resultMatchesAction(
  event: { actionId?: string | null; ok?: boolean },
  currentActionId: string | null,
): boolean | null {
  if (!currentActionId || event.actionId !== currentActionId) {
    return null;
  }
  return Boolean(event.ok);
}

/** Enter sends; Shift+Enter inserts a newline; IME composition never sends. */
/** Double-Esc kill switch window (Freefall-style): second Esc within 1 s stops everything. */
export const DOUBLE_ESCAPE_WINDOW_MS = 1000;
export function isDoubleEscape(
  previousEscapeAt: number | null,
  now: number,
  windowMs = DOUBLE_ESCAPE_WINDOW_MS,
): boolean {
  return previousEscapeAt !== null && now >= previousEscapeAt && now - previousEscapeAt <= windowMs;
}

export function isSendEnter(key: string, shiftKey: boolean, isComposing: boolean): boolean {
  return key === "Enter" && !shiftKey && !isComposing;
}

/** Append dictated text to the composer text without double spaces. */
export function mergeDictation(base: string, addition: string): string {
  const separator = base && addition && !/\s$/.test(base) ? " " : "";
  return base + separator + addition;
}

export function normalizeHudKind(kind: string | null | undefined): string {
  return (kind || "action").replace(/_/g, " ");
}

// ---------------------------------------------------------------------------
// Minimal top-center voice capsule. This is display state, never authority.
// ---------------------------------------------------------------------------

type VoicePhase = "idle" | "listening" | "capturing" | "transcribing" | "thinking" | "speaking";
type PendingReview = { id: string; taskId?: string | null };

export interface StatusTracker {
  emergencyActive: boolean;
  voicePhase: VoicePhase;
  voiceActive: boolean;
  voiceDetail: string;
  dictating: boolean;
  dictationDetail: string;
  pending: PendingReview[];
  chatStreaming: boolean;
  chatHasText: boolean;
  taskActive: boolean;
  guideActive: boolean;
  detail: string;
}

export interface StatusSnapshot {
  active: boolean;
  mode: "listening" | "transcribing" | "thinking" | "speaking" | "working" | "review";
  detail: string;
}

export function initialStatusTracker(emergencyActive = false): StatusTracker {
  return {
    emergencyActive,
    voicePhase: "idle",
    voiceActive: false,
    voiceDetail: "",
    dictating: false,
    dictationDetail: "",
    pending: [],
    chatStreaming: false,
    chatHasText: false,
    taskActive: false,
    guideActive: false,
    detail: "",
  };
}

interface VoiceSnapshot {
  state: string;
  listening: boolean;
  partial: string;
  speaking?: boolean;
}

/** Start the composer and the HUD from the same native voice signals. */
export function statusFromVoice(voice: VoiceSnapshot): StatusTracker {
  const state = reduceStatusEvent(initialStatusTracker(), { type: "voice", event: {
    type: "state_changed", state: voice.speaking ? "speaking" : voice.state,
  } });
  state.voiceActive = voice.listening;
  if (state.voiceActive) state.voiceDetail = voice.partial;
  return state;
}

/** Restore only live signals on webview startup; never resurrect a previous transcript. */
export function statusFromSnapshot(snap: {
  emergencyActive: boolean;
  voice: VoiceSnapshot;
  activeTask?: { state: string } | null;
  guide?: { active: boolean } | null;
  pendingConfirmations: PendingReview[];
}): StatusTracker {
  if (snap.emergencyActive) return initialStatusTracker(true);
  let state = statusFromVoice(snap.voice);
  state.taskActive = !!snap.activeTask && !isTerminal(snap.activeTask.state);
  state.guideActive = !!snap.guide?.active;
  for (const request of snap.pendingConfirmations) {
    state = reduceStatusEvent(state, { type: "confirmation_requested", request });
  }
  return state;
}

function isTerminal(state: string): boolean {
  return ["completed", "failed", "cancelled"].includes(state);
}

/** Keep the tail of live reasoning text, collapsed to a single line. */
export function clampStatusDetail(text: string, max = 72): string {
  const clean = String(text ?? "").replace(/\s+/g, " ").trim();
  if (clean.length <= max) return clean;
  return "…" + clean.slice(-(max - 1));
}

export function deriveStatus(state: StatusTracker): StatusSnapshot {
  // Review only opens the trusted dialog. Never echo a proposed action, grant
  // a permission or interpret speech as a decision in this window.
  if (state.pending.length) return { active: true, mode: "review", detail: "" };
  if (state.dictating) return { active: true, mode: "listening", detail: clampStatusDetail(state.dictationDetail) };
  if (state.voicePhase === "speaking") return { active: true, mode: "speaking", detail: "" };
  if (state.voicePhase === "capturing" || state.voicePhase === "transcribing") {
    return {
      active: true,
      mode: state.voicePhase === "capturing" ? "listening" : "transcribing",
      detail: clampStatusDetail(state.voiceDetail),
    };
  }
  if (state.voicePhase === "thinking") {
    return { active: true, mode: "thinking", detail: clampStatusDetail(state.voiceDetail) };
  }
  if (state.chatStreaming) {
    return { active: true, mode: "thinking", detail: clampStatusDetail(state.detail) };
  }
  if (state.taskActive || state.guideActive) {
    return { active: true, mode: "working", detail: clampStatusDetail(state.detail) };
  }
  if (state.voicePhase === "listening") {
    return { active: true, mode: "listening", detail: clampStatusDetail(state.voiceDetail) };
  }
  return { active: false, mode: "working", detail: "" };
}

/**
 * Reduce a CompanionEvent (the deserialized camelCase event payload) into the
 * minimal status shown in the top-center pill. Pure so it is unit-tested.
 */
export function reduceStatusEvent(prev: StatusTracker, ev: any): StatusTracker {
  if (!ev || typeof ev.type !== "string") return prev;
  if (ev.type === "emergency_stop") {
    if (ev.active) return initialStatusTracker(true);
    return prev.emergencyActive ? initialStatusTracker() : prev;
  }
  // Old callbacks from stopped devices or cancelled work can still arrive.
  if (prev.emergencyActive) return prev;
  const next: StatusTracker = { ...prev };
  switch (ev.type) {
    case "confirmation_requested": {
      const { id, taskId } = ev.request ?? {};
      if (typeof id === "string" && id && !prev.pending.some((p) => p.id === id)) {
        next.pending = [...prev.pending, { id, taskId }];
      }
      break;
    }
    case "confirmation_resolved": {
      next.pending = prev.pending.filter((p) => p.id !== ev.id);
      break;
    }
    case "dictation": {
      next.dictating = Boolean(ev.active);
      next.dictationDetail = ev.active ? String(ev.partial ?? "") : "";
      break;
    }
    case "voice": {
      const inner = ev.event ?? {};
      // The runtime emits end_of_turn/final_transcript and speaking_started/
      // finished directly, not necessarily a state_changed for every phase.
      switch (inner.type) {
        case "state_changed":
          switch (inner.state) {
            case "listening":
            case "capturing":
            case "transcribing":
            case "thinking":
              next.voiceActive = true;
              next.voicePhase = inner.state;
              if (inner.state === "listening" || inner.state === "capturing") next.voiceDetail = "";
              break;
            case "speaking":
              next.voicePhase = "speaking";
              next.voiceDetail = "";
              break;
            case "idle":
            case "interrupted":
            case "error":
              next.voiceActive = false;
              next.voicePhase = "idle";
              next.voiceDetail = "";
              break;
          }
          break;
        case "speech_started":
          if (prev.voiceActive) {
            next.voicePhase = "capturing";
            next.voiceDetail = "";
          }
          break;
        case "end_of_turn":
          if (prev.voiceActive) next.voicePhase = "transcribing";
          break;
        case "partial_transcript":
        case "final_transcript":
          if (prev.voiceActive && prev.voicePhase !== "speaking") {
            next.voiceDetail = String(inner.text ?? "");
            if (inner.type === "final_transcript") next.voicePhase = "thinking";
          }
          break;
        case "speaking_started":
          next.voicePhase = "speaking";
          next.voiceDetail = "";
          break;
        case "speaking_finished":
        case "speech_interrupted":
        case "error":
          // A playback completion may arrive after barge-in has already
          // switched to a new capture. Do not clear the new turn.
          if (prev.voicePhase !== "capturing" && (inner.type !== "speaking_finished" || prev.voicePhase === "speaking")) {
            next.voicePhase = prev.voiceActive ? "listening" : "idle";
            next.voiceDetail = "";
          }
          break;
        case "emergency_command":
          return initialStatusTracker();
      }
      break;
    }
    case "message_started": {
      if (String(ev.role ?? "").toLowerCase() === "assistant") {
        next.chatStreaming = true;
        next.chatHasText = false;
        const m: any = ev.model;
        next.detail = typeof m === "string"
          ? m
          : m && typeof m === "object"
            ? [m.provider ?? m.providerId, m.model ?? m.modelId].filter(Boolean).join("/")
            : "";
      }
      break;
    }
    case "message_delta": {
      if (next.chatStreaming) {
        const delta = String(ev.delta ?? "");
        next.detail = (next.chatHasText ? next.detail + delta : delta).slice(-240);
        next.chatHasText = next.chatHasText || delta.length > 0;
      }
      break;
    }
    case "message_completed":
    case "message_failed":
    case "generation_cancelled": {
      next.chatStreaming = false;
      next.chatHasText = false;
      if (!next.taskActive) next.detail = "";
      break;
    }
    case "task_created": {
      next.taskActive = true;
      break;
    }
    case "task_state_changed": {
      const state = String(ev.state ?? "");
      if (isTerminal(state)) {
        next.pending = prev.pending.filter((p) => !ev.taskId || p.taskId !== ev.taskId);
        next.taskActive = false;
        if (!next.chatStreaming) next.detail = "";
      } else {
        next.taskActive = true;
        if (typeof ev.detail === "string" && ev.detail.trim()) next.detail = ev.detail;
      }
      break;
    }
    case "task_progress": {
      next.taskActive = true;
      if (typeof ev.note === "string" && ev.note.trim()) next.detail = ev.note;
      break;
    }
    case "task_action_proposed": {
      next.taskActive = true;
      if (typeof ev.summary === "string" && ev.summary.trim()) next.detail = ev.summary;
      break;
    }
    case "agent_cursor": {
      if (ev.active) {
        next.taskActive = true;
        const label = String(ev.label ?? ev.kind ?? "").trim();
        if (label) next.detail = label;
      }
      break;
    }
    case "task_finished": {
      next.pending = prev.pending.filter((p) => !ev.taskId || p.taskId !== ev.taskId);
      next.taskActive = false;
      if (!next.chatStreaming) next.detail = "";
      break;
    }
    case "guide_updated": {
      const guide = ev.guide;
      if (guide && guide.active !== false) {
        next.guideActive = true;
        const steps = Array.isArray(guide.steps) ? guide.steps : [];
        const current = steps.find((s: any) => s && s.status === "active") ?? steps.find((s: any) => s && s.status !== "done");
        const text = current?.instruction ?? current?.title ?? guide.instruction ?? "";
        if (text) next.detail = String(text);
      } else {
        next.guideActive = false;
        if (!next.chatStreaming && !next.taskActive) next.detail = "";
      }
      break;
    }
    default:
      break;
  }
  return next;
}

/** Map raw microphone RMS (0..~0.15 typical speech) to a 0..1 visual level. */
export function normalizeMicLevel(rms: number): number {
  if (!Number.isFinite(rms) || rms <= 0) return 0;
  return Math.min(1, Math.pow(Math.min(1, rms) * 14, 0.55));
}

// ---------------------------------------------------------------------------
// Screen annotations (draw / highlight / arrows / labels / bubbles)
// ---------------------------------------------------------------------------
export interface HudAnnotationPoint { x: number; y: number; }
export interface HudAnnotation {
  id: string;
  shape: string;
  points?: HudAnnotationPoint[] | null;
  radius?: number | null;
  text?: string | null;
  label?: string | null;
  color?: string | null;
  strokeWidth?: number | null;
  keep?: boolean;
  createdAtUnixMs?: number;
}

const ANNOTATION_COLORS: Record<string, string> = {
  red: "#ff5a52",
  orange: "#ff9f43",
  yellow: "#ffd60a",
  green: "#34c759",
  mint: "#63e6be",
  teal: "#2bb6c9",
  cyan: "#32ade6",
  blue: "#9dbefe",
  indigo: "#7c8cff",
  purple: "#bf7af0",
  pink: "#ff5c9a",
  brown: "#b08968",
  gray: "#9a9a9a",
  white: "#ffffff",
  black: "#111111",
};

/** Validate an annotation colour name or hex value; falls back to OpenDive blue. */
export function annotationColor(color?: string | null): string {
  const raw = String(color || "").trim().toLowerCase();
  if (ANNOTATION_COLORS[raw]) return ANNOTATION_COLORS[raw];
  if (/^#[0-9a-f]{6}$/.test(raw)) return raw;
  if (/^#[0-9a-f]{8}$/.test(raw)) {
    // CSS 8-digit hex is #RRGGBBAA; keep it (alpha below 0x40 was rejected server-side).
    const alpha = parseInt(raw.slice(7, 9), 16);
    if (alpha >= 0x40) return raw;
  }
  if (/^#[0-9a-f]{3}$/.test(raw)) {
    return "#" + raw[1] + raw[1] + raw[2] + raw[2] + raw[3] + raw[3];
  }
  return ANNOTATION_COLORS.blue;
}

/** Whether an annotation has any drawn geometry on this monitor (CSS pixels). */
export function annotationVisibleOnMonitor(
  monitor: HudMonitor,
  annotation: HudAnnotation,
): boolean {
  const points = annotation.points ?? [];
  if (points.length === 0) return monitor.primary;
  const local = points.map((p) => toLocalPoint(monitor, p.x, p.y));
  const { width: W, height: H } = monitorCssSize(monitor);
  const scale = monitor.scale || 1;
  const extra = Math.max(0, (annotation.radius ?? 0) / scale) + 24;
  const bounded = local.length === 1;
  for (const p of local) {
    if (bounded) {
      if (p.x >= -extra && p.y >= -extra && p.x <= W + extra && p.y <= H + extra) return true;
    }
  }
  if (local.length === 1) return false;
  let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity;
  for (const p of local) {
    minX = Math.min(minX, p.x); maxX = Math.max(maxX, p.x);
    minY = Math.min(minY, p.y); maxY = Math.max(maxY, p.y);
  }
  return maxX >= -extra && minX <= W + extra && maxY >= -extra && minY <= H + extra;
}

/** Default lifetime of a non-kept annotation before it fades off the overlay. */
export const ANNOTATION_LIFETIME_MS = 12000;

export type OrbState = "working" | "listening" | "thinking" | "speaking" | "error" | "paused";

/** Service phases are deliberately distinct from the ability to Stop. */
export function isOrbVoiceActive(phase: string): boolean {
  return ["listening", "capturing", "transcribing", "thinking", "speaking"].includes(phase);
}

/** No idle chat or implicit listening. A task always makes the orb a Stop control. */
export function deriveOrbState(listening: boolean, taskActive: boolean, error: boolean, phase = ""): OrbState {
  if (taskActive) return "working";
  if (!listening) return error ? "error" : "paused";
  if (phase === "connecting" || phase === "transcribing" || phase === "thinking") return "thinking";
  if (phase === "speaking") return "speaking";
  return "listening";
}

export function orbPrimaryAction(listening: boolean, taskActive: boolean): "start" | "stop" {
  return listening || taskActive ? "stop" : "start";
}
