// What fingers do on the stage: tap, hold, move, hold and move, pinch.

// How far a finger may slip and still be a tap, in CSS pixels.
const SLIP = 10;
const HOLD_TIME = 450;
const DOUBLE_TAP_TIME = 300;
const DOUBLE_TAP_REACH = 28;

const distance = (a, b) => Math.hypot(a.x - b.x, a.y - b.y);
const middle = (a, b) => ({ x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 });

// `toStage` turns an event into a position on the stage, and `isHoldUsed` tells whether holding
// a finger still means something now. The rest are told of what happened:
// `onTap(at, isDouble)`, `onHold(at)`, `onHeld(at)` when the finger leaves again without having
// moved, `onDrag(path)`, `onMove(from, dx, dy)`, `onPinch(from, to, ratio)`, and `onEnd()` when
// the last finger has left.
export function watchGestures(stage, handlers) {
  const { toStage, isHoldUsed, onTap, onHold, onHeld, onDrag, onMove, onPinch, onEnd } = handlers;
  const fingers = new Map();
  let doing = null;
  let start = null;
  let path = [];
  let holdTimer = 0;
  let lastTap = { time: 0, x: 0, y: 0 };

  function tap(at) {
    const now = performance.now();
    const isDouble = now - lastTap.time < DOUBLE_TAP_TIME && distance(at, lastTap) < DOUBLE_TAP_REACH;
    lastTap = isDouble ? { time: 0, x: 0, y: 0 } : { time: now, ...at };
    onTap(at, isDouble);
  }

  function move(before, now) {
    if (doing === "tap" && distance(start, now) > SLIP) {
      clearTimeout(holdTimer);
      doing = "move";
      onMove(start, now.x - start.x, now.y - start.y);
    } else if (doing === "move") {
      onMove(start, now.x - before.x, now.y - before.y);
    } else if (doing === "hold" && distance(start, now) > SLIP) {
      doing = "drag";
      path = [start, now];
    } else if (doing === "drag") {
      path.push(now);
    }
  }

  function pinch(id, now) {
    const [other] = [...fingers].filter(([finger]) => finger !== id).map(([, at]) => at);
    const before = fingers.get(id);
    const [was, is] = [middle(before, other), middle(now, other)];
    onPinch(was, is, distance(now, other) / Math.max(distance(before, other), 1));
  }

  stage.addEventListener("pointerdown", (event) => {
    if (event.target.closest("button") || event.button !== 0) {
      return;
    }
    event.preventDefault();
    stage.setPointerCapture(event.pointerId);
    fingers.set(event.pointerId, toStage(event));
    clearTimeout(holdTimer);
    if (fingers.size === 1) {
      start = toStage(event);
      doing = "tap";
      if (isHoldUsed()) {
        holdTimer = setTimeout(() => {
          doing = "hold";
          onHold(start);
        }, HOLD_TIME);
      }
    } else {
      doing = "pinch";
    }
  });

  stage.addEventListener("pointermove", (event) => {
    const before = fingers.get(event.pointerId);
    if (!before) {
      return;
    }
    const now = toStage(event);
    if (doing === "pinch" && fingers.size === 2) {
      pinch(event.pointerId, now);
    } else {
      move(before, now);
    }
    fingers.set(event.pointerId, now);
  });

  function leave(event, isCancelled) {
    if (!fingers.delete(event.pointerId)) {
      return;
    }
    clearTimeout(holdTimer);
    if (!isCancelled && doing === "tap") {
      tap(start);
    } else if (!isCancelled && doing === "hold") {
      onHeld(start);
    } else if (!isCancelled && doing === "drag") {
      onDrag(path);
    }
    // One finger left over from a pinch does nothing more.
    doing = null;
    if (fingers.size === 0) {
      onEnd();
    }
  }

  stage.addEventListener("pointerup", (event) => leave(event, false));
  stage.addEventListener("pointercancel", (event) => leave(event, true));
  stage.addEventListener("contextmenu", (event) => event.preventDefault());
}
