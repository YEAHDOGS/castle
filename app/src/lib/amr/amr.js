/**
 * amr.js
 * AMR files for the browser: a File in, an AudioBuffer out, and back again.
 * The codec (amr.wasm, 320 KB) is fetched the first time an AMR file turns
 * up, never before. amrCodec.js does the work; this is the page's side of it.
 */
import wasmUrl from "./amr.wasm?url";
import { AMR_HEAD_BYTES, AMR_RATE, amrFormat, decodeAmr, encodeAmr } from "./amrCodec.js";

export { AMR_RATE };
export const AMR_MIME = "audio/amr";

let codecModule = null; // Promise<WebAssembly.Module>: compiled once, a fresh instance per file

function namedError(name, message, cause) {
  const err = new Error(message, cause ? { cause } : undefined);
  err.name = name;
  return err;
}

function loadCodec() {
  if (typeof WebAssembly === "undefined") {
    return Promise.reject(namedError("AmrNeedsWebAssembly", "This browser is too old to work with AMR audio."));
  }
  if (codecModule) return codecModule;
  codecModule = fetch(wasmUrl)
    .then((response) => {
      if (!response.ok) throw new Error(`HTTP ${response.status}`);
      return response.arrayBuffer();
    })
    .then((bytes) => WebAssembly.compile(bytes))
    .catch((err) => {
      codecModule = null; // offline for a moment: the next file may try again
      throw namedError("AmrCodecDidNotLoad", "The AMR codec could not be downloaded. Check the connection and try again.", err);
    });
  return codecModule;
}

/**
 * True when the file is AMR inside, whatever it is called.
 * @param {File|Blob} file
 */
export async function isAmrFile(file) {
  if (!file || typeof file.slice !== "function") return false;
  const head = new Uint8Array(await file.slice(0, AMR_HEAD_BYTES).arrayBuffer());
  try {
    return !!amrFormat(head);
  } catch {
    return true; // multichannel AMR: still AMR, and decoding it says why it can't be opened
  }
}

/**
 * Decodes an AMR file at its own sample rate (8 kHz, or 16 kHz for wideband).
 * @param {File|Blob} file
 * @param {(fraction:number)=>void} [onProgress]
 * @returns {Promise<AudioBuffer>} mono
 */
export async function decodeAmrFile(file, onProgress) {
  const [wasmModule, bytes] = await Promise.all([loadCodec(), file.arrayBuffer()]);
  const { samples, sampleRate } = await decodeAmr(wasmModule, new Uint8Array(bytes), onProgress);
  let buffer;
  try {
    buffer = new AudioBuffer({ length: samples.length, sampleRate, numberOfChannels: 1 });
  } catch (err) {
    // Safari before 14.1 has no audio below 22 kHz at all
    throw namedError("AmrRateNotSupported", `This browser can't work with ${sampleRate / 1000} kHz audio, which AMR needs.`, err);
  }
  buffer.getChannelData(0).set(samples);
  return buffer;
}

/**
 * Writes mono 8 kHz audio as an .amr file (narrowband, 12.2 kbps).
 * @param {Float32Array} samples  mono, at AMR_RATE
 * @param {(fraction:number)=>void} [onProgress]
 * @returns {Promise<Blob>}
 */
export async function encodeAmrBlob(samples, onProgress) {
  const file = await encodeAmr(await loadCodec(), samples, onProgress);
  return new Blob([file], { type: AMR_MIME });
}
