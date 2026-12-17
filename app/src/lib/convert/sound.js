// Sound on this device: decoded by the browser (or by Castle's own AMR decoder, lib/amr), then
// written as WAV or AMR. Anything else is the castle's to make: no browser writes MP3, and
// Castle adds no library for it.

import { soundRate } from './sound-rate.js';

const HEADER_BYTES = 44;
const BYTES_PER_SAMPLE = 2;
/** The rate sound is decoded at when its own cannot be read. */
const USUAL_RATE = 48_000;
/** A moment for the page to draw, this often while a long sound is written. */
const BREATH_EVERY = 2_000_000;
const breath = () => new Promise((resolve) => setTimeout(resolve, 0));

/**
 * Sound as a 16-bit WAV file, every channel kept.
 * @param {Float32Array[]} channels each as long as the first
 * @param {number} rate samples a second
 * @param {(fraction: number) => void} [onProgress]
 * @returns {Promise<Blob>}
 */
export async function wavFile(channels, rate, onProgress = () => {}) {
  const count = channels.length;
  const length = channels[0].length;
  const bytes = length * count * BYTES_PER_SAMPLE;
  const header = new DataView(new ArrayBuffer(HEADER_BYTES));
  const text = (at, word) => [...word].forEach((c, i) => header.setUint8(at + i, c.charCodeAt(0)));
  text(0, 'RIFF');
  header.setUint32(4, HEADER_BYTES - 8 + bytes, true);
  text(8, 'WAVE');
  text(12, 'fmt ');
  header.setUint32(16, 16, true); // the length of this part
  header.setUint16(20, 1, true); // plain PCM
  header.setUint16(22, count, true);
  header.setUint32(24, rate, true);
  header.setUint32(28, rate * count * BYTES_PER_SAMPLE, true); // bytes a second
  header.setUint16(32, count * BYTES_PER_SAMPLE, true); // bytes a moment, all channels
  header.setUint16(34, 8 * BYTES_PER_SAMPLE, true);
  text(36, 'data');
  header.setUint32(40, bytes, true);
  const data = new DataView(new ArrayBuffer(bytes));
  let at = 0;
  for (let i = 0; i < length; i++) {
    for (let c = 0; c < count; c++) {
      const s = Math.max(-1, Math.min(1, channels[c][i]));
      data.setInt16(at, s < 0 ? s * 0x8000 : s * 0x7fff, true);
      at += BYTES_PER_SAMPLE;
    }
    if (i % BREATH_EVERY === BREATH_EVERY - 1) {
      onProgress(i / length);
      await breath();
    }
  }
  return new Blob([header.buffer, data.buffer], { type: 'audio/wav' });
}

async function decode(blob) {
  const { decodeAmrFile, isAmrFile } = await import('../amr/amr.js');
  if (await isAmrFile(blob)) return decodeAmrFile(blob);
  // A browser decodes at the rate it is asked for, whatever the file's is: asked for the
  // file's own, nothing is stretched.
  const rate = (await soundRate(blob)) || USUAL_RATE;
  const Offline = globalThis.OfflineAudioContext || globalThis.webkitOfflineAudioContext;
  try {
    return await new Offline(1, 1, rate).decodeAudioData(await blob.arrayBuffer());
  } catch (err) {
    throw new Error('This device cannot read that sound. It may be damaged.', { cause: err });
  }
}

/** One channel at `rate`, as a phone call is kept. */
async function oneChannel(buffer, rate) {
  if (buffer.numberOfChannels === 1 && buffer.sampleRate === rate) return buffer.getChannelData(0);
  const Offline = globalThis.OfflineAudioContext || globalThis.webkitOfflineAudioContext;
  const context = new Offline(1, Math.max(1, Math.ceil(buffer.duration * rate)), rate);
  const source = context.createBufferSource();
  source.buffer = buffer;
  source.connect(context.destination);
  source.start();
  return (await context.startRendering()).getChannelData(0);
}

/**
 * @param {Blob} blob the sound's file
 * @param {string} to 'wav' or 'amr'
 * @param {(fraction: number) => void} [onProgress]
 * @returns {Promise<Blob>}
 */
export async function convertSound(blob, to, onProgress = () => {}) {
  const buffer = await decode(blob);
  if (!buffer.length) throw new Error('There is no sound in that file.');
  if (to === 'amr') {
    const { AMR_RATE, encodeAmrBlob } = await import('../amr/amr.js');
    return encodeAmrBlob(await oneChannel(buffer, AMR_RATE), onProgress);
  }
  const channels = Array.from({ length: buffer.numberOfChannels }, (_, c) => buffer.getChannelData(c));
  return wavFile(channels, buffer.sampleRate, onProgress);
}
