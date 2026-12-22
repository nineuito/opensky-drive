// The Mac's screen on the page: the whole display, and above it the part that is zoomed in on,
// which comes in more detail.

import { call, WrongKey } from "./connection.js";
import { View } from "./view.js";

// The Mac tells pages apart by this.
const PAGE = crypto.getRandomValues(new Uint32Array(1))[0];
const WIDEST = 2000;
const NARROWEST = 320;
// Widths go up in steps, so a small change of the layout does not ask for another picture.
const WIDTH_STEP = 32;
const PAUSE_AFTER_FAILURE = 1500;

const pause = (time) => new Promise((resolve) => setTimeout(resolve, time));

export class Screen {
  view = new View();
  // Set by the page.
  onPicture = () => {};
  onTrouble = () => {};

  #world = document.querySelector("#world");
  #whole = document.querySelector("#whole");
  #detail = document.querySelector("#detail");
  #display = null;
  #asked = null;
  #have = null;
  #request = new AbortController();
  #isWatching = false;

  show(display) {
    const { number, width, height } = this.#display ?? {};
    if (display.number === number && display.width === width && display.height === height) {
      return;
    }
    this.#display = display;
    this.view.setPicture(display.width, display.height);
    this.#whole.style.width = `${display.width}px`;
    this.#whole.style.height = `${display.height}px`;
    this.#detail.hidden = true;
    this.place();
    this.refresh();
  }

  get display() {
    return this.#display;
  }

  // Puts the picture where the view has it.
  place() {
    const { x, y, scale } = this.view.place;
    this.#world.style.transform = `translate(${x}px, ${y}px) scale(${scale})`;
  }

  // Asks for what is in view now, if that is not what is being watched already.
  refresh() {
    const wanted = this.#wanted();
    if (JSON.stringify(wanted) !== JSON.stringify(this.#asked)) {
      this.#asked = wanted;
      this.#have = null;
      this.#request.abort();
    }
  }

  async watch() {
    if (this.#isWatching) {
      return;
    }
    this.#isWatching = true;
    while (this.#isWatching) {
      if (this.#asked === null || document.hidden) {
        await pause(200);
        continue;
      }
      await this.#next();
    }
  }

  // Asks again, for a request over a line that died may never be answered.
  askAgain() {
    this.#request.abort();
  }

  stop() {
    this.#isWatching = false;
    this.#request.abort();
  }

  async #next() {
    const asked = this.#asked;
    this.#request = new AbortController();
    const { signal } = this.#request;
    try {
      const response = await call(`/api/screen?${this.#query(asked)}`, { signal });
      if (response.status === 200) {
        const data = await response.arrayBuffer();
        await this.#draw(response.headers, data, asked);
      }
      this.onPicture();
    } catch (error) {
      if (signal.aborted) {
        return;
      }
      this.#have = null;
      this.onTrouble(error);
      if (error instanceof WrongKey) {
        this.#isWatching = false;
        return;
      }
      await pause(PAUSE_AFTER_FAILURE);
    }
  }

  #wanted() {
    const region = this.view.region();
    const shown = region ? region.right - region.left : this.#display.width;
    const width = Math.ceil((shown * this.view.scale * devicePixelRatio) / WIDTH_STEP) * WIDTH_STEP;
    return {
      display: this.#display.number,
      region,
      width: Math.min(Math.max(width, NARROWEST), WIDEST),
    };
  }

  #query({ display, region, width }) {
    const query = new URLSearchParams({ page: PAGE, display, width });
    if (region) {
      query.set("region", [region.left, region.top, region.right, region.bottom].join());
    }
    if (this.#have !== null) {
      query.set("have", this.#have);
    }
    return query;
  }

  // Draws the parts that changed: for each its left and top edge, the length of a JPEG, and it.
  async #draw(headers, data, asked) {
    const bytes = new DataView(data);
    const parts = [];
    for (let at = 0; at < data.byteLength; ) {
      const length = bytes.getUint32(at + 4);
      const jpeg = new Blob([new Uint8Array(data, at + 8, length)], { type: "image/jpeg" });
      const place = { x: bytes.getUint16(at), y: bytes.getUint16(at + 2) };
      parts.push(createImageBitmap(jpeg).then((picture) => ({ ...place, picture })));
      at += 8 + length;
    }
    const drawn = await Promise.all(parts);
    // Meanwhile another view may have been asked for.
    if (asked !== this.#asked) {
      return;
    }
    const canvas = asked.region ? this.#detail : this.#whole;
    const [width, height] = headers.get("X-Size").split("x").map(Number);
    if (canvas.width !== width || canvas.height !== height) {
      canvas.width = width;
      canvas.height = height;
    }
    const context = canvas.getContext("2d", { alpha: false });
    for (const { x, y, picture } of drawn) {
      context.drawImage(picture, x, y);
      picture.close();
    }
    this.#have = headers.get("X-Picture");
    this.#detail.hidden = !asked.region;
    if (asked.region) {
      const { left, top, right, bottom } = asked.region;
      Object.assign(canvas.style, {
        left: `${left}px`,
        top: `${top}px`,
        width: `${right - left}px`,
        height: `${bottom - top}px`,
      });
    }
  }
}
