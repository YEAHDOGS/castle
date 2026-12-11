// A terminal: what an xterm would show, worked out from the bytes the box's shell sends.
// Written for Castle so the app needs no outside library. It covers what a sign-in prompt,
// bash, less, nano, vim, htop and journalctl use: cursor movement, erasing, scrolling
// regions, the alternate screen, insert and delete, 16, 256 and 24-bit colours, bold,
// underline and the rest, line-drawing characters, and the replies a program asks for
// (cursor position, "what terminal are you"). Characters are one cell wide each.

const SCROLLBACK = 3000;

/** How a cell is drawn. Shared, never changed: a new pen is a new object. */
const PLAIN = Object.freeze({ fg: null, bg: null, bold: false, dim: false, italic: false, underline: false, inverse: false, strike: false, hidden: false });

// DEC special graphics, for boxes drawn with "ESC ( 0".
const LINE_DRAWING = {
  '`': '◆', a: '▒', f: '°', g: '±', j: '┘', k: '┐', l: '┌', m: '└', n: '┼', o: '⎺', p: '⎻', q: '─', r: '⎼', s: '⎽', t: '├', u: '┤', v: '┴', w: '┬', x: '│', y: '≤', z: '≥', '{': 'π', '|': '≠', '}': '£', '~': '·',
};

const blank = (style = PLAIN) => ({ ch: ' ', style });
const blankRow = (cols, style) => Array.from({ length: cols }, () => blank(style));

export class Terminal {
  /**
   * reply(text): what the terminal answers the program (sent back as typed).
   * ontitle(text): the window title a program set.
   */
  constructor(cols = 80, rows = 24, { reply = () => {}, ontitle = () => {} } = {}) {
    this.cols = cols;
    this.rows = rows;
    this.reply = reply;
    this.ontitle = ontitle;
    this.decoder = new TextDecoder('utf-8');
    this.scrollback = []; // rows scrolled off the top of the main screen, oldest first
    this.scrolledOff = 0; // how many have ever gone into it (so a view can add only the new ones)
    this.reset();
  }

  reset() {
    this.main = this.makeScreen();
    this.alt = this.makeScreen();
    this.screen = this.main;
    this.altOn = false;
    this.x = 0;
    this.y = 0;
    this.pen = PLAIN;
    this.wrapPending = false;
    this.top = 0;
    this.bottom = this.rows - 1;
    this.saved = null;
    this.charsets = ['B', 'B'];
    this.shift = 0;
    this.state = 'ground';
    this.params = '';
    this.osc = '';
    this.lastChar = ' ';
    this.modes = { appCursor: false, autowrap: true, cursorVisible: true, bracketedPaste: false, insert: false, appKeypad: false };
    this.dirty = new Set(Array.from({ length: this.rows }, (_, i) => i));
  }

  makeScreen() {
    return Array.from({ length: this.rows }, () => blankRow(this.cols));
  }

  /** Bytes from the box. */
  write(bytes) {
    const text = this.decoder.decode(bytes, { stream: true });
    for (const ch of text) this.feed(ch);
  }

  touch(y) {
    this.dirty.add(y);
  }

  touchAll() {
    for (let i = 0; i < this.rows; i++) this.dirty.add(i);
  }

  // ---- Reading the stream ----

  feed(ch) {
    const code = ch.codePointAt(0);
    switch (this.state) {
      case 'ground':
        if (code < 0x20 || code === 0x7f) this.control(code);
        else this.print(ch);
        return;
      case 'esc':
        this.escape(ch);
        return;
      case 'csi':
        if (code < 0x20) this.control(code);
        else if (code >= 0x40 && code <= 0x7e) {
          this.state = 'ground';
          this.csi(ch);
        } else if (this.params.length < 64) this.params += ch;
        return;
      case 'osc':
        if (code === 0x07) this.endOsc();
        else if (code === 0x1b) this.state = 'osc-esc';
        else if (this.osc.length < 512) this.osc += ch;
        return;
      case 'osc-esc':
        this.endOsc();
        if (ch !== '\\') this.feed(ch);
        return;
      case 'charset':
        this.charsets[this.charsetSlot] = ch;
        this.state = 'ground';
        return;
      case 'skip':
        this.state = 'ground';
        return;
    }
  }

  control(code) {
    switch (code) {
      case 0x08:
        if (this.x > 0) this.x--;
        this.wrapPending = false;
        break;
      case 0x09:
        this.x = Math.min(this.cols - 1, (Math.floor(this.x / 8) + 1) * 8);
        break;
      case 0x0a:
      case 0x0b:
      case 0x0c:
        this.index();
        break;
      case 0x0d:
        this.x = 0;
        this.wrapPending = false;
        break;
      case 0x0e:
        this.shift = 1;
        break;
      case 0x0f:
        this.shift = 0;
        break;
      case 0x1b:
        this.state = 'esc';
        break;
      case 0x18:
      case 0x1a:
        this.state = 'ground';
        break;
    }
  }

  escape(ch) {
    this.state = 'ground';
    switch (ch) {
      case '[':
        this.state = 'csi';
        this.params = '';
        break;
      case ']':
        this.state = 'osc';
        this.osc = '';
        break;
      case '(':
      case ')':
        this.state = 'charset';
        this.charsetSlot = ch === '(' ? 0 : 1;
        break;
      case '*':
      case '+':
      case '#':
      case '%':
        this.state = 'skip';
        break;
      case '7':
        this.saveCursor();
        break;
      case '8':
        this.restoreCursor();
        break;
      case 'D':
        this.index();
        break;
      case 'E':
        this.x = 0;
        this.index();
        break;
      case 'M':
        this.reverseIndex();
        break;
      case 'c':
        this.reset();
        break;
      case '=':
        this.modes.appKeypad = true;
        break;
      case '>':
        this.modes.appKeypad = false;
        break;
    }
  }

  endOsc() {
    this.state = 'ground';
    const [code, ...rest] = this.osc.split(';');
    if (code === '0' || code === '2') this.ontitle(rest.join(';'));
  }

  print(ch) {
    if (this.charsets[this.shift] === '0' && LINE_DRAWING[ch]) ch = LINE_DRAWING[ch];
    if (this.wrapPending && this.modes.autowrap) {
      this.x = 0;
      this.index();
    }
    this.wrapPending = false;
    const row = this.screen[this.y];
    if (this.modes.insert) {
      row.splice(this.x, 0, blank());
      row.length = this.cols;
    }
    row[this.x] = { ch, style: this.pen };
    this.lastChar = ch;
    this.touch(this.y);
    if (this.x === this.cols - 1) this.wrapPending = true;
    else this.x++;
  }

  // ---- Moving and scrolling ----

  index() {
    this.wrapPending = false;
    if (this.y === this.bottom) this.scrollUp(1);
    else if (this.y < this.rows - 1) this.y++;
  }

  reverseIndex() {
    this.wrapPending = false;
    if (this.y === this.top) this.scrollDown(1);
    else if (this.y > 0) this.y--;
  }

  blankStyle() {
    return this.pen.bg === null ? PLAIN : { ...PLAIN, bg: this.pen.bg };
  }

  scrollUp(n, top = this.top, bottom = this.bottom) {
    n = Math.min(n, bottom - top + 1);
    for (let i = 0; i < n; i++) {
      const [gone] = this.screen.splice(top, 1);
      this.screen.splice(bottom, 0, blankRow(this.cols, this.blankStyle()));
      if (top === 0 && !this.altOn) {
        this.scrollback.push(gone);
        this.scrolledOff++;
        if (this.scrollback.length > SCROLLBACK) this.scrollback.shift();
      }
    }
    for (let y = top; y <= bottom; y++) this.touch(y);
  }

  scrollDown(n, top = this.top, bottom = this.bottom) {
    n = Math.min(n, bottom - top + 1);
    for (let i = 0; i < n; i++) {
      this.screen.splice(bottom, 1);
      this.screen.splice(top, 0, blankRow(this.cols, this.blankStyle()));
    }
    for (let y = top; y <= bottom; y++) this.touch(y);
  }

  moveTo(x, y) {
    this.touch(this.y);
    this.x = Math.max(0, Math.min(this.cols - 1, x));
    this.y = Math.max(0, Math.min(this.rows - 1, y));
    this.wrapPending = false;
    this.touch(this.y);
  }

  saveCursor() {
    this.saved = { x: this.x, y: this.y, pen: this.pen, charsets: [...this.charsets], shift: this.shift };
  }

  restoreCursor() {
    const s = this.saved;
    if (!s) return this.moveTo(0, 0);
    this.pen = s.pen;
    this.charsets = [...s.charsets];
    this.shift = s.shift;
    this.moveTo(s.x, s.y);
  }

  erase(y, from, to) {
    const row = this.screen[y];
    const style = this.blankStyle();
    for (let x = Math.max(0, from); x < Math.min(this.cols, to); x++) row[x] = blank(style);
    this.touch(y);
  }

  setAlt(on, keepCursor) {
    if (on === this.altOn) return;
    if (on) {
      if (keepCursor) this.saveCursor();
      this.alt = this.makeScreen();
      this.screen = this.alt;
    } else {
      this.screen = this.main;
      if (keepCursor) this.restoreCursor();
    }
    this.altOn = on;
    this.touchAll();
  }

  // ---- CSI sequences ----

  csi(final) {
    let text = this.params;
    let lead = '';
    if (/^[?>=!]/.test(text)) {
      lead = text[0];
      text = text.slice(1);
    }
    // A CSI with an intermediate byte (0x20..0x2f) has no drawing action here.
    const last = text.charCodeAt(text.length - 1);
    if (last >= 0x20 && last <= 0x2f) return;
    const p = text.split(';').map((v) => parseInt(v.split(':')[0], 10) || 0);
    const n = (i = 0, d = 1) => p[i] || d;

    switch (final) {
      case '@': {
        const row = this.screen[this.y];
        row.splice(this.x, 0, ...blankRow(Math.min(n(), this.cols - this.x), this.blankStyle()));
        row.length = this.cols;
        this.touch(this.y);
        break;
      }
      case 'A':
        this.moveTo(this.x, Math.max(this.y - n(), this.y >= this.top ? this.top : 0));
        break;
      case 'B':
      case 'e':
        this.moveTo(this.x, Math.min(this.y + n(), this.y <= this.bottom ? this.bottom : this.rows - 1));
        break;
      case 'C':
      case 'a':
        this.moveTo(this.x + n(), this.y);
        break;
      case 'D':
        this.moveTo(this.x - n(), this.y);
        break;
      case 'E':
        this.moveTo(0, this.y + n());
        break;
      case 'F':
        this.moveTo(0, this.y - n());
        break;
      case 'G':
      case '`':
        this.moveTo(n() - 1, this.y);
        break;
      case 'H':
      case 'f':
        this.moveTo(n(1) - 1, n(0) - 1);
        break;
      case 'd':
        this.moveTo(this.x, n() - 1);
        break;
      case 'J': {
        const mode = p[0] || 0;
        if (mode === 0) {
          this.erase(this.y, this.x, this.cols);
          for (let y = this.y + 1; y < this.rows; y++) this.erase(y, 0, this.cols);
        } else if (mode === 1) {
          this.erase(this.y, 0, this.x + 1);
          for (let y = 0; y < this.y; y++) this.erase(y, 0, this.cols);
        } else if (mode === 2) {
          for (let y = 0; y < this.rows; y++) this.erase(y, 0, this.cols);
        } else if (mode === 3) {
          this.scrollback = [];
        }
        break;
      }
      case 'K': {
        const mode = p[0] || 0;
        if (mode === 0) this.erase(this.y, this.x, this.cols);
        else if (mode === 1) this.erase(this.y, 0, this.x + 1);
        else this.erase(this.y, 0, this.cols);
        break;
      }
      case 'L':
        if (this.y >= this.top && this.y <= this.bottom) this.scrollDown(n(), this.y, this.bottom);
        break;
      case 'M':
        if (this.y >= this.top && this.y <= this.bottom) this.scrollUp(n(), this.y, this.bottom);
        break;
      case 'P': {
        const row = this.screen[this.y];
        row.splice(this.x, Math.min(n(), this.cols - this.x));
        while (row.length < this.cols) row.push(blank(this.blankStyle()));
        this.touch(this.y);
        break;
      }
      case 'X':
        this.erase(this.y, this.x, this.x + n());
        break;
      case 'S':
        this.scrollUp(n());
        break;
      case 'T':
        if (!lead) this.scrollDown(n());
        break;
      case 'b':
        for (let i = 0; i < Math.min(n(), 1000); i++) this.print(this.lastChar);
        break;
      case 'r': {
        const top = n(0) - 1;
        const bottom = (p[1] || this.rows) - 1;
        if (top < bottom && bottom < this.rows) {
          this.top = top;
          this.bottom = bottom;
          this.moveTo(0, 0);
        }
        break;
      }
      case 's':
        if (!lead) this.saveCursor();
        break;
      case 'u':
        if (!lead) this.restoreCursor();
        break;
      case 'm':
        if (!lead) this.sgr(text === '' ? [0] : text.split(';').flatMap((v) => v.split(':')).map((v) => parseInt(v, 10) || 0));
        break;
      case 'h':
      case 'l':
        this.mode(lead, p, final === 'h');
        break;
      case 'n':
        if (p[0] === 6) this.reply(`\x1b[${this.y + 1};${this.x + 1}R`);
        else if (p[0] === 5) this.reply('\x1b[0n');
        break;
      case 'c':
        if (lead === '>') this.reply('\x1b[>0;276;0c');
        else if (!lead) this.reply('\x1b[?62;22c');
        break;
    }
  }

  mode(lead, params, on) {
    for (const m of params) {
      if (lead === '?') {
        if (m === 1) this.modes.appCursor = on;
        else if (m === 7) this.modes.autowrap = on;
        else if (m === 25) {
          this.modes.cursorVisible = on;
          this.touch(this.y);
        } else if (m === 47 || m === 1047) this.setAlt(on, false);
        else if (m === 1049) this.setAlt(on, true);
        else if (m === 2004) this.modes.bracketedPaste = on;
      } else if (!lead && m === 4) this.modes.insert = on;
    }
  }

  sgr(p) {
    let pen = { ...this.pen };
    for (let i = 0; i < p.length; i++) {
      const v = p[i];
      if (v === 0) pen = { ...PLAIN };
      else if (v === 1) pen.bold = true;
      else if (v === 2) pen.dim = true;
      else if (v === 3) pen.italic = true;
      else if (v === 4) pen.underline = true;
      else if (v === 7) pen.inverse = true;
      else if (v === 8) pen.hidden = true;
      else if (v === 9) pen.strike = true;
      else if (v === 21 || v === 22) pen.bold = pen.dim = false;
      else if (v === 23) pen.italic = false;
      else if (v === 24) pen.underline = false;
      else if (v === 27) pen.inverse = false;
      else if (v === 28) pen.hidden = false;
      else if (v === 29) pen.strike = false;
      else if (v >= 30 && v <= 37) pen.fg = v - 30;
      else if (v === 39) pen.fg = null;
      else if (v >= 40 && v <= 47) pen.bg = v - 40;
      else if (v === 49) pen.bg = null;
      else if (v >= 90 && v <= 97) pen.fg = v - 90 + 8;
      else if (v >= 100 && v <= 107) pen.bg = v - 100 + 8;
      else if (v === 38 || v === 48) {
        const key = v === 38 ? 'fg' : 'bg';
        if (p[i + 1] === 5) {
          pen[key] = p[i + 2] & 255;
          i += 2;
        } else if (p[i + 1] === 2) {
          pen[key] = `rgb(${p[i + 2] & 255},${p[i + 3] & 255},${p[i + 4] & 255})`;
          i += 4;
        }
      }
    }
    this.pen = Object.freeze(pen);
  }

  // ---- Size ----

  resize(cols, rows) {
    cols = Math.max(10, Math.min(500, cols));
    rows = Math.max(2, Math.min(300, rows));
    if (cols === this.cols && rows === this.rows) return false;
    const fit = (screen, isMain) => {
      for (const row of screen) {
        if (row.length > cols) row.length = cols;
        while (row.length < cols) row.push(blank());
      }
      while (screen.length > rows) {
        // Keep the cursor's line on screen: drop from the top, into the scrollback.
        if (this.y > 0 && screen === this.screen) {
          const gone = screen.shift();
          if (isMain) {
            this.scrollback.push(gone);
            this.scrolledOff++;
          }
          this.y--;
        } else screen.pop();
      }
      while (screen.length < rows) screen.push(blankRow(cols));
    };
    this.cols = cols;
    this.rows = rows;
    fit(this.main, true);
    fit(this.alt, false);
    this.top = 0;
    this.bottom = rows - 1;
    this.x = Math.min(this.x, cols - 1);
    this.y = Math.min(this.y, rows - 1);
    this.wrapPending = false;
    this.dirty = new Set(Array.from({ length: rows }, (_, i) => i));
    return true;
  }
}

// ---- Drawing rows as HTML ----

const ANSI = ['#1b1d23', '#e06c75', '#98c379', '#e5c07b', '#61afef', '#c678dd', '#56b6c2', '#d7dae0', '#5c6370', '#ff7a85', '#b5e890', '#ffd68a', '#7cc4ff', '#de9bff', '#7fd8e0', '#ffffff'];
const LEVELS = [0, 95, 135, 175, 215, 255];

/** A colour from the terminal's numbering (0-255) or an rgb() string, as CSS. */
export function colour(c) {
  if (c === null || c === undefined) return null;
  if (typeof c === 'string') return c;
  if (c < 16) return ANSI[c];
  if (c < 232) {
    const i = c - 16;
    return `rgb(${LEVELS[Math.floor(i / 36)]},${LEVELS[Math.floor(i / 6) % 6]},${LEVELS[i % 6]})`;
  }
  const g = 8 + (c - 232) * 10;
  return `rgb(${g},${g},${g})`;
}

const ESCAPES = { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' };
const escapeHtml = (text) => text.replace(/[&<>"]/g, (c) => ESCAPES[c]);

function styleOf(style, cursor) {
  let fg = style.fg;
  let bg = style.bg;
  if (style.bold && typeof fg === 'number' && fg < 8) fg += 8;
  let fgCss = colour(fg);
  let bgCss = colour(bg);
  if (style.inverse !== cursor) {
    [fgCss, bgCss] = [bgCss || 'var(--term-bg)', fgCss || 'var(--term-fg)'];
  }
  const css = [];
  if (fgCss) css.push(`color:${fgCss}`);
  if (bgCss) css.push(`background:${bgCss}`);
  if (style.bold) css.push('font-weight:700');
  if (style.dim) css.push('opacity:.6');
  if (style.italic) css.push('font-style:italic');
  const lines = [style.underline && 'underline', style.strike && 'line-through'].filter(Boolean);
  if (lines.length) css.push(`text-decoration:${lines.join(' ')}`);
  if (style.hidden) css.push('color:transparent');
  return css.join(';');
}

/** One row as HTML: runs of the same look in one span each. `cursorAt` marks the cursor's cell. */
export function rowHtml(row, cursorAt = -1) {
  let html = '';
  let run = '';
  let runStyle = null;
  let runCursor = false;
  const flush = () => {
    if (!run) return;
    const css = styleOf(runStyle, runCursor);
    html += css || runCursor ? `<span${runCursor ? ' class="term-cursor"' : ''}${css ? ` style="${css}"` : ''}>${escapeHtml(run)}</span>` : escapeHtml(run);
    run = '';
  };
  for (let x = 0; x < row.length; x++) {
    const cell = row[x];
    const isCursor = x === cursorAt;
    if (cell.style !== runStyle || isCursor !== runCursor) {
      flush();
      runStyle = cell.style;
      runCursor = isCursor;
    }
    run += cell.ch;
  }
  flush();
  return html;
}

/** The plain text of a row, trailing spaces dropped. */
export const rowText = (row) => row.map((c) => c.ch).join('').replace(/\s+$/, '');

// ---- Keys to bytes ----

const SPECIAL = {
  Enter: '\r',
  Backspace: '\x7f',
  Tab: '\t',
  Escape: '\x1b',
  Insert: '\x1b[2~',
  Delete: '\x1b[3~',
  PageUp: '\x1b[5~',
  PageDown: '\x1b[6~',
  F1: '\x1bOP',
  F2: '\x1bOQ',
  F3: '\x1bOR',
  F4: '\x1bOS',
  F5: '\x1b[15~',
  F6: '\x1b[17~',
  F7: '\x1b[18~',
  F8: '\x1b[19~',
  F9: '\x1b[20~',
  F10: '\x1b[21~',
  F11: '\x1b[23~',
  F12: '\x1b[24~',
};
const CURSOR = { ArrowUp: 'A', ArrowDown: 'B', ArrowRight: 'C', ArrowLeft: 'D', Home: 'H', End: 'F' };

/**
 * What a key press sends, or null when it is not the terminal's (let the page have it).
 * @param {{ key: string, ctrlKey?: boolean, altKey?: boolean, shiftKey?: boolean, metaKey?: boolean }} e
 * @param {{ appCursor: boolean }} modes
 */
export function keyBytes(e, modes) {
  const { key } = e;
  if (e.metaKey) return null;
  if (CURSOR[key]) {
    const mods = 1 + (e.shiftKey ? 1 : 0) + (e.altKey ? 2 : 0) + (e.ctrlKey ? 4 : 0);
    if (mods > 1) return `\x1b[1;${mods}${CURSOR[key]}`;
    return (modes.appCursor ? '\x1bO' : '\x1b[') + CURSOR[key];
  }
  if (key === 'Tab' && e.shiftKey) return '\x1b[Z';
  if (key === 'Backspace' && e.ctrlKey) return '\x08';
  if (SPECIAL[key]) return (e.altKey ? '\x1b' : '') + SPECIAL[key];
  if (key.length !== 1 && [...key].length !== 1) return null;
  let out = key;
  if (e.ctrlKey) {
    const c = key.toLowerCase();
    if (c >= 'a' && c <= 'z') out = String.fromCharCode(c.charCodeAt(0) - 96);
    else if (c === ' ' || c === '@' || c === '2') out = '\x00';
    else if (c === '[' || c === '3') out = '\x1b';
    else if (c === '\\' || c === '4') out = '\x1c';
    else if (c === ']' || c === '5') out = '\x1d';
    else if (c === '^' || c === '6') out = '\x1e';
    else if (c === '_' || c === '-' || c === '7') out = '\x1f';
    else if (c === '?' || c === '8') out = '\x7f';
    else return null;
  }
  return (e.altKey ? '\x1b' : '') + out;
}
