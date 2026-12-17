// HEIC and HEIF photos, where the browser cannot read them itself (all but Safari): libheif
// as WebAssembly, from the libheif-js package. Fetched only when such a photo is converted.

import wasmUrl from 'libheif-js/libheif-wasm/libheif.wasm?url';
import { wasmBytes, withWorker } from './off-page.js';

/**
 * The photo in the file (the main one, when there are several), turned the right way up.
 * @param {Blob} blob
 * @param {AbortSignal} [signal]
 * @returns {Promise<ImageBitmap>}
 */
export async function readHeic(blob, signal) {
  const [wasm, file] = await Promise.all([wasmBytes(wasmUrl), blob.arrayBuffer()]);
  const worker = new Worker(new URL('./heic-worker.js', import.meta.url), { type: 'module' });
  return withWorker(worker, signal, async (ask) => (await ask({ wasm, file }, [wasm, file])).picture);
}
