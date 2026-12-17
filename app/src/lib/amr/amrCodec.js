/**
 * amrCodec.js
 * AMR speech audio, the format of old phones' voice recordings and picture
 * messages, as plain sample arrays. Decodes narrowband (.amr, 8 kHz) and
 * wideband (.awb, 16 kHz); encodes narrowband.
 *
 * Only Safari reads AMR by itself, so the codec is opencore-amr compiled to
 * WebAssembly (amr.wasm, built by scripts/amr). This file is the file format
 * around it: a magic line, then one 20 ms frame after another, each led by a
 * byte that says which bitrate the frame was packed at.
 *
 * Nothing here touches the page, so it runs in Node as well (see
 * scripts/amr/README.md for the checks against ffmpeg).
 */

/** The only sample rate narrowband AMR exists at, and it is always mono. */
export const AMR_RATE = 8000;
/** Enough of a file's start to tell whether it is AMR and at what bitrate. */
export const AMR_HEAD_BYTES = 16;

// frameBytes: a whole frame's size, header byte included, by the frame type in
// that header (0 = a type the format never uses). kbps: the bitrate each
// speech type is known by. Types 8 (narrowband) and 9 (wideband) are the short
// "comfort noise" frames recorders write during silence.
const NARROWBAND = {
  codec: "AMR",
  magic: "#!AMR\n",
  sampleRate: AMR_RATE,
  frameSamples: 160,
  frameBytes: [13, 14, 16, 18, 20, 21, 27, 32, 6, 0, 0, 0, 0, 0, 0, 1],
  kbps: [4.75, 5.15, 5.9, 6.7, 7.4, 7.95, 10.2, 12.2],
  init: "Decoder_Interface_init",
  decode: "Decoder_Interface_Decode",
};
const WIDEBAND = {
  codec: "AMR-WB",
  magic: "#!AMR-WB\n",
  sampleRate: 16000,
  frameSamples: 320,
  frameBytes: [18, 24, 33, 37, 41, 47, 51, 59, 61, 6, 0, 0, 0, 0, 1, 1],
  kbps: [6.6, 8.85, 12.65, 14.25, 15.85, 18.25, 19.85, 23.05, 23.85],
  init: "D_IF_init",
  decode: "D_IF_decode",
};
const FORMATS = [NARROWBAND, WIDEBAND];
// Multichannel files carry this after the usual magic. Nothing writes them.
const MULTICHANNEL_MARK = "_MC1.0\n";

const MAX_FRAME_BYTES = 64;
const FRAME_TYPE_SHIFT = 3;
const FRAME_TYPE_MASK = 15;
const PCM_SCALE = 32768;
const PCM_MAX = 32767;
/** The best of narrowband's eight bitrates: 12.2 kbps. */
const ENCODE_MODE = 7;
// The codec runs on the page's own thread, so it hands the page back this
// often: the progress bar moves and nothing freezes.
const WORK_SLICE_MS = 16;
const FRAMES_PER_CLOCK_CHECK = 64;

function amrError(name, message) {
  const err = new Error(message);
  err.name = name;
  return err;
}

/** A turn of the event loop. Not setTimeout: a tab in the background gets one of those a second. */
function breathe() {
  return new Promise((resolve) => {
    const channel = new MessageChannel();
    channel.port1.onmessage = () => {
      channel.port1.close();
      resolve();
    };
    channel.port2.postMessage(0);
  });
}

/**
 * Which kind of AMR these bytes start, or null when they are something else.
 * @param {Uint8Array} bytes
 */
export function amrFormat(bytes) {
  const head = String.fromCharCode(...bytes.subarray(0, AMR_HEAD_BYTES));
  for (const format of FORMATS) {
    if (head.startsWith(format.magic)) return format;
    if (head.startsWith(format.magic.slice(0, -1) + MULTICHANNEL_MARK)) {
      throw amrError("AmrMultichannel", "This AMR file has more than one channel, which is not supported.");
    }
  }
  return null;
}

/**
 * What an AMR file's first bytes say about it; null when it is not AMR.
 * @param {Uint8Array} head  the first AMR_HEAD_BYTES bytes or more
 * @returns {{codec:string, sampleRate:number, channels:number, kbps:number}|null}
 */
export function amrInfo(head) {
  const format = amrFormat(head);
  if (!format) return null;
  const type = (head[format.magic.length] >> FRAME_TYPE_SHIFT) & FRAME_TYPE_MASK;
  return { codec: format.codec, sampleRate: format.sampleRate, channels: 1, kbps: format.kbps[type] || 0 };
}

/**
 * Starts a fresh copy of the codec and takes its working buffers. malloc may
 * grow the memory, which replaces its buffer, so the views are made last.
 */
async function startCodec(wasmModule, init, initArg, pcmSamples) {
  const { exports: codec } = await WebAssembly.instantiate(wasmModule, {});
  const state = codec[init](initArg);
  const framePtr = codec.malloc(MAX_FRAME_BYTES);
  const pcmPtr = codec.malloc(pcmSamples * Int16Array.BYTES_PER_ELEMENT);
  if (!state || !framePtr || !pcmPtr) throw amrError("AmrOutOfMemory", "There was not enough memory to start the AMR codec.");
  return {
    codec,
    state,
    framePtr,
    pcmPtr,
    frame: new Uint8Array(codec.memory.buffer, framePtr, MAX_FRAME_BYTES),
    pcm: new Int16Array(codec.memory.buffer, pcmPtr, pcmSamples),
  };
}

/**
 * Decodes a whole AMR file.
 * @param {WebAssembly.Module} wasmModule  amr.wasm, compiled
 * @param {Uint8Array} bytes
 * @param {(fraction:number)=>void} [onProgress]
 * @returns {Promise<{samples:Float32Array, sampleRate:number, codec:string}>} mono
 */
export async function decodeAmr(wasmModule, bytes, onProgress) {
  const format = amrFormat(bytes);
  if (!format) throw amrError("AmrNotRecognized", "This is not an AMR file.");

  // A type the format never uses takes its header byte alone and is decoded as a lost frame
  const sizeOf = (header) => format.frameBytes[(header >> FRAME_TYPE_SHIFT) & FRAME_TYPE_MASK] || 1;
  let frames = 0;
  for (let pos = format.magic.length; pos < bytes.length && pos + sizeOf(bytes[pos]) <= bytes.length; pos += sizeOf(bytes[pos])) frames++;
  if (!frames) throw amrError("AmrNoFrames", "This AMR file has no audio in it.");

  const { codec, state, framePtr, pcmPtr, frame, pcm } = await startCodec(wasmModule, format.init, 0, format.frameSamples);
  const samples = new Float32Array(frames * format.frameSamples);
  let pos = format.magic.length;
  let sliceStart = Date.now();
  for (let i = 0; i < frames; i++) {
    const size = sizeOf(bytes[pos]);
    const lost = format.frameBytes[(bytes[pos] >> FRAME_TYPE_SHIFT) & FRAME_TYPE_MASK] ? 0 : 1;
    frame.set(bytes.subarray(pos, pos + size));
    codec[format.decode](state, framePtr, pcmPtr, lost);
    const at = i * format.frameSamples;
    for (let s = 0; s < format.frameSamples; s++) samples[at + s] = pcm[s] / PCM_SCALE;
    pos += size;

    if (i % FRAMES_PER_CLOCK_CHECK === 0 && Date.now() - sliceStart > WORK_SLICE_MS) {
      if (onProgress) onProgress(i / frames);
      await breathe();
      sliceStart = Date.now();
    }
  }
  if (onProgress) onProgress(1);
  return { samples, sampleRate: format.sampleRate, codec: format.codec };
}

/**
 * Encodes mono 8 kHz audio as a narrowband AMR file at 12.2 kbps.
 * @param {WebAssembly.Module} wasmModule  amr.wasm, compiled
 * @param {Float32Array} samples  mono, at AMR_RATE
 * @param {(fraction:number)=>void} [onProgress]
 * @returns {Promise<Uint8Array>} the whole .amr file
 */
export async function encodeAmr(wasmModule, samples, onProgress) {
  const { frameSamples, frameBytes, magic } = NARROWBAND;
  const frames = Math.ceil(samples.length / frameSamples);
  if (!frames) throw amrError("AmrNoAudio", "There is no audio to write.");

  // 0: every frame is a speech frame (no shortened frames during silence)
  const { codec, state, framePtr, pcmPtr, frame, pcm } = await startCodec(wasmModule, "Encoder_Interface_init", 0, frameSamples);
  const size = frameBytes[ENCODE_MODE];
  const file = new Uint8Array(magic.length + frames * size);
  for (let i = 0; i < magic.length; i++) file[i] = magic.charCodeAt(i);

  let sliceStart = Date.now();
  for (let i = 0; i < frames; i++) {
    const at = i * frameSamples;
    for (let s = 0; s < frameSamples; s++) {
      // past the end of the audio the last frame is padded with silence
      const sample = Math.round((samples[at + s] || 0) * PCM_SCALE);
      pcm[s] = Math.max(-PCM_SCALE, Math.min(PCM_MAX, sample));
    }
    const written = codec.Encoder_Interface_Encode(state, ENCODE_MODE, pcmPtr, framePtr, 0);
    if (written !== size) throw amrError("AmrEncodeFailed", `The AMR encoder wrote ${written} bytes for a ${size} byte frame.`);
    file.set(frame.subarray(0, size), magic.length + i * size);

    if (i % FRAMES_PER_CLOCK_CHECK === 0 && Date.now() - sliceStart > WORK_SLICE_MS) {
      if (onProgress) onProgress(i / frames);
      await breathe();
      sliceStart = Date.now();
    }
  }
  if (onProgress) onProgress(1);
  return file;
}
