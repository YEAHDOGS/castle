// Play on the castle, the parts with no screen of their own: the bytes that pass between the
// app and a game the castle is playing (castled/src/arcade_stream/wire.rs), what each console's
// pad looks like, and how a finger, a controller or a keyboard becomes a pad state.
//
// What the player holds goes out as whole states, each with a number that only grows. A post
// carries every state the castle has not said it got, so one that is lost or overtaken costs
// nothing, and a short tap is never missed.

const HEAD = 10;
/** Larger than any frame the castle sends: past it the line is not speaking this language. */
const MAX_FRAME = 4 * 1024 * 1024;

export const KIND = { HELLO: 1, CONFIG: 2, PICTURE: 3, SOUND: 4, STATE: 5, END: 6, ECHO: 7 };
const KEY_FLAG = 1;

/** Cuts what the castle sends into frames, however the network cut it. */
export class Frames {
  #kept = new Uint8Array(0);

  /** @returns {{ kind: number, key: boolean, stamp: number, data: Uint8Array }[]} the frames now whole */
  push(bytes) {
    let all = bytes;
    if (this.#kept.length) {
      all = new Uint8Array(this.#kept.length + bytes.length);
      all.set(this.#kept);
      all.set(bytes, this.#kept.length);
    }
    const view = new DataView(all.buffer, all.byteOffset, all.byteLength);
    const out = [];
    let at = 0;
    while (all.length - at >= HEAD) {
      const size = view.getUint32(at + 2);
      if (size > MAX_FRAME) throw new Error('The castle sent something this app cannot read.');
      if (all.length - at < HEAD + size) break;
      out.push({ kind: view.getUint8(at), key: (view.getUint8(at + 1) & KEY_FLAG) !== 0, stamp: view.getUint32(at + 6), data: all.subarray(at + HEAD, at + HEAD + size) });
      at += HEAD + size;
    }
    this.#kept = all.slice(at);
    return out;
  }
}

/** The name a video decoder takes for the pictures an avcC record describes. */
export const videoCodec = (avcc) => `avc1.${[...avcc.subarray(1, 4)].map((b) => b.toString(16).padStart(2, '0')).join('')}`;

// ---------------------------------------------------------------- pad states

const POST_VERSION = 1;
const PAD_BYTES = 14;
/** The most states one post may carry (wire.rs). */
export const MAX_PADS = 32;

/** @typedef {{ buttons: number, sticks: number[] }} Pad  buttons: bits of BIT; sticks: left x, y, right x, y in -1..1 */

/** The buttons of a RetroPad, the pad every core knows. */
export const BIT = { b: 0, y: 1, select: 2, start: 3, up: 4, down: 5, left: 6, right: 7, a: 8, x: 9, l: 10, r: 11, l2: 12, r2: 13, l3: 14, r3: 15 };

export const NOTHING = Object.freeze({ buttons: 0, sticks: Object.freeze([0, 0, 0, 0]) });

const axis = (v) => Math.max(-32767, Math.min(32767, Math.round(v * 32767)));

/**
 * One post: the stamp of the newest picture this app has, then pad states.
 * @param {(Pad & { seq: number })[]} pads
 */
export function post(stamp, pads) {
  const out = new Uint8Array(6 + pads.length * PAD_BYTES);
  const view = new DataView(out.buffer);
  view.setUint8(0, POST_VERSION);
  view.setUint32(1, stamp);
  view.setUint8(5, pads.length);
  pads.forEach((pad, i) => {
    const at = 6 + i * PAD_BYTES;
    view.setUint32(at, pad.seq);
    view.setUint16(at + 4, pad.buttons);
    pad.sticks.forEach((v, s) => view.setInt16(at + 6 + s * 2, axis(v)));
  });
  return out;
}

/** What several things held at once come to: any button down is down, the stick pushed furthest counts. */
export function merge(...pads) {
  const out = { buttons: 0, sticks: [0, 0, 0, 0] };
  for (const pad of pads) {
    if (!pad) continue;
    out.buttons |= pad.buttons;
    for (const s of [0, 2]) {
      if (Math.hypot(pad.sticks[s], pad.sticks[s + 1]) > Math.hypot(out.sticks[s], out.sticks[s + 1])) {
        out.sticks[s] = pad.sticks[s];
        out.sticks[s + 1] = pad.sticks[s + 1];
      }
    }
  }
  return out;
}

const same = (a, b) => a.buttons === b.buttons && a.sticks.every((v, i) => axis(v) === axis(b.sticks[i]));

/**
 * Sends what the player holds. At most one post every `gap` ms and three under way; the first
 * change goes at once, so on a quiet line nothing waits.
 * @param {{ send: (body: Uint8Array) => Promise<any>, gap: number, lost: (err: Error) => void,
 *   now?: () => number, later?: (fn: () => void, ms: number) => any }} how
 */
export class Sender {
  static UNDER_WAY = 3;
  /** The castle is told which picture came last this often, pressed or not (pace.rs). */
  static SAY_EVERY = 500;

  stamp = 0;
  #seq = 0;
  #held = NOTHING;
  /** States no post that arrived has carried yet. */
  #unsaid = [];
  #under = 0;
  #last = -Infinity;
  #timer = null;
  #said = -1;
  #sent = new Map(); // seq -> when it left
  #closed = false;

  constructor({ send, gap, lost, now = () => performance.now(), later = (fn, ms) => setTimeout(fn, ms) }) {
    Object.assign(this, { send, gap, lost, now, later });
  }

  /** @param {Pad} pad what is held now */
  hold(pad) {
    if (this.#closed || same(pad, this.#held)) return;
    this.#say(pad);
  }

  /** Says what is held once more: the castle let go of it when the line was lost. */
  again() {
    if (!this.#closed) this.#say(this.#held);
  }

  #say(pad) {
    this.#held = pad;
    const state = { seq: ++this.#seq, buttons: pad.buttons, sticks: [...pad.sticks] };
    const last = this.#unsaid.at(-1);
    // Only a stick moved since a state that has not left: where it is now is enough.
    if (last && !last.left && last.buttons === state.buttons) this.#unsaid.pop();
    this.#unsaid.push(state);
    if (this.#unsaid.length > MAX_PADS) this.#unsaid.shift();
    this.#flush();
  }

  /** Called now and then while a game is on: says what came last when nothing else did. */
  tick() {
    if (this.now() - this.#last >= Sender.SAY_EVERY && (this.stamp !== this.#said || this.#unsaid.length)) this.#post();
  }

  /** How long ago the state with this number left, when the castle says the game has it. */
  echo(seq) {
    const at = this.#sent.get(seq);
    for (const old of this.#sent.keys()) if (old <= seq) this.#sent.delete(old);
    return at === undefined ? null : this.now() - at;
  }

  close() {
    this.#closed = true;
  }

  #flush() {
    if (this.#closed || this.#timer || this.#under >= Sender.UNDER_WAY) return;
    const wait = this.#last + this.gap - this.now();
    if (wait <= 0) return this.#post();
    this.#timer = this.later(() => {
      this.#timer = null;
      if (this.#unsaid.some((s) => !s.left)) this.#flush();
    }, wait);
  }

  async #post() {
    if (this.#closed || this.#under >= Sender.UNDER_WAY) return;
    const pads = [...this.#unsaid];
    const now = this.now();
    this.#last = now;
    this.#said = this.stamp;
    this.#under++;
    for (const pad of pads) {
      if (!pad.left) this.#sent.set(pad.seq, now);
      pad.left = true;
    }
    try {
      await this.send(post(this.stamp, pads));
      this.#unsaid = this.#unsaid.filter((pad) => !pads.includes(pad));
    } catch (err) {
      for (const pad of pads) pad.left = false; // the next post carries them again
      if (!this.#closed) this.lost(err);
    } finally {
      this.#under--;
    }
    if (this.#unsaid.some((s) => !s.left)) this.#flush();
  }
}

// ---------------------------------------------------------------- each console's pad

/**
 * What a console's pad has. `face`: its main buttons, each at a place in a 3 by 3 square
 * (column, row) with the RetroPad button its core reads, or a push of the right stick.
 * `left`, `right`: shoulders and triggers, the outer one first. `stick`, `stick2`: whether it
 * has them. `middle`: the small ones.
 */
const START = { label: 'START', bit: BIT.start };
const SELECT = { label: 'SELECT', bit: BIT.select };
const key = (label, bit, col, row, colour) => ({ label, bit, at: [col, row], colour });
const push = (label, stick, col, row) => ({ label, stick, at: [col, row], colour: '#e8c840', small: true });
const DIAMOND = [key('X', BIT.x, 1, 0), key('Y', BIT.y, 0, 1), key('A', BIT.a, 2, 1), key('B', BIT.b, 1, 2)];
const TWO = [key('B', BIT.b, 0, 1), key('A', BIT.a, 2, 1)];
const SHAPES = [key('△', BIT.x, 1, 0, '#5fd3a5'), key('□', BIT.y, 0, 1, '#e88fc0'), key('○', BIT.a, 2, 1, '#f0705a'), key('✕', BIT.b, 1, 2, '#7fb2f0')];

const PADS = {
  'Nintendo - Nintendo Entertainment System': { face: TWO, middle: [SELECT, START] },
  'Nintendo - Super Nintendo Entertainment System': { face: DIAMOND, left: [{ label: 'L', bit: BIT.l }], right: [{ label: 'R', bit: BIT.r }], middle: [SELECT, START] },
  'Nintendo - Nintendo 64': {
    face: [push('C▲', [3, -1], 2, 0), push('C◀', [2, -1], 1, 0), push('C▶', [2, 1], 2, 1), push('C▼', [3, 1], 1, 1), key('B', BIT.y, 0, 1, '#5fd3a5'), key('A', BIT.b, 0, 2, '#7fb2f0')],
    left: [{ label: 'L', bit: BIT.l }, { label: 'Z', bit: BIT.l2 }], right: [{ label: 'R', bit: BIT.r }], middle: [START], stick: true,
  },
  'Nintendo - GameCube': {
    face: [key('Y', BIT.y, 1, 0), key('X', BIT.x, 2, 1), key('A', BIT.a, 1, 1, '#5fd3a5'), key('B', BIT.b, 0, 2, '#f0705a')],
    left: [{ label: 'L', bit: BIT.l2 }], right: [{ label: 'R', bit: BIT.r2 }, { label: 'Z', bit: BIT.r }], middle: [START], stick: true, stick2: true,
  },
  'Nintendo - Wii': {
    face: [key('C', BIT.x, 0, 0), key('Z', BIT.y, 0, 1), key('A', BIT.a, 2, 1), key('B', BIT.b, 1, 2)],
    left: [{ label: 'SHAKE N', bit: BIT.l2 }], right: [{ label: 'SHAKE W', bit: BIT.r2 }],
    middle: [{ label: '−', bit: BIT.l }, { label: '1', bit: BIT.start }, { label: '2', bit: BIT.select }, { label: '+', bit: BIT.r }, { label: 'HOME', bit: BIT.r3 }], stick: true, stick2: true,
  },
  'Nintendo - Game Boy Color': { face: TWO, middle: [SELECT, START] },
  'Nintendo - Game Boy Advance': { face: TWO, left: [{ label: 'L', bit: BIT.l }], right: [{ label: 'R', bit: BIT.r }], middle: [SELECT, START] },
  // The lower screen is touched with the right stick, which moves a pointer over it, and TOUCH.
  'Nintendo - Nintendo DS': { face: DIAMOND, left: [{ label: 'L', bit: BIT.l }], right: [{ label: 'R', bit: BIT.r }, { label: 'TOUCH', bit: BIT.r2 }], middle: [SELECT, START], stick2: true },
  'Sony - PlayStation Portable': { face: SHAPES, left: [{ label: 'L', bit: BIT.l }], right: [{ label: 'R', bit: BIT.r }], middle: [SELECT, START], stick: true },
  'Sega - Dreamcast': { face: [key('Y', BIT.x, 1, 0, '#5fd3a5'), key('X', BIT.y, 0, 1, '#e8c840'), key('B', BIT.a, 2, 1, '#7fb2f0'), key('A', BIT.b, 1, 2, '#f0705a')], left: [{ label: 'L', bit: BIT.l2 }], right: [{ label: 'R', bit: BIT.r2 }], middle: [START], stick: true },
  'Sega - Mega Drive - Genesis': {
    face: [key('X', BIT.l, 0, 0), key('Y', BIT.x, 1, 0), key('Z', BIT.r, 2, 0), key('A', BIT.y, 0, 1), key('B', BIT.b, 1, 1), key('C', BIT.a, 2, 1)],
    middle: [{ label: 'MODE', bit: BIT.select }, START],
  },
  'Atari - 7800': { face: [key('1', BIT.b, 0, 1), key('2', BIT.a, 2, 1)], middle: [SELECT, { label: 'PAUSE', bit: BIT.start }] },
  'Atari - Jaguar': { face: [key('C', BIT.y, 0, 2), key('B', BIT.b, 1, 1), key('A', BIT.a, 2, 0)], middle: [{ label: 'OPTION', bit: BIT.select }, { label: 'PAUSE', bit: BIT.start }] },
};
const PLAYSTATION = {
  face: SHAPES, left: [{ label: 'L2', bit: BIT.l2 }, { label: 'L1', bit: BIT.l }], right: [{ label: 'R2', bit: BIT.r2 }, { label: 'R1', bit: BIT.r }],
  middle: [SELECT, { label: 'L3', bit: BIT.l3 }, { label: 'R3', bit: BIT.r3 }, START], stick: true, stick2: true,
};

/** A system's pad. One not listed gets the whole of it: a PlayStation's. */
export function padOf(system) {
  const pad = PADS[system] || PLAYSTATION;
  return { left: [], right: [], stick: false, stick2: false, ...pad };
}

// ---------------------------------------------------------------- fingers

const DPAD_DEAD = 0.22; // of the cross's half-width: a thumb resting in the middle presses nothing
const DIAGONAL = 0.42; // how far off an axis a push still counts as both ways

/** The d-pad buttons a finger presses, from how far it is from the cross's middle (-1..1). */
export function dpadBits(x, y) {
  const reach = Math.max(Math.abs(x), Math.abs(y));
  if (reach < DPAD_DEAD) return 0;
  let bits = 0;
  if (Math.abs(x) > reach * DIAGONAL) bits |= 1 << (x > 0 ? BIT.right : BIT.left);
  if (Math.abs(y) > reach * DIAGONAL) bits |= 1 << (y > 0 ? BIT.down : BIT.up);
  return bits;
}

const STICK_DEAD = 0.1;

/** A stick pushed this far from its middle (1 is its edge), in a round gate, with the first
 *  bit ignored and the rest stretched so that it still starts from nothing. */
export function stickAt(x, y) {
  const reach = Math.hypot(x, y);
  if (reach < STICK_DEAD) return [0, 0];
  const out = Math.min(1, (reach - STICK_DEAD) / (1 - STICK_DEAD));
  // A sixty-fourth is as fine as a thumb is, and keeps a resting one from sending for ever.
  return [x, y].map((v) => Math.round((v / reach) * out * 64) / 64 || 0);
}

/** The pad state of what is pressed on screen: `controls` as padOf gives them, sticks as pushed. */
export function fromControls(controls, dpad = 0, left = [0, 0], right = [0, 0]) {
  const out = { buttons: dpad, sticks: [...left, ...right] };
  for (const control of controls) {
    if (control.stick) out.sticks[control.stick[0]] = control.stick[1];
    else out.buttons |= 1 << control.bit;
  }
  return out;
}

// ---------------------------------------------------------------- a controller

// The browser's "standard" layout to the RetroPad, by where a button is: the lower one is B.
const STANDARD = ['b', 'a', 'y', 'x', 'l', 'r', 'l2', 'r2', 'select', 'start', 'l3', 'r3', 'up', 'down', 'left', 'right'].map((name) => BIT[name]);
const PULLED = 0.35;

/** @param {Gamepad} pad */
export function fromGamepad(pad) {
  let buttons = 0;
  STANDARD.forEach((bit, i) => {
    const button = pad.buttons[i];
    if (button && (button.pressed || button.value > PULLED)) buttons |= 1 << bit;
  });
  const [lx = 0, ly = 0, rx = 0, ry = 0] = pad.axes;
  return { buttons, sticks: [...stickAt(lx, ly), ...stickAt(rx, ry)] };
}

/** View and Menu (Select and Start) held together: what opens the player's own menu. */
export const MENU_CHORD = (1 << BIT.select) | (1 << BIT.start);

// ---------------------------------------------------------------- the keyboard

const ARROWS = { ArrowUp: ['up', 1, -1], ArrowDown: ['down', 1, 1], ArrowLeft: ['left', 0, -1], ArrowRight: ['right', 0, 1] };
const KEYS = { KeyZ: 'b', KeyX: 'a', KeyA: 'y', KeyS: 'x', KeyQ: 'l', KeyW: 'r', KeyE: 'l2', KeyR: 'r2', Enter: 'start', ShiftRight: 'select', Backspace: 'select', KeyT: 'up', KeyG: 'down', KeyF: 'left', KeyH: 'right' };
const RIGHT_STICK = { KeyI: [3, -1], KeyK: [3, 1], KeyJ: [2, -1], KeyL: [2, 1] };

/** Whether the player takes this key (KeyboardEvent.code). */
export const takesKey = (code) => [ARROWS, KEYS, RIGHT_STICK].some((keys) => Object.hasOwn(keys, code));

/**
 * The pad state of the keys held. The arrows push the stick on a console that has one (its
 * d-pad is then T F G H), and the d-pad on one that has not.
 * @param {Iterable<string>} codes
 */
export function fromKeys(codes, hasStick = false) {
  const out = { buttons: 0, sticks: [0, 0, 0, 0] };
  for (const code of codes) {
    if (ARROWS[code]) {
      const [name, at, way] = ARROWS[code];
      if (hasStick) out.sticks[at] += way;
      else out.buttons |= 1 << BIT[name];
    } else if (RIGHT_STICK[code]) out.sticks[RIGHT_STICK[code][0]] += RIGHT_STICK[code][1];
    else if (KEYS[code]) out.buttons |= 1 << BIT[KEYS[code]];
  }
  return out;
}

// ---------------------------------------------------------------- sound

/**
 * When each ten milliseconds of sound is to be played. Sound comes as unevenly as the network
 * brings it, so it is played a little late; how late follows how it came.
 */
export class Beat {
  static LEAD = 0.05; // seconds kept ahead when starting, or after running out
  static MOST = 0.16; // more than this ahead is delay for nothing
  #next = 0;
  #least = Infinity;
  #count = 0;

  /** @returns {number | null} when to play a piece `long` seconds long that came at `now`; null to leave it out */
  at(now, long) {
    if (this.#next < now + 0.004) {
      this.#next = now + Beat.LEAD;
      this.#least = Infinity;
      this.#count = 0;
    }
    const ahead = this.#next - now;
    this.#least = Math.min(this.#least, ahead);
    // Too far ahead, or never near running out for two seconds: leave one out and be nearer.
    const late = ahead > Beat.MOST || (++this.#count >= 200 && this.#least > Beat.LEAD + 0.02);
    if (this.#count >= 200) {
      this.#count = 0;
      this.#least = Infinity;
    }
    if (late) return null;
    const when = this.#next;
    this.#next += long;
    return when;
  }
}
