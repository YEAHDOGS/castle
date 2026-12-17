// Sound into MP3 or OGG on this device: LAME and Ogg Vorbis as WebAssembly, from the
// wasm-media-encoders package. Each is its own file, fetched the first time it is needed.

import mp3Url from 'wasm-media-encoders/wasm/mp3?url';
import oggUrl from 'wasm-media-encoders/wasm/ogg?url';
import { encoderFor } from './encode-rules.js';
import { wasmBytes, withWorker } from './off-page.js';

const WASM = { mp3: mp3Url, ogg: oggUrl };
/** How much sound is handed over at a time, in samples: about five seconds. */
const PART = 262_144;

/**
 * @param {AudioBuffer} buffer one or two channels, at a rate the format has (encode-rules.js)
 * @param {'mp3'|'ogg'} to
 * @param {(fraction: number) => void} [onProgress]
 * @param {AbortSignal} [signal]
 * @returns {Promise<Blob>}
 */
export async function encodeSound(buffer, to, onProgress = () => {}, signal) {
  const wasm = await wasmBytes(WASM[to]);
  const { mime, settings } = encoderFor(to, buffer.numberOfChannels, buffer.sampleRate);
  const worker = new Worker(new URL('./encode-worker.js', import.meta.url), { type: 'module' });
  return withWorker(worker, signal, async (ask) => {
    await ask({ mime, wasm, settings }, [wasm]);
    const parts = [];
    for (let at = 0; at < buffer.length; at += PART) {
      // Copied part by part: the whole sound twice over is more than a phone has.
      const planes = Array.from({ length: buffer.numberOfChannels }, (_, c) => buffer.getChannelData(c).slice(at, at + PART));
      parts.push((await ask({ planes }, planes.map((p) => p.buffer))).bytes);
      onProgress(Math.min(1, (at + PART) / buffer.length));
    }
    parts.push((await ask({ end: true })).bytes);
    return new Blob(parts, { type: mime });
  });
}
