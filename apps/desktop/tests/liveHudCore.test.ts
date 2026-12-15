import test from "node:test";
import assert from "node:assert/strict";
import {
  clampQuestionPosition,
  cursorTransforms,
  isOnMonitor,
  isSendEnter,
  mergeDictation,
  monitorCssSize,
  normalizeHudKind,
  questionStatusFromDictation,
  resolveQuestionAnchor,
  resultMatchesAction,
  shouldHandleCursorEvent,
  toLocalPoint,
} from "../src/liveHudCore.ts";

const primary = { id: 1, x: 0, y: 0, width: 1920, height: 1080, scale: 1, primary: true };
const secondaryScaled = {
  id: 2,
  x: 1920,
  y: 0,
  width: 2560,
  height: 1440,
  scale: 1.5,
  primary: false,
};

test("monitor geometry maps physical coordinates into CSS pixels with DPI scale", () => {
  assert.deepEqual(monitorCssSize(secondaryScaled), { width: 2560 / 1.5, height: 1440 / 1.5 });
  assert.deepEqual(toLocalPoint(secondaryScaled, 1920 + 960, 720), { x: 640, y: 480 });
  assert.deepEqual(toLocalPoint(primary, 780, 420), { x: 780, y: 420 });
  assert.equal(isOnMonitor(secondaryScaled, { x: 640, y: 480 }), true);
  assert.equal(isOnMonitor(secondaryScaled, { x: -100, y: 480 }), false);
});

test("coordinate actions render only on the HUD of the monitor that owns them", () => {
  assert.equal(shouldHandleCursorEvent(primary, true, { x: 780, y: 420 }, false), true);
  assert.equal(shouldHandleCursorEvent(primary, true, { x: -300, y: 420 }, false), false);
  assert.equal(shouldHandleCursorEvent(secondaryScaled, true, { x: 640, y: 480 }, false), true);
  assert.equal(shouldHandleCursorEvent(secondaryScaled, true, { x: -300, y: 480 }, false), false);
});

test("coordinate-less actions stay on the cursor monitor or the primary monitor", () => {
  // A secondary HUD with no cursor position must ignore coordinate-less actions.
  assert.equal(shouldHandleCursorEvent(secondaryScaled, false, null, false), false);
  // Once the secondary HUD has a cursor position it keeps showing actions there.
  assert.equal(shouldHandleCursorEvent(secondaryScaled, false, null, true), true);
  // The primary HUD always has an anchor for coordinate-less actions.
  assert.equal(shouldHandleCursorEvent(primary, false, null, false), true);
});

test("cursor and halo transforms place the arrow tip on the action point", () => {
  const t = cursorTransforms({ x: 600, y: 420 });
  assert.equal(t.cursor, "translate3d(595.7px, 417.3px, 0)");
  assert.equal(t.halo, "translate3d(585px, 405px, 0)");
  assert.equal(cursorTransforms({ x: 780, y: 420 }).cursor, "translate3d(775.7px, 417.3px, 0)");
});

test("question anchor prefers the existing cursor, then the anchor point, then primary center", () => {
  // Existing cursor on this monitor wins.
  assert.deepEqual(resolveQuestionAnchor(primary, { x: 300, y: 200 }, true, { x: 780, y: 420 }), {
    anchor: { x: 780, y: 420 },
    placeCursor: false,
  });
  // No cursor yet: move to the anchor point from the event.
  assert.deepEqual(resolveQuestionAnchor(primary, { x: 300, y: 200 }, false, null), {
    anchor: { x: 300, y: 200 },
    placeCursor: true,
  });
  // Coordinates on another monitor are ignored by this HUD.
  assert.equal(resolveQuestionAnchor(secondaryScaled, { x: 300, y: 200 }, false, null), null);
  // Secondary monitor with no anchor coordinates and no cursor hides.
  assert.equal(resolveQuestionAnchor(secondaryScaled, {}, false, null), null);
  // Primary monitor without coordinates falls back to its centre.
  assert.deepEqual(resolveQuestionAnchor(primary, {}, false, null), {
    anchor: { x: 960, y: 540 },
    placeCursor: true,
  });
});

test("question bubble is clamped inside the monitor", () => {
  assert.deepEqual(clampQuestionPosition({ x: 600, y: 420 }, 320, 130, 1920, 1080), {
    x: 622,
    y: 440,
  });
  // Bottom-right edge clamps to the inner margin.
  assert.deepEqual(clampQuestionPosition({ x: 1900, y: 1070 }, 320, 130, 1920, 1080), {
    x: 1588,
    y: 938,
  });
  // Tiny monitors still keep a top-left margin.
  assert.deepEqual(clampQuestionPosition({ x: -50, y: -50 }, 320, 130, 200, 100), {
    x: 12,
    y: 12,
  });
});

test("scoped dictation events drive the question listening/answer/error states", () => {
  const labels = { listening: "Listening…", you: "You" };
  assert.deepEqual(questionStatusFromDictation({ active: true, partial: "" }, labels), {
    status: "Listening…",
    kind: "listening",
  });
  assert.deepEqual(questionStatusFromDictation({ active: true, partial: "azul" }, labels), {
    status: "azul",
    kind: "listening",
  });
  assert.deepEqual(questionStatusFromDictation({ active: false, finalText: "azul" }, labels), {
    status: "You: azul",
    kind: "answer",
  });
  assert.deepEqual(questionStatusFromDictation({ active: false, error: "no voice answer heard" }, labels), {
    status: "no voice answer heard",
    kind: "error",
  });
  assert.equal(questionStatusFromDictation({ active: false }, labels), null);
});

test("action results update the caption only for the current action", () => {
  assert.equal(resultMatchesAction({ actionId: "act_1", ok: true }, "act_1"), true);
  assert.equal(resultMatchesAction({ actionId: "act_1", ok: false }, "act_1"), false);
  assert.equal(resultMatchesAction({ actionId: "act_2", ok: true }, "act_1"), null);
  assert.equal(resultMatchesAction({ actionId: "act_1", ok: true }, null), null);
});

test("Enter sends and Shift+Enter or IME composition does not", () => {
  assert.equal(isSendEnter("Enter", false, false), true);
  assert.equal(isSendEnter("Enter", true, false), false);
  assert.equal(isSendEnter("Enter", false, true), false);
  assert.equal(isSendEnter("a", false, false), false);
});

test("dictation text merges without leading or double spaces", () => {
  assert.equal(mergeDictation("", "hola"), "hola");
  assert.equal(mergeDictation("Di ", "hola"), "Di hola");
  assert.equal(mergeDictation("Di", "hola"), "Di hola");
  assert.equal(mergeDictation("Di", ""), "Di");
});

test("HUD kind labels replace underscores and fall back to action", () => {
  assert.equal(normalizeHudKind("open_app"), "open app");
  assert.equal(normalizeHudKind("click"), "click");
  assert.equal(normalizeHudKind(""), "action");
  assert.equal(normalizeHudKind(null), "action");
});
