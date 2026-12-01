// A DEFLATE (RFC 1951) decoder for a zlib stream that arrives in pieces, as a VNC server
// sends it: one long stream per channel, flushed at the end of every piece (an empty
// stored block), so each piece decodes completely on its own while back-references can
// still reach into earlier pieces. That is all the screen viewer needs, and it is small
// enough to keep in-house (Castle adds no outside libraries). After Mark Adler's puff.c:
// simple and exact rather than fast; most of a screen arrives as JPEG anyway.

const LEN_BASE = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DIST_EXTRA = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const ORDER = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
const WINDOW = 32768;
const MASK = WINDOW - 1;

/** A canonical Huffman code from code lengths: how many codes of each length, and the symbols in order. */
function huffman(lengths) {
  const count = new Uint16Array(16);
  for (const len of lengths) count[len]++;
  count[0] = 0;
  const offs = new Uint16Array(16);
  for (let len = 1; len < 16; len++) offs[len] = offs[len - 1] + count[len - 1];
  const symbol = new Uint16Array(lengths.length);
  lengths.forEach((len, sym) => {
    if (len) symbol[offs[len]++] = sym;
  });
  return { count, symbol };
}

let FIXED = null;
function fixed() {
  if (!FIXED) {
    const lit = new Uint8Array(288);
    lit.fill(8, 0, 144);
    lit.fill(9, 144, 256);
    lit.fill(7, 256, 280);
    lit.fill(8, 280, 288);
    FIXED = { lit: huffman(lit), dist: huffman(new Uint8Array(30).fill(5)) };
  }
  return FIXED;
}

export class Inflater {
  constructor() {
    this.window = new Uint8Array(WINDOW);
    this.at = 0; // bytes ever written; the window holds the last 32 KB of them
    this.started = false; // the two-byte zlib header has been read
  }

  /**
   * Decodes one piece of the stream (it must end where the sender flushed).
   * @param {Uint8Array} input
   * @param {number} expected how many bytes it should give (a hint for the buffer)
   * @returns {Uint8Array}
   */
  push(input, expected = 0) {
    this.in = input;
    this.pos = 0;
    this.bitBuf = 0;
    this.bitCnt = 0;
    this.out = new Uint8Array(Math.max(expected, 1024));
    this.outLen = 0;
    if (!this.started) {
      if (input.length < 2) throw new Error('screen data: short zlib header');
      if ((input[0] & 0x0f) !== 8 || ((input[0] << 8) | input[1]) % 31 !== 0) throw new Error('screen data: not a zlib stream');
      this.pos = 2;
      this.started = true;
    }
    // A block needs at least 10 bits (3 of header, 7 of end); what is left after the
    // flush is padding.
    while ((this.in.length - this.pos) * 8 + this.bitCnt >= 10) {
      const last = this.bits(1);
      const type = this.bits(2);
      if (type === 0) this.stored();
      else if (type === 1) this.codes(fixed().lit, fixed().dist);
      else if (type === 2) this.dynamic();
      else throw new Error('screen data: bad block type');
      if (last) break;
    }
    return this.out.subarray(0, this.outLen);
  }

  bits(need) {
    let val = this.bitBuf;
    while (this.bitCnt < need) {
      if (this.pos >= this.in.length) throw new Error('screen data: ran out of input');
      val |= this.in[this.pos++] << this.bitCnt;
      this.bitCnt += 8;
    }
    this.bitBuf = val >>> need;
    this.bitCnt -= need;
    return val & ((1 << need) - 1);
  }

  emit(byte) {
    if (this.outLen === this.out.length) {
      const bigger = new Uint8Array(this.out.length * 2);
      bigger.set(this.out);
      this.out = bigger;
    }
    this.out[this.outLen++] = byte;
    this.window[this.at++ & MASK] = byte;
  }

  stored() {
    this.bitBuf = 0;
    this.bitCnt = 0;
    if (this.pos + 4 > this.in.length) throw new Error('screen data: ran out of input');
    const len = this.in[this.pos] | (this.in[this.pos + 1] << 8);
    const nlen = this.in[this.pos + 2] | (this.in[this.pos + 3] << 8);
    if (len !== (~nlen & 0xffff)) throw new Error('screen data: bad stored block');
    this.pos += 4;
    if (this.pos + len > this.in.length) throw new Error('screen data: ran out of input');
    for (let i = 0; i < len; i++) this.emit(this.in[this.pos + i]);
    this.pos += len;
  }

  decode(h) {
    let code = 0;
    let first = 0;
    let index = 0;
    for (let len = 1; len < 16; len++) {
      code |= this.bits(1);
      const count = h.count[len];
      if (code - count < first) return h.symbol[index + (code - first)];
      index += count;
      first += count;
      first <<= 1;
      code <<= 1;
    }
    throw new Error('screen data: bad code');
  }

  codes(lit, dist) {
    for (;;) {
      let sym = this.decode(lit);
      if (sym < 256) {
        this.emit(sym);
      } else if (sym === 256) {
        return;
      } else {
        sym -= 257;
        if (sym >= 29) throw new Error('screen data: bad length');
        const len = LEN_BASE[sym] + this.bits(LEN_EXTRA[sym]);
        const d = this.decode(dist);
        if (d >= 30) throw new Error('screen data: bad distance');
        const back = DIST_BASE[d] + this.bits(DIST_EXTRA[d]);
        if (back > this.at || back > WINDOW) throw new Error('screen data: distance too far back');
        for (let i = 0; i < len; i++) this.emit(this.window[(this.at - back) & MASK]);
      }
    }
  }

  dynamic() {
    const nlen = this.bits(5) + 257;
    const ndist = this.bits(5) + 1;
    const ncode = this.bits(4) + 4;
    const lengths = new Uint8Array(19);
    for (let i = 0; i < ncode; i++) lengths[ORDER[i]] = this.bits(3);
    const lencode = huffman(lengths);
    const all = new Uint8Array(nlen + ndist);
    for (let i = 0; i < nlen + ndist; ) {
      const sym = this.decode(lencode);
      if (sym < 16) {
        all[i++] = sym;
        continue;
      }
      let len = 0;
      let rep;
      if (sym === 16) {
        if (i === 0) throw new Error('screen data: repeat with nothing before');
        len = all[i - 1];
        rep = 3 + this.bits(2);
      } else if (sym === 17) rep = 3 + this.bits(3);
      else rep = 11 + this.bits(7);
      if (i + rep > nlen + ndist) throw new Error('screen data: too many lengths');
      while (rep--) all[i++] = len;
    }
    this.codes(huffman(all.subarray(0, nlen)), huffman(all.subarray(nlen)));
  }
}
