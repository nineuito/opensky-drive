// The conversation, what the assistant is doing, and the two fields: one whose text is a request,
// and one whose text is typed on the Mac as it is.

import { act, call, NoConnection } from "./connection.js";
import { fly } from "./flight.js";
import { words } from "./words.js";

// What each key is called, and which way its arrow points. An arrow stands above the other three.
const KEYS = [
  { keys: "esc" },
  { keys: "up", turn: 0 },
  { keys: "tab" },
  { keys: "delete" },
  { keys: "left", turn: 270 },
  { keys: "down", turn: 180 },
  { keys: "right", turn: 90 },
  { keys: "return" },
];
// How far from the end the conversation may be scrolled and still follow new lines.
const NEAR_THE_END = 48;
const BUSY = ["listening", "thinking", "speaking", "acting"];

const find = (selector) => document.querySelector(selector);
const talk = find("#talk");
const lines = find("#lines");
const doing = find("#doing");
const stopButton = find("#stop-button");
const requestForm = find("#request-form");
const request = find("#request");
const typingForm = find("#typing-form");
const typing = find("#typing");
const hideButton = find("#hide-button");
const keys = find("#keys");
const trouble = find("#trouble");

let replyLine = null;

function follow(change) {
  const isAtTheEnd = lines.scrollHeight - lines.scrollTop - lines.clientHeight < NEAR_THE_END;
  change();
  if (isAtTheEnd) {
    lines.scrollTop = lines.scrollHeight;
  }
}

function newLine(from, text) {
  const line = document.createElement("li");
  line.className = from;
  line.textContent = text;
  return line;
}

export function showConversation({ lines: said, reply }) {
  replyLine = null;
  lines.replaceChildren(...said.map(({ from, text }) => newLine(from, text)));
  if (said.length === 0) {
    lines.append(newLine("empty", words.empty));
  }
  showReply(reply);
  lines.scrollTop = lines.scrollHeight;
}

export function addLine({ from, text }) {
  follow(() => {
    lines.querySelector(".empty")?.remove();
    if (from === "assistant" && replyLine) {
      replyLine.textContent = text;
      replyLine = null;
    } else {
      lines.append(newLine(from, text));
    }
  });
}

// The reply that is being given, as far as it goes.
export function showReply(text) {
  if (!text) {
    return;
  }
  follow(() => {
    lines.querySelector(".empty")?.remove();
    if (!replyLine) {
      replyLine = newLine("assistant", "");
      lines.append(replyLine);
    }
    replyLine.textContent = text;
  });
}

export function showState(state) {
  talk.dataset.state = state;
  doing.textContent = words.states[state];
  stopButton.hidden = !BUSY.includes(state);
}

export function showTrouble(error) {
  trouble.textContent = error instanceof NoConnection ? words.notSent : (error?.message ?? "");
}

export function takeOver(isHandsOn) {
  lines.hidden = isHandsOn;
  keys.hidden = !isHandsOn;
  requestForm.hidden = isHandsOn;
  typingForm.hidden = !isHandsOn;
}

function fitToText() {
  request.style.height = "auto";
  request.style.height = `${request.scrollHeight}px`;
}

async function sendRequest(event) {
  event.preventDefault();
  const text = request.value.trim();
  if (!text) {
    return;
  }
  fly(requestForm.querySelector(".send"), find("#stage"));
  request.value = "";
  fitToText();
  try {
    await call("/api/ask", { body: { text } });
    showTrouble(null);
  } catch (error) {
    request.value ||= text;
    fitToText();
    showTrouble(error);
  }
}

async function typeOnMac(event) {
  event.preventDefault();
  const text = typing.value;
  if (!text) {
    return;
  }
  typing.value = "";
  try {
    await act({ type: "type", text });
    showTrouble(null);
  } catch (error) {
    typing.value ||= text;
    showTrouble(error);
  }
}

function keyButton({ keys: name, turn }) {
  const button = document.createElement("button");
  button.type = "button";
  if (turn === undefined) {
    button.textContent = name;
  } else {
    const arrow = find("#arrow-shape").content.cloneNode(true);
    arrow.firstElementChild.style.transform = `rotate(${turn}deg)`;
    button.append(arrow);
    button.setAttribute("aria-label", name);
  }
  // The field keeps the focus, so the phone's keyboard stays open.
  button.addEventListener("pointerdown", (event) => event.preventDefault());
  button.addEventListener("click", () => act({ type: "press", keys: name }).catch(showTrouble));
  return button;
}

export function prepare() {
  stopButton.textContent = words.stop;
  request.placeholder = words.request;
  request.setAttribute("aria-label", words.request);
  requestForm.querySelector(".send").setAttribute("aria-label", words.send);
  typing.placeholder = words.typing;
  typing.setAttribute("aria-label", words.typing);
  typingForm.querySelector(".send").setAttribute("aria-label", words.type);
  hideButton.setAttribute("aria-label", words.hide);
  keys.append(...KEYS.map(keyButton));

  requestForm.addEventListener("submit", sendRequest);
  typingForm.addEventListener("submit", typeOnMac);
  request.addEventListener("input", fitToText);
  request.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      requestForm.requestSubmit();
    }
  });
  hideButton.addEventListener("click", () => {
    const isHidden = typing.type === "text";
    typing.type = isHidden ? "password" : "text";
    hideButton.setAttribute("aria-pressed", isHidden);
  });
  stopButton.addEventListener("click", () => {
    call("/api/stop", { body: {} }).catch(showTrouble);
  });
}
