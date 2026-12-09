// A small QR code encoder, written here so Castle needs no library for it.
//
// What it does: byte mode (any text, as UTF-8), error correction level M, versions 1 to 10
// (up to 213 bytes: an invite link is about 60, and the longest address Castle makes fits
// with room to spare). What it leaves out on purpose: the numeric, alphanumeric and kanji
// modes, the other correction levels and the larger versions. ISO/IEC 18004 is the standard.
//
//   qrMatrix('https://castle.dogs.red/home/invite?k=…')  -> { version, size, mask, modules }
//   qrSvg(text)                                      -> an <svg> as a string
//
// `modules[y][x]` is true for a dark square. Tested against known vectors (qr.test.js).

const MAX_VERSION = 10;
const FORMAT_M = 0; // the two bits that say "level M" in the format information
const PAD = [0xec, 0x11];
const QUIET = 4; // light squares the standard asks for around the symbol

// Level M, per version: error-correction codewords per block, then the blocks as
// [how many, data codewords each].
const BLOCKS = [
  null,
  [10, [1, 16]],
  [16, [1, 28]],
  [26, [1, 44]],
  [18, [2, 32]],
  [24, [2, 43]],
  [16, [4, 27]],
  [18, [4, 31]],
  [22, [2, 38], [2, 39]],
  [22, [3, 36], [2, 37]],
  [26, [4, 43], [1, 44]],
];
// Where the alignment patterns' centres sit, per version.
const ALIGN = [null, [], [6, 18], [6, 22], [6, 26], [6, 30], [6, 34], [6, 22, 38], [6, 24, 42], [6, 26, 46], [6, 28, 50]];

const MASKS = [
  (x, y) => (x + y) % 2 === 0,
  (x, y) => y % 2 === 0,
  (x) => x % 3 === 0,
  (x, y) => (x + y) % 3 === 0,
  (x, y) => (Math.floor(x / 3) + Math.floor(y / 2)) % 2 === 0,
  (x, y) => ((x * y) % 2) + ((x * y) % 3) === 0,
  (x, y) => (((x * y) % 2) + ((x * y) % 3)) % 2 === 0,
  (x, y) => (((x + y) % 2) + ((x * y) % 3)) % 2 === 0,
];

// ---- arithmetic in GF(256), the field Reed-Solomon works in (x^8 + x^4 + x^3 + x^2 + 1) ----

const EXP = new Uint8Array(510);
const LOG = new Uint8Array(256);
for (let i = 0, v = 1; i < 255; i++) {
  EXP[i] = v;
  EXP[i + 255] = v;
  LOG[v] = i;
  v <<= 1;
  if (v & 0x100) v ^= 0x11d;
}
const mul = (a, b) => (a && b ? EXP[LOG[a] + LOG[b]] : 0);

/** The generator polynomial for `count` correction codewords, highest power first, without its leading 1. */
function generator(count) {
  let poly = [1];
  for (let i = 0; i < count; i++) {
    const next = new Array(poly.length + 1).fill(0);
    for (let j = 0; j < poly.length; j++) {
      next[j] ^= poly[j];
      next[j + 1] ^= mul(poly[j], EXP[i]);
    }
    poly = next;
  }
  return poly.slice(1);
}

/** The Reed-Solomon correction codewords for one block of data. */
export function correction(data, count) {
  const gen = generator(count);
  const rest = new Array(count).fill(0);
  for (const byte of data) {
    const factor = byte ^ rest.shift();
    rest.push(0);
    for (let i = 0; i < count; i++) rest[i] ^= mul(gen[i], factor);
  }
  return rest;
}

// ---- the data: text to codewords ----

const dataCodewords = (version) => BLOCKS[version].slice(1).reduce((sum, [n, size]) => sum + n * size, 0);
const countBits = (version) => (version < 10 ? 8 : 16);

/** How many bytes of text a version holds. */
export const capacity = (version) => Math.floor((dataCodewords(version) * 8 - 4 - countBits(version)) / 8);

/** The longest text, in UTF-8 bytes, this encoder takes. */
export const QR_MAX_BYTES = capacity(MAX_VERSION);

function versionFor(length) {
  for (let v = 1; v <= MAX_VERSION; v++) if (length <= capacity(v)) return v;
  throw new Error('That is too long for a QR code');
}

/** The data codewords for `bytes` at `version`: mode, length, the bytes, then padding. */
export function dataFor(bytes, version) {
  const total = dataCodewords(version);
  const bits = [];
  const push = (value, width) => {
    for (let i = width - 1; i >= 0; i--) bits.push((value >>> i) & 1);
  };
  push(0b0100, 4); // byte mode
  push(bytes.length, countBits(version));
  for (const b of bytes) push(b, 8);
  push(0, Math.min(4, total * 8 - bits.length)); // the terminator, as much of it as fits
  while (bits.length % 8) bits.push(0);
  const out = [];
  for (let i = 0; i < bits.length; i += 8) out.push(bits.slice(i, i + 8).reduce((v, bit) => (v << 1) | bit, 0));
  for (let i = 0; out.length < total; i++) out.push(PAD[i % 2]);
  return out;
}

/** Splits the data into its blocks, adds each block's correction, and interleaves them. */
export function codewordsFor(data, version) {
  const [ecCount, ...groups] = BLOCKS[version];
  const blocks = [];
  let at = 0;
  for (const [n, size] of groups) {
    for (let i = 0; i < n; i++) {
      const block = data.slice(at, at + size);
      at += size;
      blocks.push({ data: block, ec: correction(block, ecCount) });
    }
  }
  const out = [];
  const longest = Math.max(...blocks.map((b) => b.data.length));
  for (let i = 0; i < longest; i++) for (const b of blocks) if (i < b.data.length) out.push(b.data[i]);
  for (let i = 0; i < ecCount; i++) for (const b of blocks) out.push(b.ec[i]);
  return out;
}

// ---- the symbol: squares on a grid ----

/** The 15 format bits for a mask at level M (BCH 15,5, then the standard's XOR). */
export function formatBits(mask) {
  const data = (FORMAT_M << 3) | mask;
  let rem = data;
  for (let i = 0; i < 10; i++) rem = (rem << 1) ^ ((rem >>> 9) * 0x537);
  return ((data << 10) | rem) ^ 0x5412;
}

/** The 18 version bits (BCH 18,6), carried by versions 7 and up. */
export function versionBits(version) {
  let rem = version;
  for (let i = 0; i < 12; i++) rem = (rem << 1) ^ ((rem >>> 11) * 0x1f25);
  return (version << 12) | rem;
}

function blank(version) {
  const size = version * 4 + 17;
  const modules = Array.from({ length: size }, () => new Array(size).fill(false));
  const fixed = Array.from({ length: size }, () => new Array(size).fill(false));
  const set = (x, y, dark) => {
    modules[y][x] = dark;
    fixed[y][x] = true;
  };

  // Timing: the dotted row and column between the finders.
  for (let i = 0; i < size; i++) {
    set(6, i, i % 2 === 0);
    set(i, 6, i % 2 === 0);
  }
  // The three finders, each with its light border.
  for (const [cx, cy] of [[3, 3], [size - 4, 3], [3, size - 4]]) {
    for (let dy = -4; dy <= 4; dy++) {
      for (let dx = -4; dx <= 4; dx++) {
        const x = cx + dx;
        const y = cy + dy;
        if (x < 0 || y < 0 || x >= size || y >= size) continue;
        const ring = Math.max(Math.abs(dx), Math.abs(dy));
        set(x, y, ring !== 2 && ring !== 4);
      }
    }
  }
  // Alignment patterns, everywhere but on a finder.
  const centres = ALIGN[version];
  const last = centres.length - 1;
  centres.forEach((cy, i) => {
    centres.forEach((cx, j) => {
      if ((i === 0 && j === 0) || (i === 0 && j === last) || (i === last && j === 0)) return;
      for (let dy = -2; dy <= 2; dy++) for (let dx = -2; dx <= 2; dx++) set(cx + dx, cy + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1);
    });
  });
  // The version, twice, from version 7.
  if (version >= 7) {
    const bits = versionBits(version);
    for (let i = 0; i < 18; i++) {
      const dark = ((bits >>> i) & 1) === 1;
      const a = size - 11 + (i % 3);
      const b = Math.floor(i / 3);
      set(a, b, dark);
      set(b, a, dark);
    }
  }
  return { size, modules, fixed, set };
}

/** Writes the format bits (twice) and the one square that is always dark. */
function drawFormat(grid, mask) {
  const { size, set } = grid;
  const bits = formatBits(mask);
  const bit = (i) => ((bits >>> i) & 1) === 1;
  for (let i = 0; i <= 5; i++) set(8, i, bit(i));
  set(8, 7, bit(6));
  set(8, 8, bit(7));
  set(7, 8, bit(8));
  for (let i = 9; i < 15; i++) set(14 - i, 8, bit(i));
  for (let i = 0; i < 8; i++) set(size - 1 - i, 8, bit(i));
  for (let i = 8; i < 15; i++) set(8, size - 15 + i, bit(i));
  set(8, size - 8, true);
}

/** Lays the codewords down in the standard's zigzag, two columns at a time from the right. */
function drawData(grid, codewords) {
  const { size, modules, fixed } = grid;
  let i = 0;
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5; // the timing column is skipped
    for (let step = 0; step < size; step++) {
      for (let j = 0; j < 2; j++) {
        const x = right - j;
        const upward = ((right + 1) & 2) === 0;
        const y = upward ? size - 1 - step : step;
        if (fixed[y][x]) continue;
        if (i < codewords.length * 8) modules[y][x] = ((codewords[i >>> 3] >>> (7 - (i & 7))) & 1) === 1;
        i++;
      }
    }
  }
}

function applyMask(grid, mask) {
  const { size, modules, fixed } = grid;
  const flips = MASKS[mask];
  for (let y = 0; y < size; y++) for (let x = 0; x < size; x++) if (!fixed[y][x] && flips(x, y)) modules[y][x] = !modules[y][x];
}

const FINDER_LIKE = [
  [true, false, true, true, true, false, true, false, false, false, false],
  [false, false, false, false, true, false, true, true, true, false, true],
];

/** How hard a symbol is to read, by the standard's four rules. The mask with the least wins. */
export function penalty(modules) {
  const size = modules.length;
  let points = 0;
  // 1: five or more of one colour in a line.
  for (let a = 0; a < size; a++) {
    for (const at of [(b) => modules[a][b], (b) => modules[b][a]]) {
      let run = 1;
      for (let b = 1; b <= size; b++) {
        if (b < size && at(b) === at(b - 1)) {
          run++;
        } else {
          if (run >= 5) points += run - 2;
          run = 1;
        }
      }
    }
  }
  // 2: two-by-two blocks of one colour.
  for (let y = 0; y < size - 1; y++) {
    for (let x = 0; x < size - 1; x++) {
      const c = modules[y][x];
      if (c === modules[y][x + 1] && c === modules[y + 1][x] && c === modules[y + 1][x + 1]) points += 3;
    }
  }
  // 3: anything that looks like a finder with light beside it.
  for (let a = 0; a < size; a++) {
    for (let b = 0; b + 11 <= size; b++) {
      for (const shape of FINDER_LIKE) {
        if (shape.every((dark, k) => modules[a][b + k] === dark)) points += 40;
        if (shape.every((dark, k) => modules[b + k][a] === dark)) points += 40;
      }
    }
  }
  // 4: far from half dark.
  let dark = 0;
  for (const row of modules) for (const m of row) if (m) dark++;
  points += Math.floor(Math.abs((dark * 100) / (size * size) - 50) / 5) * 10;
  return points;
}

/**
 * The QR code for `text`.
 * @param {string} text
 * @param {{ mask?: number, version?: number }} [options] force a mask (0 to 7) or a larger version; both are picked by themselves otherwise
 * @returns {{ version: number, size: number, mask: number, modules: boolean[][] }}
 */
export function qrMatrix(text, options = {}) {
  const bytes = [...new TextEncoder().encode(String(text))];
  const version = Math.max(versionFor(bytes.length), options.version || 1);
  if (version > MAX_VERSION) throw new Error('That is too long for a QR code');
  const codewords = codewordsFor(dataFor(bytes, version), version);

  const build = (mask) => {
    const grid = blank(version);
    drawFormat(grid, mask);
    drawData(grid, codewords);
    applyMask(grid, mask);
    return grid;
  };
  let mask = options.mask;
  let grid = null;
  if (mask == null) {
    let least = Infinity;
    for (let m = 0; m < MASKS.length; m++) {
      const tried = build(m);
      const points = penalty(tried.modules);
      if (points < least) {
        least = points;
        mask = m;
        grid = tried;
      }
    }
  } else {
    grid = build(mask);
  }
  return { version, size: grid.size, mask, modules: grid.modules };
}

/** The dark squares as one SVG path, each row's runs joined, `margin` squares in from the edge. */
export function qrPath(modules, margin = QUIET) {
  let d = '';
  modules.forEach((row, y) => {
    for (let x = 0; x < row.length; x++) {
      if (!row[x]) continue;
      let end = x;
      while (end + 1 < row.length && row[end + 1]) end++;
      const width = end - x + 1;
      d += `M${x + margin} ${y + margin}h${width}v1h-${width}z`;
      x = end;
    }
  });
  return d;
}

/**
 * The QR code for `text` as an SVG, dark on light: a code is read by contrast, so it keeps
 * its own colours whatever the theme around it.
 * @param {string} text
 * @param {{ margin?: number, dark?: string, light?: string, title?: string }} [options]
 */
export function qrSvg(text, { margin = QUIET, dark = '#000', light = '#fff', title = '' } = {}) {
  const { size, modules } = qrMatrix(text);
  const side = size + margin * 2;
  const safe = (s) => String(s).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);
  return (
    `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${side} ${side}" shape-rendering="crispEdges" role="img"${title ? ` aria-label="${safe(title)}"` : ''}>` +
    `<rect width="${side}" height="${side}" fill="${safe(light)}"/><path fill="${safe(dark)}" d="${qrPath(modules, margin)}"/></svg>`
  );
}
