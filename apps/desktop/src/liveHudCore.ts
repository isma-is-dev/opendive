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

export function isOnMonitor(monitor: HudMonitor, point: HudPoint, margin = 40): boolean {
  const { width, height } = monitorCssSize(monitor);
  return (
    point.x >= -margin &&
    point.y >= -margin &&
    point.x <= width + margin &&
    point.y <= height + margin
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
