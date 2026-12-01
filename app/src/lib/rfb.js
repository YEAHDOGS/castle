// A VNC (RFB 3.8, RFC 6143) viewer, written for Castle so the app needs no outside library.
// It speaks to the box's screen through the relay (relay.js): bytes in from the box are
// handed to `receive`, bytes for the box go out through `send`.
//
// What it understands: no password at the VNC level (the box's desktop starts locked, and
// unlocking takes the account's password, typed on the screen itself), 32-bit colour, and
// the Raw, CopyRect and Tight encodings (Tight's JPEG, fill and zlib with its three
// filters), plus the screen changing size (DesktopSize and ExtendedDesktopSize), which also
// lets the app ask the box for a desktop the size of the window it is shown in.

import { Inflater } from './inflate.js';

const ENC = { raw: 0, copyRect: 1, tight: 7, desktopSize: -223, lastRect: -224, extendedDesktopSize: -308 };
const JPEG_QUALITY = (level) => -32 + level; // pseudo-encodings -32..-23
const COMPRESS_LEVEL = (level) => -256 + level; // pseudo-encodings -256..-247
const TEXT = new TextDecoder('latin1');

/** The bytes a VNC server sends, read in order: an async queue of chunks. */
class Incoming {
  constructor() {
    this.chunks = [];
    this.length = 0;
    this.waiting = null;
    this.closed = false;
  }

  push(chunk) {
    this.chunks.push(chunk);
    this.length += chunk.length;
    this.wake();
  }

  close() {
    this.closed = true;
    this.wake();
  }

  wake() {
    const w = this.waiting;
    this.waiting = null;
    w?.();
  }

  /** The next n bytes, waiting for them to arrive. */
  async take(n) {
    while (this.length < n) {
      if (this.closed) throw new Error('The screen closed.');
      await new Promise((r) => (this.waiting = r));
    }
    const out = new Uint8Array(n);
    let filled = 0;
    while (filled < n) {
      const head = this.chunks[0];
      const used = Math.min(head.length, n - filled);
      out.set(head.subarray(0, used), filled);
      filled += used;
      if (used === head.length) this.chunks.shift();
      else this.chunks[0] = head.subarray(used);
    }
    this.length -= n;
    return out;
  }

  async u8() {
    return (await this.take(1))[0];
  }

  async u16() {
    const b = await this.take(2);
    return (b[0] << 8) | b[1];
  }

  async u32() {
    const b = await this.take(4);
    return ((b[0] << 24) | (b[1] << 16) | (b[2] << 8) | b[3]) >>> 0;
  }

  async s32() {
    return (await this.u32()) | 0;
  }
}

const u16be = (n) => [(n >> 8) & 255, n & 255];
const u32be = (n) => [(n >>> 24) & 255, (n >>> 16) & 255, (n >>> 8) & 255, n & 255];

export class Rfb {
  /**
   * canvas: where the screen is drawn. send(bytes): to the box.
   * onready({ width, height, name }), onresize({ width, height }), onclipboard(text),
   * onerror(message): what the app hears.
   */
  constructor({ canvas, send, onready = () => {}, onresize = () => {}, onclipboard = () => {}, onerror = () => {} }) {
    this.canvas = canvas;
    this.ctx = canvas.getContext('2d', { alpha: false });
    this.send = send;
    this.on = { ready: onready, resize: onresize, clipboard: onclipboard, error: onerror };
    this.incoming = new Incoming();
    this.zlib = [new Inflater(), new Inflater(), new Inflater(), new Inflater()];
    this.width = 0;
    this.height = 0;
    this.buttons = 0;
    this.canResize = false; // the server took ExtendedDesktopSize, so SetDesktopSize works
    this.screenId = 0;
    this.stopped = false;
    this.run().catch((err) => {
      if (!this.stopped) this.on.error(err?.message || 'The screen stopped.');
    });
  }

  receive(chunk) {
    this.incoming.push(chunk);
  }

  stop() {
    this.stopped = true;
    this.incoming.close();
  }

  // ---- The conversation ----

  async run() {
    const io = this.incoming;
    const version = TEXT.decode(await io.take(12));
    const match = /^RFB (\d{3})\.(\d{3})\n$/.exec(version);
    if (!match) throw new Error('That is not a VNC screen.');
    const minor = Number(match[1]) > 3 ? 8 : Number(match[2]);
    const speak = minor >= 8 ? 8 : minor >= 7 ? 7 : 3;
    this.send(new TextEncoder().encode(`RFB 003.00${speak}\n`));

    if (speak === 3) {
      const type = await io.u32();
      if (type === 0) throw new Error(await this.reason());
      if (type !== 1) throw new Error('The screen wants a VNC password, which Castle does not use.');
    } else {
      const count = await io.u8();
      if (count === 0) throw new Error(await this.reason());
      const types = await io.take(count);
      if (!types.includes(1)) throw new Error('The screen wants a VNC password, which Castle does not use.');
      this.send(new Uint8Array([1]));
      if (speak === 8 && (await io.u32()) !== 0) throw new Error(await this.reason());
    }

    this.send(new Uint8Array([1])); // ClientInit: share the desktop with other viewers
    const width = await io.u16();
    const height = await io.u16();
    await io.take(16); // the server's pixel format; ours is set below
    const name = TEXT.decode(await io.take(await io.u32()));
    this.resize(width, height);

    // 32 bits a pixel, little-endian, red in the lowest byte: what the canvas wants.
    this.send(new Uint8Array([0, 0, 0, 0, 32, 24, 0, 1, ...u16be(255), ...u16be(255), ...u16be(255), 0, 8, 16, 0, 0, 0]));
    const encodings = [ENC.tight, ENC.copyRect, ENC.raw, ENC.extendedDesktopSize, ENC.desktopSize, ENC.lastRect, JPEG_QUALITY(6), COMPRESS_LEVEL(2)];
    this.send(new Uint8Array([2, 0, ...u16be(encodings.length), ...encodings.flatMap(u32be)]));
    this.on.ready({ width, height, name });
    this.request(false);

    for (;;) {
      const type = await io.u8();
      if (type === 0) {
        await this.update();
        this.request(true);
      } else if (type === 1) {
        await io.take(3);
        await io.take((await io.u16()) * 6); // a colour map: not used in true colour
      } else if (type === 2) {
        // Bell: nothing to ring.
      } else if (type === 3) {
        await io.take(3);
        this.on.clipboard(TEXT.decode(await io.take(await io.u32())));
      } else {
        throw new Error(`The screen sent something this viewer does not know (${type}).`);
      }
    }
  }

  async reason() {
    const len = await this.incoming.u32();
    return TEXT.decode(await this.incoming.take(Math.min(len, 4096))) || 'The screen refused the connection.';
  }

  request(incremental) {
    if (!this.width || !this.height) return;
    this.send(new Uint8Array([3, incremental ? 1 : 0, ...u16be(0), ...u16be(0), ...u16be(this.width), ...u16be(this.height)]));
  }

  resize(width, height) {
    this.width = width;
    this.height = height;
    this.canvas.width = width;
    this.canvas.height = height;
    this.ctx.fillStyle = '#000';
    this.ctx.fillRect(0, 0, width, height);
    this.on.resize({ width, height });
  }

  async update() {
    const io = this.incoming;
    await io.take(1);
    const rects = await io.u16();
    for (let i = 0; i < rects; i++) {
      const x = await io.u16();
      const y = await io.u16();
      const w = await io.u16();
      const h = await io.u16();
      const enc = await io.s32();
      if (enc === ENC.lastRect) break;
      if (enc === ENC.raw) await this.raw(x, y, w, h);
      else if (enc === ENC.copyRect) {
        const sx = await io.u16();
        const sy = await io.u16();
        if (w && h) this.ctx.drawImage(this.canvas, sx, sy, w, h, x, y, w, h);
      } else if (enc === ENC.tight) await this.tight(x, y, w, h);
      else if (enc === ENC.desktopSize) this.resize(w, h);
      else if (enc === ENC.extendedDesktopSize) await this.extendedSize(x, y, w, h);
      else throw new Error(`The screen used an encoding this viewer does not know (${enc}).`);
    }
  }

  async extendedSize(reason, status, w, h) {
    const io = this.incoming;
    const screens = await io.u8();
    await io.take(3);
    for (let i = 0; i < screens; i++) {
      const id = await io.u32();
      await io.take(12);
      if (i === 0) this.screenId = id;
    }
    this.canResize = true;
    // reason 1 is the answer to our own request; status other than 0 means it was refused.
    if (reason === 1 && status !== 0) return;
    if (w !== this.width || h !== this.height) this.resize(w, h);
  }

  // ---- Encodings ----

  async raw(x, y, w, h) {
    if (!w || !h) return;
    const data = await this.incoming.take(w * h * 4);
    for (let i = 3; i < data.length; i += 4) data[i] = 255;
    this.ctx.putImageData(new ImageData(new Uint8ClampedArray(data.buffer, data.byteOffset, data.length), w, h), x, y);
  }

  /** Tight's lengths: 1 to 3 bytes, 7 bits each, low first. */
  async compactLength() {
    let len = 0;
    for (let shift = 0; shift < 21; shift += 7) {
      const b = await this.incoming.u8();
      len |= (b & 0x7f) << shift;
      if (!(b & 0x80) || shift === 14) break;
    }
    return len;
  }

  async tight(x, y, w, h) {
    const io = this.incoming;
    const control = await io.u8();
    for (let s = 0; s < 4; s++) if (control & (1 << s)) this.zlib[s] = new Inflater();
    const kind = control >> 4;
    if (kind === 8) {
      const [r, g, b] = await io.take(3);
      this.ctx.fillStyle = `rgb(${r},${g},${b})`;
      this.ctx.fillRect(x, y, w, h);
      return;
    }
    if (kind === 9) {
      const data = await io.take(await this.compactLength());
      const image = await createImageBitmap(new Blob([data], { type: 'image/jpeg' }));
      this.ctx.drawImage(image, x, y);
      image.close?.();
      return;
    }
    if (kind > 9) throw new Error('The screen sent a Tight rectangle this viewer does not know.');

    const stream = kind & 3;
    const filter = kind & 4 ? await io.u8() : 0;
    let palette = null;
    let size = w * h * 3;
    if (filter === 1) {
      const colours = (await io.u8()) + 1;
      palette = await io.take(colours * 3);
      size = colours === 2 ? Math.ceil(w / 8) * h : w * h;
    } else if (filter !== 0 && filter !== 2) {
      throw new Error('The screen used a Tight filter this viewer does not know.');
    }
    const data = size < 12 ? await io.take(size) : this.zlib[stream].push(await io.take(await this.compactLength()), size);
    if (data.length < size) throw new Error('The screen sent too little picture.');

    const pixels = new Uint8ClampedArray(w * h * 4);
    if (filter === 1) {
      const two = palette.length === 6;
      const rowBytes = Math.ceil(w / 8);
      for (let row = 0; row < h; row++) {
        for (let col = 0; col < w; col++) {
          const index = two ? (data[row * rowBytes + (col >> 3)] >> (7 - (col & 7))) & 1 : data[row * w + col];
          const o = (row * w + col) * 4;
          pixels[o] = palette[index * 3];
          pixels[o + 1] = palette[index * 3 + 1];
          pixels[o + 2] = palette[index * 3 + 2];
          pixels[o + 3] = 255;
        }
      }
    } else if (filter === 2) {
      // Gradient: each value is a prediction from left, above and above-left, plus the data.
      for (let row = 0; row < h; row++) {
        for (let col = 0; col < w; col++) {
          const o = (row * w + col) * 4;
          for (let c = 0; c < 3; c++) {
            const left = col ? pixels[o - 4 + c] : 0;
            const up = row ? pixels[o - w * 4 + c] : 0;
            const upLeft = row && col ? pixels[o - w * 4 - 4 + c] : 0;
            const predicted = Math.min(255, Math.max(0, left + up - upLeft));
            pixels[o + c] = (predicted + data[(row * w + col) * 3 + c]) & 255;
          }
          pixels[o + 3] = 255;
        }
      }
    } else {
      for (let i = 0, o = 0; i < w * h * 3; i += 3, o += 4) {
        pixels[o] = data[i];
        pixels[o + 1] = data[i + 1];
        pixels[o + 2] = data[i + 2];
        pixels[o + 3] = 255;
      }
    }
    this.ctx.putImageData(new ImageData(pixels, w, h), x, y);
  }

  // ---- What the person does ----

  /** The pointer at (x, y) in screen pixels, with the buttons held (bit 0 left, 1 middle, 2 right). */
  pointer(x, y, buttons = this.buttons) {
    this.buttons = buttons;
    const px = Math.max(0, Math.min(this.width - 1, Math.round(x)));
    const py = Math.max(0, Math.min(this.height - 1, Math.round(y)));
    this.send(new Uint8Array([5, buttons, ...u16be(px), ...u16be(py)]));
  }

  /** A turn of the wheel: buttons 4 (up) and 5 (down), pressed and let go. */
  wheel(x, y, down) {
    const bit = down ? 16 : 8;
    this.pointer(x, y, this.buttons | bit);
    this.pointer(x, y, this.buttons & ~bit);
  }

  key(keysym, down) {
    this.send(new Uint8Array([4, down ? 1 : 0, 0, 0, ...u32be(keysym)]));
  }

  /** Presses and lets go of each key in turn. */
  tap(...keysyms) {
    for (const k of keysyms) this.key(k, true);
    for (const k of [...keysyms].reverse()) this.key(k, false);
  }

  /** Puts text on the box's clipboard (Latin-1 is all VNC carries). */
  clipboard(text) {
    const bytes = Uint8Array.from(text, (ch) => (ch.charCodeAt(0) < 256 ? ch.charCodeAt(0) : 63));
    this.send(new Uint8Array([6, 0, 0, 0, ...u32be(bytes.length), ...bytes]));
  }

  /** Asks the box for a desktop of this size. Only when the server said it can (canResize). */
  askSize(width, height) {
    if (!this.canResize) return false;
    const w = Math.max(640, Math.min(4096, Math.round(width / 8) * 8));
    const h = Math.max(400, Math.min(2160, Math.round(height / 8) * 8));
    this.send(new Uint8Array([251, 0, ...u16be(w), ...u16be(h), 1, 0, ...u32be(this.screenId), ...u16be(0), ...u16be(0), ...u16be(w), ...u16be(h), ...u32be(0)]));
    return true;
  }
}
