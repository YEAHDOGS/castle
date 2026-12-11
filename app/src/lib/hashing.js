// SHA-256, MD5 and CRC32 worked out a piece at a time, for backups sent from a browser
// (lib/backup.js), in a worker when the page has them (hashOffThread, lib/hash-worker.js). The browser's own crypto.subtle only hashes a whole buffer at once, which a
// 4 GB file is not; these take a file a slice at a time. The same three as the box's
// castled/src/sums.rs, checked against the same published values (hashing.test.js).

const K256 = new Uint32Array([
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
]);

const MD5_S = [7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21];
const MD5_K = new Uint32Array(64).map((_, i) => Math.floor(Math.abs(Math.sin(i + 1)) * 2 ** 32));

const CRC_TABLE = new Uint32Array(256).map((_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});

const hex = (bytes) => Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');

/** Feeds 64-byte blocks to `compress`, keeping the remainder between calls. */
class Blocks {
  constructor(compress) {
    this.compress = compress;
    this.buf = new Uint8Array(64);
    this.filled = 0;
    this.length = 0; // bytes, as a Number: exact up to 2^53
  }
  update(bytes) {
    this.length += bytes.length;
    let i = 0;
    if (this.filled) {
      const take = Math.min(64 - this.filled, bytes.length);
      this.buf.set(bytes.subarray(0, take), this.filled);
      this.filled += take;
      i = take;
      if (this.filled < 64) return;
      this.compress(this.buf, 0);
      this.filled = 0;
    }
    for (; i + 64 <= bytes.length; i += 64) this.compress(bytes, i);
    this.buf.set(bytes.subarray(i), 0);
    this.filled = bytes.length - i;
  }
  /** The padding both hashes use: 0x80, zeros, and the length in bits (little or big end). */
  pad(littleEnd) {
    const bits = this.length * 8;
    const tail = new Uint8Array(((this.filled < 56 ? 56 : 120) - this.filled) + 8);
    tail[0] = 0x80;
    const view = new DataView(tail.buffer);
    const lo = bits >>> 0;
    const hi = Math.floor(bits / 2 ** 32) >>> 0;
    if (littleEnd) {
      view.setUint32(tail.length - 8, lo, true);
      view.setUint32(tail.length - 4, hi, true);
    } else {
      view.setUint32(tail.length - 8, hi, false);
      view.setUint32(tail.length - 4, lo, false);
    }
    const length = this.length;
    this.update(tail);
    this.length = length;
  }
}

export class Sha256 {
  constructor() {
    this.h = new Uint32Array([0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19]);
    this.w = new Uint32Array(64);
    this.blocks = new Blocks((b, o) => this.compress(b, o));
  }
  compress(b, o) {
    const w = this.w;
    for (let i = 0; i < 16; i++) w[i] = (b[o + i * 4] << 24) | (b[o + i * 4 + 1] << 16) | (b[o + i * 4 + 2] << 8) | b[o + i * 4 + 3];
    for (let i = 16; i < 64; i++) {
      const a = w[i - 15], c = w[i - 2];
      const s0 = ((a >>> 7) | (a << 25)) ^ ((a >>> 18) | (a << 14)) ^ (a >>> 3);
      const s1 = ((c >>> 17) | (c << 15)) ^ ((c >>> 19) | (c << 13)) ^ (c >>> 10);
      w[i] = (w[i - 16] + s0 + w[i - 7] + s1) | 0;
    }
    let [a, bb, c, d, e, f, g, h] = this.h;
    for (let i = 0; i < 64; i++) {
      const S1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
      const t1 = (h + S1 + ((e & f) ^ (~e & g)) + K256[i] + w[i]) | 0;
      const S0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
      const t2 = (S0 + ((a & bb) ^ (a & c) ^ (bb & c))) | 0;
      h = g; g = f; f = e; e = (d + t1) | 0; d = c; c = bb; bb = a; a = (t1 + t2) | 0;
    }
    const s = this.h;
    s[0] += a; s[1] += bb; s[2] += c; s[3] += d; s[4] += e; s[5] += f; s[6] += g; s[7] += h;
  }
  update(bytes) {
    this.blocks.update(bytes);
  }
  hex() {
    this.blocks.pad(false);
    const out = new Uint8Array(32);
    const view = new DataView(out.buffer);
    this.h.forEach((v, i) => view.setUint32(i * 4, v, false));
    return hex(out);
  }
}

export class Md5 {
  constructor() {
    this.h = new Uint32Array([0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476]);
    this.m = new Uint32Array(16);
    this.blocks = new Blocks((b, o) => this.compress(b, o));
  }
  compress(b, o) {
    const m = this.m;
    for (let i = 0; i < 16; i++) m[i] = b[o + i * 4] | (b[o + i * 4 + 1] << 8) | (b[o + i * 4 + 2] << 16) | (b[o + i * 4 + 3] << 24);
    let [a, bb, c, d] = this.h;
    for (let i = 0; i < 64; i++) {
      let f, g;
      if (i < 16) { f = (bb & c) | (~bb & d); g = i; }
      else if (i < 32) { f = (d & bb) | (~d & c); g = (5 * i + 1) % 16; }
      else if (i < 48) { f = bb ^ c ^ d; g = (3 * i + 5) % 16; }
      else { f = c ^ (bb | ~d); g = (7 * i) % 16; }
      const t = (f + a + MD5_K[i] + m[g]) | 0;
      a = d; d = c; c = bb;
      bb = (bb + ((t << MD5_S[i]) | (t >>> (32 - MD5_S[i])))) | 0;
    }
    const s = this.h;
    s[0] += a; s[1] += bb; s[2] += c; s[3] += d;
  }
  update(bytes) {
    this.blocks.update(bytes);
  }
  hex() {
    this.blocks.pad(true);
    const out = new Uint8Array(16);
    const view = new DataView(out.buffer);
    this.h.forEach((v, i) => view.setUint32(i * 4, v, true));
    return hex(out);
  }
}

export class Crc32 {
  constructor() {
    this.c = 0xffffffff;
  }
  update(bytes) {
    let c = this.c;
    for (let i = 0; i < bytes.length; i++) c = CRC_TABLE[(c ^ bytes[i]) & 0xff] ^ (c >>> 8);
    this.c = c >>> 0;
  }
  hex() {
    return ((this.c ^ 0xffffffff) >>> 0).toString(16).padStart(8, '0');
  }
}

/** All three, in one pass: { size, sha256, md5, crc32 }. */
export class Hasher {
  constructor() {
    this.size = 0;
    this.sha = new Sha256();
    this.md5 = new Md5();
    this.crc = new Crc32();
  }
  update(bytes) {
    this.size += bytes.length;
    this.sha.update(bytes);
    this.md5.update(bytes);
    this.crc.update(bytes);
  }
  finish() {
    return { size: this.size, sha256: this.sha.hex(), md5: this.md5.hex(), crc32: this.crc.hex() };
  }
}

/** Reads a File (or Blob) a slice at a time. `onBytes(n)` hears each slice; `stopped()` ends it early. */
export async function hashBlob(blob, { slice = 8 * 1024 * 1024, onBytes = () => {}, stopped = () => false } = {}) {
  const h = new Hasher();
  for (let at = 0; at < blob.size; at += slice) {
    if (stopped()) throw Object.assign(new Error('stopped'), { stopped: true });
    const bytes = new Uint8Array(await blob.slice(at, Math.min(blob.size, at + slice)).arrayBuffer());
    h.update(bytes);
    onBytes(bytes.length);
  }
  return h.finish();
}

/**
 * hashBlob, in a worker where the page has workers (lib/hash-worker.js), so a big file does
 * not hold up the page; on the page itself otherwise (tests, an old browser). `stopped()` is
 * asked as the slices go by and ends the worker.
 */
export async function hashOffThread(blob, { slice = 8 * 1024 * 1024, onBytes = () => {}, stopped = () => false } = {}) {
  let worker = null;
  try {
    if (typeof Worker !== 'undefined') worker = new Worker(new URL('./hash-worker.js', import.meta.url), { type: 'module' });
  } catch {
    worker = null;
  }
  if (!worker) return hashBlob(blob, { slice, onBytes, stopped });
  try {
    return await new Promise((resolve, reject) => {
      let heard = false;
      worker.onmessage = (e) => {
        heard = true;
        const m = e.data || {};
        if (m.bytes) {
          onBytes(m.bytes);
          if (stopped()) reject(Object.assign(new Error('stopped'), { stopped: true }));
        } else if (m.done) resolve(m.done);
        else if (m.error) reject(new Error(m.error));
      };
      // A worker that never started (a page whose rules forbid them): hashed on the page.
      worker.onerror = (e) => (heard ? reject(new Error(e?.message || 'the file could not be hashed')) : resolve(hashBlob(blob, { slice, onBytes, stopped })));
      worker.postMessage({ file: blob, slice });
    });
  } finally {
    worker.terminate();
  }
}
