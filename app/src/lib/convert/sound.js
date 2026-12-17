// Sound on this device: decoded by the browser (or by Castle's own AMR decoder, lib/amr), then
// written as WAV, AMR, MP3 or OGG (encode.js). Anything else is the castle's to make.

import { rateFor } from './encode-rules.js';
import { soundRate } from './sound-rate.js';

const HEADER_BYTES = 44;
const BYTES_PER_SAMPLE = 2;
/** The rate sound is decoded at when its own cannot be read. */
const USUAL_RATE = 48_000;
/** The channel counts a browser mixes into fewer; of any other it would drop what does not fit. */
const MIXABLE = [1, 2, 4, 6];
/**
 * Six channels mixed into two or one add up to this many times too loud at most: the loudest
 * moments would be cut off, so all of it is made quieter by as much.
 */
const SIX_INTO = { 1: 2 + Math.SQRT2, 2: 1 + Math.SQRT2 };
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

/** The same sound with `channels` channels at `rate`; more channels are mixed into them. */
async function mixed(buffer, channels, rate) {
  if (buffer.numberOfChannels === channels && buffer.sampleRate === rate) return buffer;
  if (channels < buffer.numberOfChannels && !MIXABLE.includes(buffer.numberOfChannels)) throw new Error('This sound has more channels than this device can mix together.');
  const Offline = globalThis.OfflineAudioContext || globalThis.webkitOfflineAudioContext;
  const context = new Offline(channels, Math.max(1, Math.ceil(buffer.duration * rate)), rate);
  const source = context.createBufferSource();
  source.buffer = buffer;
  const loudness = context.createGain();
  loudness.gain.value = buffer.numberOfChannels === 6 && channels < 6 ? 1 / SIX_INTO[channels] : 1;
  source.connect(loudness).connect(context.destination);
  source.start();
  return context.startRendering();
}

/**
 * @param {Blob} blob the sound's file
 * @param {string} to 'wav', 'amr', 'mp3' or 'ogg'
 * @param {(fraction: number) => void} [onProgress]
 * @param {AbortSignal} [signal]
 * @returns {Promise<Blob>}
 */
export async function convertSound(blob, to, onProgress = () => {}, signal) {
  const buffer = await decode(blob);
  if (!buffer.length) throw new Error('There is no sound in that file.');
  if (to === 'amr') {
    const { AMR_RATE, encodeAmrBlob } = await import('../amr/amr.js');
    return encodeAmrBlob((await mixed(buffer, 1, AMR_RATE)).getChannelData(0), onProgress);
  }
  if (to === 'mp3' || to === 'ogg') {
    // An MP3 has two channels at most. An OGG can have more, but not from this encoder: the
    // castle keeps them all, and is asked next where it can help (run.js).
    if (to === 'ogg' && buffer.numberOfChannels > 2) throw new Error('This sound has more than two channels, and this device cannot keep them all in an OGG. A WAV keeps them.');
    const { encodeSound } = await import('./encode.js');
    return encodeSound(await mixed(buffer, Math.min(2, buffer.numberOfChannels), rateFor(to, buffer.sampleRate)), to, onProgress, signal);
  }
  const channels = Array.from({ length: buffer.numberOfChannels }, (_, c) => buffer.getChannelData(c));
  return wavFile(channels, buffer.sampleRate, onProgress);
}
