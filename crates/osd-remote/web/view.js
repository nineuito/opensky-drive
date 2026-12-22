// Which part of a display is shown, and where. Positions on the stage are in CSS pixels from
// its top left; positions in the picture are the ones the Mac uses.

const MOST_ZOOM = 10;
// Below this the whole picture is shown.
const LEAST_ZOOM = 1.08;
// How much is asked for around the visible part, so a small move shows no edge.
const MARGIN = 0.12;

const clamp = (value, least, most) => Math.min(Math.max(value, least), most);

export class View {
  #stage = { width: 1, height: 1 };
  #picture = { width: 1, height: 1 };
  #zoom = 1;
  #x = 0;
  #y = 0;
  // The place in the picture that was touched last.
  #touched = null;

  get isZoomed() {
    return this.#zoom > LEAST_ZOOM;
  }

  // CSS pixels for one pixel of the picture.
  get scale() {
    return this.#fit * this.#zoom;
  }

  // The scale at which the whole picture fits on the stage.
  get #fit() {
    const { width, height } = this.#stage;
    return Math.min(width / this.#picture.width, height / this.#picture.height);
  }

  get place() {
    return { x: this.#x, y: this.#y, scale: this.scale };
  }

  // A stage of another size shows the picture as large as before, around the place that was
  // touched last: the phone's keyboard may open because of what is there.
  setStage(width, height) {
    const { scale, isZoomed } = this;
    const middle = this.#touched ?? this.toPicture(this.#stage.width / 2, this.#stage.height / 2);
    this.#stage = { width: Math.max(width, 1), height: Math.max(height, 1) };
    if (isZoomed) {
      this.#zoom = clamp(scale / this.#fit, 1, MOST_ZOOM);
    }
    this.#x = this.#stage.width / 2 - middle.x * this.scale;
    this.#y = this.#stage.height / 2 - middle.y * this.scale;
    this.#keepInside();
  }

  setPicture(width, height) {
    this.#picture = { width, height };
    this.#touched = null;
    this.reset();
  }

  touch(point) {
    this.#touched = point;
  }

  reset() {
    this.#zoom = 1;
    this.#keepInside();
  }

  // Zooms in until the picture leaves no part of the stage empty.
  cover() {
    const { width, height } = this.#stage;
    const [across, down] = [width / this.#picture.width, height / this.#picture.height];
    this.zoomAt({ x: width / 2, y: height / 2 }, Math.max(across, down) / this.scale);
  }

  pan(dx, dy) {
    this.#touched = null;
    this.#x += dx;
    this.#y += dy;
    this.#keepInside();
  }

  // Zooms by `ratio` and keeps what is at this place of the stage where it is.
  zoomAt(at, ratio) {
    this.pinch(at, at, ratio);
  }

  // Zooms by `ratio` and brings what is at one place of the stage to another.
  pinch(from, to, ratio) {
    const point = this.toPicture(from.x, from.y);
    this.#touched = null;
    this.#zoom = clamp(this.#zoom * ratio, 1, MOST_ZOOM);
    this.#x = to.x - point.x * this.scale;
    this.#y = to.y - point.y * this.scale;
    this.#keepInside();
  }

  toPicture(x, y) {
    return { x: (x - this.#x) / this.scale, y: (y - this.#y) / this.scale };
  }

  isInPicture({ x, y }) {
    return x >= 0 && y >= 0 && x < this.#picture.width && y < this.#picture.height;
  }

  // The part of the picture to ask for, or null for all of it.
  region() {
    if (!this.isZoomed) {
      return null;
    }
    const { width, height } = this.#picture;
    const start = this.toPicture(0, 0);
    const end = this.toPicture(this.#stage.width, this.#stage.height);
    const [spareX, spareY] = [(end.x - start.x) * MARGIN, (end.y - start.y) * MARGIN];
    return {
      left: Math.floor(clamp(start.x - spareX, 0, width)),
      top: Math.floor(clamp(start.y - spareY, 0, height)),
      right: Math.ceil(clamp(end.x + spareX, 0, width)),
      bottom: Math.ceil(clamp(end.y + spareY, 0, height)),
    };
  }

  // A picture smaller than the stage stays in its middle; a larger one leaves no gap.
  #keepInside() {
    const inside = (offset, stage, picture) =>
      picture <= stage ? (stage - picture) / 2 : clamp(offset, stage - picture, 0);
    this.#x = inside(this.#x, this.#stage.width, this.#picture.width * this.scale);
    this.#y = inside(this.#y, this.#stage.height, this.#picture.height * this.scale);
  }
}
