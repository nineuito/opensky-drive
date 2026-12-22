import { act, news, NoConnection, WrongKey } from "./connection.js";
import { watchGestures } from "./gestures.js";
import { Screen } from "./screen.js";
import { addLine, prepare, showConversation, showReply, showState, showTrouble, takeOver } from "./talk.js";
import { language, words } from "./words.js";

const RECONNECT_PAUSE = 1500;
// A page that was in the background for longer may hold a connection that is dead.
const LONGEST_ABSENCE = 5000;
const DOUBLE_TAP_ZOOM = 3;
const GLIDE_TIME = 420;
const REFRESH_PAUSE = 150;
const HINT_TIME = 6000;
// The Mac stops for a moment at every place of a drag.
const MOST_PLACES = 8;
// Kept once the person has clicked on the Mac: the hint is not needed after that.
const HAS_CLICKED = "hasClicked";
const BUSY = ["thinking", "speaking", "acting"];

const find = (selector) => document.querySelector(selector);
const app = find("#app");
const stage = find("#stage");
const notice = find("#notice");
const displayButtons = find("#displays");
const handsButton = find("#hands-button");
const fullButton = find("#full-button");
const narrow = matchMedia("(orientation: portrait) and (max-width: 599px)");

const screen = new Screen();
const view = screen.view;
let displays = [];
let isHandsOn = false;
let reconnect = () => {};

const pause = (time) => new Promise((resolve) => setTimeout(resolve, time));

function showNotice(text) {
  notice.textContent = text;
  notice.hidden = !text;
}

function hideNotice(text) {
  if (notice.textContent === text) {
    showNotice("");
  }
}

function setLost(isLost) {
  app.classList.toggle("lost", isLost);
  if (isLost) {
    onState("lost");
    showNotice(words.lost);
  } else {
    hideNotice(words.lost);
  }
}

// Nothing here works without the key.
function refuse() {
  setLost(true);
  showNotice(words.wrongKey);
  screen.stop();
  find("#bar").inert = true;
  find("#talk").inert = true;
}

/* Displays */

function choose(display) {
  stage.style.setProperty("--shape", `${display.width} / ${display.height}`);
  screen.show(display);
  for (const button of displayButtons.children) {
    button.setAttribute("aria-pressed", Number(button.dataset.number) === display.number);
  }
}

function showDisplays(now) {
  displays = now;
  const buttons = displays.map((display) => {
    const button = document.createElement("button");
    button.type = "button";
    button.dataset.number = display.number;
    button.textContent = display.name;
    button.addEventListener("click", () => choose(display));
    return button;
  });
  displayButtons.replaceChildren(...(displays.length > 1 ? buttons : []));
  const shown = displays.find(({ number }) => number === screen.display?.number) ?? displays[0];
  if (shown) {
    choose(shown);
  }
}

/* What the Mac tells */

function onNews(item) {
  switch (item.type) {
    case "hello":
      showConversation(item);
      onState(item.state);
      showDisplays(item.displays);
      screen.askAgain();
      break;
    case "state":
      onState(item.state);
      break;
    case "line":
      addLine(item);
      break;
    case "reply":
      showReply(item.text);
      break;
    case "displays":
      showDisplays(item.displays);
      break;
    case "ping":
      break;
  }
}

async function listen() {
  for (;;) {
    const connection = new AbortController();
    reconnect = () => connection.abort();
    try {
      for await (const item of news(connection.signal)) {
        setLost(false);
        onNews(item);
      }
    } catch (error) {
      if (error instanceof WrongKey) {
        refuse();
        return;
      }
    }
    if (!connection.signal.aborted) {
      setLost(true);
      await pause(RECONNECT_PAUSE);
    }
  }
}

/* The phone stays on while there is something to watch */

let wakeLock = null;

async function onState(state) {
  showState(state);
  const isBusy = BUSY.includes(state);
  if (!isBusy) {
    wakeLock?.release();
    wakeLock = null;
  } else if (!wakeLock && navigator.wakeLock) {
    // Refused when the battery is low; the phone then dims as usual.
    wakeLock = await navigator.wakeLock.request("screen").catch(() => null);
  }
}

/* Size and place of the picture */

let refreshTimer = 0;

function refreshSoon() {
  clearTimeout(refreshTimer);
  refreshTimer = setTimeout(() => screen.display && screen.refresh(), REFRESH_PAUSE);
}

function fitToStage() {
  view.setStage(stage.clientWidth, stage.clientHeight);
  screen.place();
  refreshSoon();
}
new ResizeObserver(fitToStage).observe(stage);

let glideTimer = 0;

// Changes what is in view with a movement the eye can follow.
function glide(change) {
  stage.classList.add("gliding");
  change();
  screen.place();
  refreshSoon();
  clearTimeout(glideTimer);
  glideTimer = setTimeout(() => stage.classList.remove("gliding"), GLIDE_TIME);
}

// The phone's keyboard covers the page on an iPhone instead of making it smaller.
function fitAboveKeyboard() {
  app.style.setProperty("--height", `${visualViewport.height}px`);
  app.style.setProperty("--top", `${visualViewport.offsetTop}px`);
}
visualViewport.addEventListener("resize", fitAboveKeyboard);
visualViewport.addEventListener("scroll", fitAboveKeyboard);

const isFull = () => app.classList.contains("full");

function setFull(isOn) {
  app.classList.toggle("full", isOn);
  fullButton.setAttribute("aria-pressed", isOn);
  if (isOn) {
    // An iPhone has no such thing: there the page fills what the browser leaves it.
    app.requestFullscreen?.().catch(() => {});
  } else if (document.fullscreenElement) {
    document.exitFullscreen();
  }
}

/* Fingers on the picture */

// In full screen the page turns the picture itself when the phone is held upright.
const isTurned = () => isFull() && narrow.matches;

function toStage({ clientX, clientY }) {
  const box = stage.getBoundingClientRect();
  return isTurned()
    ? { x: clientY - box.top, y: box.right - clientX }
    : { x: clientX - box.left, y: clientY - box.top };
}

function toSpot({ x, y }) {
  const point = view.toPicture(x, y);
  return view.isInPicture(point) ? { display: screen.display.number, ...point } : null;
}

// A few places that stand for the whole way of a finger, its first and its last among them.
function thinned(path) {
  const count = Math.min(path.length, MOST_PLACES);
  const step = (path.length - 1) / (count - 1);
  return Array.from({ length: count }, (_, index) => path[Math.round(index * step)]);
}

function mark({ x, y }, kind) {
  const ring = document.createElement("span");
  ring.className = `mark ${kind}`;
  ring.style.transform = `translate(${x}px, ${y}px)`;
  ring.addEventListener("animationend", () => ring.remove());
  stage.append(ring);
}

async function doOnMac(what) {
  try {
    await act(what);
    showTrouble(null);
  } catch (error) {
    showTrouble(error);
  }
}

function click(at, button, count) {
  const spot = toSpot(at);
  if (spot) {
    localStorage.setItem(HAS_CLICKED, "yes");
    hideNotice(words.handsHint);
    view.touch(spot);
    mark(at, "tap");
    doOnMac({ type: "click", at: spot, button, count });
  }
}

const scrolled = { at: null, dx: 0, dy: 0, isSending: false };

// Fingers move more often than the Mac can be told: what adds up meanwhile goes together.
async function scroll(from, dx, dy) {
  scrolled.at = toSpot(from) ?? scrolled.at;
  scrolled.dx -= dx / view.scale;
  scrolled.dy -= dy / view.scale;
  if (scrolled.isSending || !scrolled.at) {
    return;
  }
  scrolled.isSending = true;
  while (Math.abs(scrolled.dx) >= 1 || Math.abs(scrolled.dy) >= 1) {
    const [wholeX, wholeY] = [Math.trunc(scrolled.dx), Math.trunc(scrolled.dy)];
    scrolled.dx -= wholeX;
    scrolled.dy -= wholeY;
    await doOnMac({ type: "scroll", at: scrolled.at, dx: wholeX, dy: wholeY });
  }
  scrolled.isSending = false;
}

function zoomInOrOut(at) {
  glide(() => {
    if (view.isZoomed) {
      view.reset();
    } else {
      view.zoomAt(at, DOUBLE_TAP_ZOOM);
    }
  });
}

watchGestures(stage, {
  toStage,
  isHoldUsed: () => isHandsOn,
  onTap(at, isDouble) {
    if (isHandsOn) {
      click(at, "left", isDouble ? 2 : 1);
    } else if (isDouble) {
      zoomInOrOut(at);
    }
  },
  onHold(at) {
    mark(at, "hold");
    navigator.vibrate?.(12);
  },
  onHeld: (at) => click(at, "right", 1),
  onDrag(path) {
    const spots = thinned(path).map(toSpot).filter(Boolean);
    if (spots.length > 1) {
      doOnMac({ type: "drag", path: spots });
    }
  },
  onMove(from, dx, dy) {
    if (isHandsOn) {
      scroll(from, dx, dy);
    } else {
      view.pan(dx, dy);
      screen.place();
    }
  },
  onPinch(from, to, ratio) {
    view.pinch(from, to, ratio);
    screen.place();
  },
  onEnd: refreshSoon,
});

// Taking over is a step closer to the Mac: the picture gets the room of the conversation.
function setHandsOn(isOn) {
  isHandsOn = isOn;
  app.classList.toggle("hands", isOn);
  handsButton.setAttribute("aria-pressed", isOn);
  takeOver(isOn);
  fitToStage();
  glide(() => {
    if (!isOn) {
      view.reset();
    } else if (!view.isZoomed) {
      view.cover();
    }
  });
  if (!isOn) {
    hideNotice(words.handsHint);
  } else if (!localStorage.getItem(HAS_CLICKED)) {
    showNotice(words.handsHint);
    setTimeout(() => hideNotice(words.handsHint), HINT_TIME);
  }
}

/* Start */

document.documentElement.lang = language;
stage.setAttribute("aria-label", words.screen);
displayButtons.setAttribute("aria-label", words.displays);
for (const [selector, label] of [
  ["#hands-button", words.hands],
  ["#full-button", words.full],
]) {
  find(selector).setAttribute("aria-label", label);
  find(selector).title = label;
}
prepare();
showState("starting");
fitAboveKeyboard();

handsButton.addEventListener("click", () => setHandsOn(!isHandsOn));
fullButton.addEventListener("click", () => setFull(!isFull()));
document.addEventListener("fullscreenchange", () => {
  if (!document.fullscreenElement) {
    setFull(false);
  }
});

let hiddenSince = 0;
document.addEventListener("visibilitychange", () => {
  if (document.hidden) {
    hiddenSince = performance.now();
  } else if (performance.now() - hiddenSince > LONGEST_ABSENCE) {
    reconnect();
  }
});
addEventListener("online", () => reconnect());

let screenTrouble = "";
screen.onTrouble = (error) => {
  if (error instanceof WrongKey) {
    refuse();
  } else if (!(error instanceof NoConnection)) {
    screenTrouble = error.message;
    showNotice(screenTrouble);
  }
};
screen.onPicture = () => {
  stage.classList.add("live");
  hideNotice(screenTrouble);
};
screen.watch();
listen();
