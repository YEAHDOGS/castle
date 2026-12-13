// Pinch to zoom on a picture of a screen (a machine's or a phone's), in the app's own hands:
// the Android app's web view does not zoom the page, and zooming the page would not keep a
// tap landing on the right place of the machine anyway.
//
// Two fingers pinch and move the picture. With `onePan`, one finger moves it too once it is
// zoomed (the watch-only view); without it, one finger stays the caller's (Take Control,
// where one finger clicks and drags on the machine). Ctrl + wheel (a trackpad's pinch on a
// computer) zooms around the pointer.
//
// Everything is in the coordinates of the element the picture fills (`rect`): the picture
// is drawn with `style`, a translate then a scale from its top left corner, and `toContent`
// turns a pointer back into where it is on the unzoomed picture.

const MAX_ZOOM = 6;
const WHEEL_RATE = 0.01; // how fast Ctrl + wheel zooms, per wheel pixel

export class Zoom {
  z = $state(1);
  x = $state(0);
  y = $state(0);
  #points = new Map(); // pointer id -> { x, y } in rect coordinates
  #pinch = null; // { dist, z, mid, x, y } when two fingers went down
  #gesture = false; // a pinch or pan is on: no pointer of it is the caller's until all are up
  #last = null; // one finger panning: where it was

  constructor({ onePan = false } = {}) {
    this.onePan = onePan;
  }

  get zoomed() {
    return this.z > 1.01;
  }

  get style() {
    return `transform: translate(${this.x}px, ${this.y}px) scale(${this.z}); transform-origin: 0 0;`;
  }

  reset() {
    this.z = 1;
    this.x = 0;
    this.y = 0;
  }

  /** A pointer's place on the unzoomed picture, in rect coordinates. */
  toContent(clientX, clientY, rect) {
    return { x: (clientX - rect.left - this.x) / this.z, y: (clientY - rect.top - this.y) / this.z };
  }

  /** Call on pointerdown. True when the pointer is part of a zoom gesture: the caller drops its own. */
  down(e, rect) {
    this.#points.set(e.pointerId, { x: e.clientX - rect.left, y: e.clientY - rect.top });
    if (this.#points.size >= 2) {
      const [a, b] = [...this.#points.values()];
      this.#pinch = { dist: Math.max(1, Math.hypot(a.x - b.x, a.y - b.y)), z: this.z, mid: { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 }, x: this.x, y: this.y };
      this.#gesture = true;
      this.#last = null;
      return true;
    }
    if (this.onePan && this.zoomed) {
      this.#gesture = true;
      this.#last = { x: e.clientX - rect.left, y: e.clientY - rect.top };
      return true;
    }
    return this.#gesture;
  }

  /** Call on pointermove. True when the zoom used it. */
  move(e, rect) {
    if (!this.#points.has(e.pointerId)) return false;
    const at = { x: e.clientX - rect.left, y: e.clientY - rect.top };
    this.#points.set(e.pointerId, at);
    if (this.#pinch && this.#points.size >= 2) {
      const [a, b] = [...this.#points.values()];
      const p = this.#pinch;
      const z = Math.min(MAX_ZOOM, Math.max(1, (p.z * Math.hypot(a.x - b.x, a.y - b.y)) / p.dist));
      const mid = { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 };
      // The point of the picture under the fingers when they went down stays under them.
      const cx = (p.mid.x - p.x) / p.z;
      const cy = (p.mid.y - p.y) / p.z;
      this.#set(z, mid.x - cx * z, mid.y - cy * z, rect);
      return true;
    }
    if (this.#last) {
      this.#set(this.z, this.x + at.x - this.#last.x, this.y + at.y - this.#last.y, rect);
      this.#last = at;
      return true;
    }
    return this.#gesture;
  }

  /** Call on pointerup and pointercancel. True when the pointer was part of a zoom gesture. */
  up(e) {
    const was = this.#gesture;
    this.#points.delete(e.pointerId);
    if (this.#points.size < 2) this.#pinch = null;
    if (this.#points.size === 0) {
      this.#gesture = false;
      this.#last = null;
    }
    return was;
  }

  /** Ctrl + wheel, or a trackpad's pinch: zooms around the pointer. True when it did. */
  wheel(e, rect) {
    if (!e.ctrlKey) return false;
    e.preventDefault();
    const z = Math.min(MAX_ZOOM, Math.max(1, this.z * Math.exp(-e.deltaY * WHEEL_RATE)));
    const px = e.clientX - rect.left;
    const py = e.clientY - rect.top;
    this.#set(z, px - ((px - this.x) / this.z) * z, py - ((py - this.y) / this.z) * z, rect);
    return true;
  }

  // The picture always covers the view: no empty edge can be pulled in.
  #set(z, x, y, rect) {
    if (z <= 1.01) return this.reset();
    this.z = z;
    this.x = Math.min(0, Math.max(rect.width * (1 - z), x));
    this.y = Math.min(0, Math.max(rect.height * (1 - z), y));
  }
}
