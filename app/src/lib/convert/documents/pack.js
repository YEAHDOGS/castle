// Zip and DEFLATE for the document formats (DOCX, ODT and PDF are made of them), from what
// Castle already has: lib/inflate.js reads, lib/zip.js writes. No library is added.

import { Inflater } from '../../inflate.js';
import { zip } from '../../zip.js';

const END_MARK = 0x06054b50;
const ENTRY_MARK = 0x02014b50;
const END_BYTES = 22;
const END_COMMENT_MOST = 0xffff;
const STORED = 0;
const DEFLATED = 8;
/** One part of a document larger than this is a trick, not a document. */
const PART_MOST_BYTES = 200 * 1024 * 1024;
const ADLER_MOD = 65521;
const BLOCK_BYTES = 0xffff;

export const strToU8 = (text) => new TextEncoder().encode(text);

/** A plain DEFLATE stream, opened. */
export function inflateSync(bytes, expected = 0) {
  const inflater = new Inflater();
  inflater.started = true; // no zlib header in front
  return inflater.push(bytes, expected).slice();
}

/** A zlib stream, opened. */
export function unzlibSync(bytes) {
  return new Inflater().push(bytes).slice();
}

/** Bytes as a zlib stream: pressed by the browser, or stored as they are where it cannot. */
export async function zlib(bytes) {
  if (typeof CompressionStream === 'function') {
    return new Uint8Array(await new Response(new Blob([bytes]).stream().pipeThrough(new CompressionStream('deflate'))).arrayBuffer());
  }
  return zlibStored(bytes);
}

export function zlibStored(bytes) {
  const blocks = Math.max(1, Math.ceil(bytes.length / BLOCK_BYTES));
  const out = new Uint8Array(2 + blocks * 5 + bytes.length + 4);
  out.set([0x78, 0x01]);
  let at = 2;
  for (let i = 0; i < blocks; i++) {
    const part = bytes.subarray(i * BLOCK_BYTES, (i + 1) * BLOCK_BYTES);
    const len = part.length;
    out.set([i === blocks - 1 ? 1 : 0, len & 255, len >> 8, ~len & 255, (~len >> 8) & 255], at);
    out.set(part, at + 5);
    at += 5 + len;
  }
  let a = 1;
  let b = 0;
  for (const byte of bytes) {
    a = (a + byte) % ADLER_MOD;
    b = (b + a) % ADLER_MOD;
  }
  out.set([b >> 8, b & 255, a >> 8, a & 255], at);
  return out;
}

/**
 * Files out of a zip: { name: bytes } for the names `filter` takes.
 * @param {Uint8Array} bytes
 * @param {{ filter?: (file: { name: string }) => boolean }} [options]
 */
export function unzipSync(bytes, { filter = () => true } = {}) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let end = bytes.length - END_BYTES;
  const first = Math.max(0, end - END_COMMENT_MOST);
  while (end >= first && view.getUint32(end, true) !== END_MARK) end--;
  if (end < first) throw new Error('not a zip');
  const out = {};
  let at = view.getUint32(end + 16, true);
  for (let left = view.getUint16(end + 10, true); left > 0; left--) {
    if (view.getUint32(at, true) !== ENTRY_MARK) throw new Error('damaged zip');
    const method = view.getUint16(at + 10, true);
    const packed = view.getUint32(at + 20, true);
    const size = view.getUint32(at + 24, true);
    const nameLength = view.getUint16(at + 28, true);
    const name = new TextDecoder().decode(bytes.subarray(at + 46, at + 46 + nameLength));
    if (filter({ name })) {
      if (size > PART_MOST_BYTES) throw new Error('too large');
      const local = view.getUint32(at + 42, true);
      const from = local + 30 + view.getUint16(local + 26, true) + view.getUint16(local + 28, true);
      const data = bytes.subarray(from, from + packed);
      if (method !== STORED && method !== DEFLATED) throw new Error('unknown packing');
      out[name] = method === STORED ? data.slice() : inflateSync(data, size);
      if (out[name].length !== size) throw new Error('damaged zip');
    }
    at += 46 + nameLength + view.getUint16(at + 30, true) + view.getUint16(at + 32, true);
  }
  return out;
}

/** { name: bytes } as a zip, in that order (an ODT's first file has to be first). */
export const zipSync = (files) => zip(Object.entries(files).map(([name, data]) => ({ name, data })));
