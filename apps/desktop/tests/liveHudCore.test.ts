import test from "node:test";
import assert from "node:assert/strict";
import {
  clampQuestionPosition,
  cursorTransforms,
  deriveOrbState,
  isOrbVoiceActive,
  orbPrimaryAction,
  clampStatusDetail,
  deriveStatus,
  initialStatusTracker,
  statusFromSnapshot,
  isDoubleEscape,
  isOnMonitor,
  reduceStatusEvent,
  isSendEnter,
  mergeDictation,
  monitorCssSize,
  annotationColor,
  annotationVisibleOnMonitor,
  normalizeHudKind,
  normalizeMicLevel,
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

test("double Escape within one second triggers the kill switch", () => {
  assert.equal(isDoubleEscape(null, 1000), false);
  assert.equal(isDoubleEscape(1000, 1000), true);
  assert.equal(isDoubleEscape(1000, 1500), true);
  assert.equal(isDoubleEscape(1000, 2000), true);
  assert.equal(isDoubleEscape(1000, 2001), false);
  assert.equal(isDoubleEscape(2000, 1500), false, "clock going backwards does not trigger");
});

test("status tracker shows Listening for voice/dictation and clears when done", () => {
  let s = initialStatusTracker();
  assert.equal(deriveStatus(s).active, false);
  s = reduceStatusEvent(s, { type: "dictation", active: true, partial: "hola" });
  assert.deepEqual(deriveStatus(s), { active: true, mode: "listening", detail: "hola" });
  s = reduceStatusEvent(s, { type: "dictation", active: true, partial: "" });
  assert.deepEqual(deriveStatus(s), { active: true, mode: "listening", detail: "" });
  s = reduceStatusEvent(s, { type: "dictation", active: false });
  assert.equal(deriveStatus(s).active, false);
  s = reduceStatusEvent(s, { type: "voice", event: { type: "state_changed", state: "listening" } });
  assert.equal(deriveStatus(s).mode, "listening");
  s = reduceStatusEvent(s, { type: "voice", event: { type: "partial_transcript", text: "abre" } });
  assert.equal(deriveStatus(s).detail, "abre");
  s = reduceStatusEvent(s, { type: "voice", event: { type: "state_changed", state: "idle" } });
  assert.equal(deriveStatus(s).active, false);
});

test("status tracker shows streaming reasoning/answer text and hides on completion", () => {
  let s = initialStatusTracker();
  s = reduceStatusEvent(s, { type: "message_started", role: "user" });
  assert.equal(deriveStatus(s).active, false, "user messages do not start the working pill");
  s = reduceStatusEvent(s, { type: "message_started", role: "assistant", model: "opencode/opencode-go/muse-ember-1.1-free" });
  assert.deepEqual(deriveStatus(s), { active: true, mode: "thinking", detail: "opencode/opencode-go/muse-ember-1.1-free" });
  s = reduceStatusEvent(s, { type: "message_delta", delta: "Buscando " });
  s = reduceStatusEvent(s, { type: "message_delta", delta: "la carpeta" });
  assert.equal(deriveStatus(s).detail, "Buscando la carpeta");
  s = reduceStatusEvent(s, { type: "message_completed" });
  assert.equal(deriveStatus(s).active, false);
  assert.equal(deriveStatus(s).detail, "");
});

test("status tracker follows Live task state, proposed actions and progress notes", () => {
  let s = initialStatusTracker();
  s = reduceStatusEvent(s, { type: "task_created", task: { id: "t1" } });
  assert.equal(deriveStatus(s).mode, "working");
  s = reduceStatusEvent(s, { type: "task_state_changed", state: "executing", detail: "planning next step" });
  assert.equal(deriveStatus(s).detail, "planning next step");
  s = reduceStatusEvent(s, { type: "task_action_proposed", summary: "Abrir Notepad" });
  assert.equal(deriveStatus(s).detail, "Abrir Notepad");
  s = reduceStatusEvent(s, { type: "task_progress", note: "Leyendo la pantalla" });
  assert.equal(deriveStatus(s).detail, "Leyendo la pantalla");
  s = reduceStatusEvent(s, { type: "agent_cursor", active: true, kind: "click", label: "Click Guardar" });
  assert.equal(deriveStatus(s).detail, "Click Guardar");
  s = reduceStatusEvent(s, { type: "task_finished", state: "completed" });
  assert.equal(deriveStatus(s).active, false);
});

test("status tracker prioritises listening over thinking/working and clears on emergency stop", () => {
  let s = initialStatusTracker();
  s = reduceStatusEvent(s, { type: "message_started", role: "assistant" });
  s = reduceStatusEvent(s, { type: "message_delta", delta: "pensando" });
  s = reduceStatusEvent(s, { type: "dictation", active: true, partial: "dime" });
  assert.equal(deriveStatus(s).mode, "listening");
  s = reduceStatusEvent(s, { type: "dictation", active: false });
  assert.equal(deriveStatus(s).mode, "thinking");
  s = reduceStatusEvent(s, { type: "task_created" });
  s = reduceStatusEvent(s, { type: "emergency_stop", active: true });
  assert.equal(deriveStatus(s).active, false);
});

test("emergency latches the capsule until cleared and never restarts it", () => {
  let s = reduceStatusEvent(initialStatusTracker(), { type: "emergency_stop", active: true });
  for (const late of [
    { type: "voice", event: { type: "state_changed", state: "listening" } },
    { type: "voice", event: { type: "speaking_started" } },
    { type: "dictation", active: true, partial: "private" },
    { type: "confirmation_requested", request: { id: "late" } },
    { type: "guide_updated", guide: { active: true } },
  ]) {
    s = reduceStatusEvent(s, late);
    assert.equal(deriveStatus(s).active, false);
  }
  s = reduceStatusEvent(s, { type: "emergency_stop", active: false });
  assert.deepEqual(s, initialStatusTracker());
  s = reduceStatusEvent(s, { type: "dictation", active: true, partial: "new" });
  assert.equal(deriveStatus(s).mode, "listening");
});

test("status detail collapses whitespace and keeps the latest tail", () => {
  assert.equal(clampStatusDetail("  hola\n\nmundo  "), "hola mundo");
  const long = "abcdefghijklmnopqrstuvwxyz0123456789";
  const clamped = clampStatusDetail(long, 10);
  assert.equal(clamped.length, 10);
  assert.ok(clamped.startsWith("…"));
  assert.ok(clamped.endsWith("9"));
});

test("status tracker distinguishes listening from thinking and shows partial/final transcript", () => {
  let s = initialStatusTracker();
  s = reduceStatusEvent(s, { type: "voice", event: { type: "state_changed", state: "listening", mode: "hands_free" } });
  assert.equal(deriveStatus(s).mode, "listening");
  s = reduceStatusEvent(s, { type: "voice", event: { type: "state_changed", state: "capturing", mode: "hands_free" } });
  assert.equal(deriveStatus(s).mode, "listening");
  s = reduceStatusEvent(s, { type: "voice", event: { type: "partial_transcript", text: "abre note" } });
  assert.equal(deriveStatus(s).detail, "abre note");
  s = reduceStatusEvent(s, { type: "voice", event: { type: "state_changed", state: "thinking", mode: "hands_free" } });
  assert.equal(deriveStatus(s).active, true, "thinking stays active in continuous mode");
  assert.equal(deriveStatus(s).mode, "thinking");
  s = reduceStatusEvent(s, { type: "voice", event: { type: "final_transcript", text: "abre notepad" } });
  assert.equal(deriveStatus(s).detail, "abre notepad");
  s = reduceStatusEvent(s, { type: "voice", event: { type: "speech_interrupted", reason: "barge-in: user started speaking" } });
  assert.equal(deriveStatus(s).detail, "");
  assert.equal(deriveStatus(s).active, true);
  s = reduceStatusEvent(s, { type: "voice", event: { type: "state_changed", state: "idle", mode: "hands_free" } });
  assert.equal(deriveStatus(s).active, false);
});


test("microphone level normalization maps silence and speech sensibly", () => {
  assert.equal(normalizeMicLevel(0), 0);
  assert.equal(normalizeMicLevel(Number.NaN), 0);
  assert.ok(normalizeMicLevel(0.02) > 0.15 && normalizeMicLevel(0.02) < 0.75);
  assert.equal(normalizeMicLevel(0.5), 1);
  assert.equal(normalizeMicLevel(2), 1);
});


test("annotation colours validate names and hex and fall back to blue", () => {
  assert.equal(annotationColor("red"), "#ff5a52");
  assert.equal(annotationColor("#00ff00"), "#00ff00");
  assert.equal(annotationColor("#abc"), "#aabbcc");
  assert.equal(annotationColor("#11223344"), "#11223344");
  assert.equal(annotationColor("#11223305"), "#9dbefe");
  assert.equal(annotationColor("bogus"), "#9dbefe");
  assert.equal(annotationColor(null), "#9dbefe");
});

test("annotations render on the monitor that contains them, or primary when unpacked", () => {
  const primary = { id: 1, x: 0, y: 0, width: 2000, height: 1000, scale: 1, primary: true };
  const secondary = { id: 2, x: 2000, y: 0, width: 2000, height: 1000, scale: 1, primary: false };
  const right = { id: "a", shape: "box", points: [{ x: 2400, y: 200 }, { x: 2600, y: 300 }] };
  assert.equal(annotationVisibleOnMonitor(primary, right), false);
  assert.equal(annotationVisibleOnMonitor(secondary, right), true);
  const packed = { id: "b", shape: "card", points: [], text: "Hola" };
  assert.equal(annotationVisibleOnMonitor(primary, packed), true);
  assert.equal(annotationVisibleOnMonitor(secondary, packed), false);
  const large = { id: "c", shape: "box", points: [{ x: -20, y: 100 }, { x: 2010, y: 300 }] };
  assert.equal(annotationVisibleOnMonitor(primary, large), true);
});

test("adjacent monitors never both own a cursor or question at their seam", () => {
  for (const x of [1919, 1920, 1921]) {
    const point = { x, y: 200 };
    const owners = [primary, secondaryScaled].filter(monitor =>
      shouldHandleCursorEvent(monitor, true, toLocalPoint(monitor, x, 200), false),
    );
    assert.equal(owners.length, 1);
    assert.equal(owners[0].id, x < 1920 ? primary.id : secondaryScaled.id);
    const questionOwners = [primary, secondaryScaled].filter(monitor =>
      resolveQuestionAnchor(monitor, point, false, null) !== null,
    );
    assert.deepEqual(questionOwners.map(monitor => monitor.id), owners.map(monitor => monitor.id));
  }
});

test("HUD ownership rejects points off-screen and handles negative monitor origins", () => {
  const left = { ...secondaryScaled, x: -2560 };
  assert.equal(shouldHandleCursorEvent(left, true, toLocalPoint(left, -1, 200), false), true);
  assert.equal(shouldHandleCursorEvent(left, true, toLocalPoint(left, 0, 200), false), false);
  assert.equal(isOnMonitor(primary, { x: 20, y: 1080 }), false);
  assert.equal(isOnMonitor(primary, { x: NaN, y: 20 }), false);
});

test("a fresh companion orb is paused until activated; an active task always offers stop", () => {
  assert.equal(deriveOrbState(false, false, false), "paused");
  assert.equal(orbPrimaryAction(false, false), "start");
  assert.equal(deriveOrbState(true, false, false), "listening");
  assert.equal(orbPrimaryAction(true, false), "stop");
  assert.equal(deriveOrbState(false, true, true), "working");
  assert.equal(orbPrimaryAction(false, true), "stop");
  assert.equal(deriveOrbState(false, false, true), "error");
});

test("orb distinguishes recognition, reasoning and speaking without weakening Stop", () => {
  for (const phase of ["listening", "capturing", "transcribing", "thinking", "speaking"]) {
    assert.equal(isOrbVoiceActive(phase), true);
    assert.equal(orbPrimaryAction(true, false), "stop");
    assert.equal(deriveOrbState(true, true, true, phase), "working");
  }
  assert.equal(deriveOrbState(true, false, false, "connecting"), "thinking");
  assert.equal(deriveOrbState(true, false, false, "capturing"), "listening");
  assert.equal(deriveOrbState(true, false, false, "transcribing"), "thinking");
  assert.equal(deriveOrbState(true, false, false, "thinking"), "thinking");
  assert.equal(deriveOrbState(true, false, false, "speaking"), "speaking");
  assert.equal(deriveOrbState(false, false, false, "speaking"), "paused");
  assert.equal(deriveOrbState(false, false, true, "thinking"), "error");
  for (const phase of ["idle", "paused", "", "unexpected"]) assert.equal(isOrbVoiceActive(phase), false);
});

test("the runtime voice sequence never presents playback as microphone capture", () => {
  let state = initialStatusTracker();
  function voice(type: string, extra = {}) {
    state = reduceStatusEvent(state, { type: "voice", event: { type, ...extra } });
    return deriveStatus(state);
  }
  assert.equal(voice("state_changed", { state: "listening" }).mode, "listening");
  voice("speech_started");
  assert.equal(voice("end_of_turn").mode, "transcribing");
  assert.equal(voice("partial_transcript", { text: "hola" }).detail, "hola");
  assert.equal(voice("final_transcript", { text: "hola" }).mode, "thinking");
  assert.equal(voice("state_changed", { state: "listening" }).detail, "");
  assert.deepEqual(voice("speaking_started", { text: "private" }), { active: true, mode: "speaking", detail: "" });
  assert.equal(voice("speaking_finished").mode, "listening");
  voice("speaking_started");
  voice("speech_interrupted");
  voice("speech_started");
  voice("partial_transcript", { text: "otra" });
  assert.equal(voice("speaking_finished").detail, "otra", "late completion must not erase a new turn");
  voice("state_changed", { state: "idle" });
  assert.equal(voice("partial_transcript", { text: "late" }).active, false);
  assert.equal(voice("final_transcript", { text: "late" }).active, false);
  assert.equal(voice("speaking_started").mode, "speaking");
  assert.equal(voice("speaking_finished").active, false, "standalone TTS does not turn on the microphone");
});

test("dictation and always-on voice can end independently", () => {
  let s = reduceStatusEvent(initialStatusTracker(), { type: "voice", event: { type: "state_changed", state: "listening" } });
  s = reduceStatusEvent(s, { type: "dictation", active: true, partial: "draft" });
  assert.equal(deriveStatus(s).detail, "draft");
  s = reduceStatusEvent(s, { type: "dictation", active: false });
  assert.deepEqual(deriveStatus(s), { active: true, mode: "listening", detail: "" });
  s = reduceStatusEvent(s, { type: "voice", event: { type: "emergency_command" } });
  assert.deepEqual(s, initialStatusTracker());
});

test("review takes precedence, hides sensitive details and cannot be resolved by a transcript", () => {
  let s = initialStatusTracker();
  const first = { id: "a", taskId: "one", summary: "private", action: { data: "private" } };
  for (const request of [first, first, { id: "b", taskId: "two" }]) {
    s = reduceStatusEvent(s, { type: "confirmation_requested", request });
  }
  assert.deepEqual(s.pending, [{ id: "a", taskId: "one" }, { id: "b", taskId: "two" }]);
  s = reduceStatusEvent(s, { type: "voice", event: { type: "state_changed", state: "listening" } });
  s = reduceStatusEvent(s, { type: "voice", event: { type: "final_transcript", text: "yes" } });
  s = reduceStatusEvent(s, { type: "message_started", role: "assistant" });
  s = reduceStatusEvent(s, { type: "message_delta", delta: "approve" });
  s = reduceStatusEvent(s, { type: "confirmation_resolved", id: "unrelated" });
  assert.deepEqual(deriveStatus(s), { active: true, mode: "review", detail: "" });
  s = reduceStatusEvent(s, { type: "task_state_changed", state: "cancelled", taskId: "one" });
  assert.equal(deriveStatus(s).mode, "review");
  s = reduceStatusEvent(s, { type: "confirmation_resolved", id: "b" });
  assert.notEqual(deriveStatus(s).mode, "review");
  assert.deepEqual(reduceStatusEvent(s, { type: "emergency_stop", active: true }), initialStatusTracker(true));
});

test("startup restores active review and listening, but never a stale guide or an emergency", () => {
  const snapshot = {
    emergencyActive: false,
    voice: { state: "listening", listening: true, partial: "", lastTranscript: "old secret" },
    guide: { active: false },
    activeTask: { state: "completed" },
    pendingConfirmations: [{ id: "a", taskId: "one" }],
  };
  let s = statusFromSnapshot(snapshot);
  assert.equal(deriveStatus(s).mode, "review");
  s = reduceStatusEvent(s, { type: "task_finished", taskId: "one" });
  assert.deepEqual(deriveStatus(s), { active: true, mode: "listening", detail: "" });
  s = reduceStatusEvent(s, { type: "voice", event: { type: "state_changed", state: "idle" } });
  s = reduceStatusEvent(s, { type: "guide_updated", guide: { active: true, instruction: "Show me" } });
  assert.equal(deriveStatus(s).active, true);
  s = reduceStatusEvent(s, { type: "guide_updated", guide: { active: false } });
  assert.equal(deriveStatus(s).active, false);
  assert.equal(deriveStatus(statusFromSnapshot({ ...snapshot, emergencyActive: true })).active, false);
});
