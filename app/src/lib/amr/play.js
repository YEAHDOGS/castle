// AMR for Castle's player. A phone's call recordings and voicemails are AMR, which only Safari
// reads by itself. The recording's own bytes are decoded here, in the app (amr.js: opencore-amr
// as WebAssembly, fetched the first time one is played), and handed to the player as plain
// sound. The file on the castle is never changed and no copy of it is made there.

/** The types the box gives an AMR recording (castled main.rs `mime_of`). */
export const isAmrMime = (mime) => /^audio\/(amr|amr-wb)\b/i.test(String(mime || ''));

const HEADER_BYTES = 44;
const BYTES_PER_SAMPLE = 2;
const PCM_MAX = 0x7fff;

/**
 * Mono samples (-1..1) as a 16-bit PCM WAV file, which every player reads.
 * @param {Float32Array} samples
 * @param {number} sampleRate
 * @returns {Blob}
 */
export function wavOf(samples, sampleRate) {
  const bytes = new ArrayBuffer(HEADER_BYTES + samples.length * BYTES_PER_SAMPLE);
  const view = new DataView(bytes);
  const text = (at, word) => [...word].forEach((c, i) => view.setUint8(at + i, c.charCodeAt(0)));
  text(0, 'RIFF');
  view.setUint32(4, bytes.byteLength - 8, true);
  text(8, 'WAVE');
  text(12, 'fmt ');
  view.setUint32(16, 16, true); // the length of this part
  view.setUint16(20, 1, true); // plain PCM
  view.setUint16(22, 1, true); // one channel
  view.setUint32(24, sampleRate, true);
  view.setUint32(28, sampleRate * BYTES_PER_SAMPLE, true); // bytes a second
  view.setUint16(32, BYTES_PER_SAMPLE, true); // bytes a sample, all channels
  view.setUint16(34, 8 * BYTES_PER_SAMPLE, true);
  text(36, 'data');
  view.setUint32(40, samples.length * BYTES_PER_SAMPLE, true);
  for (let i = 0; i < samples.length; i++) {
    const s = Math.max(-1, Math.min(1, samples[i]));
    view.setInt16(HEADER_BYTES + i * BYTES_PER_SAMPLE, Math.round(s * PCM_MAX), true);
  }
  return new Blob([bytes], { type: 'audio/wav' });
}

/**
 * An AMR recording's bytes as sound a player reads.
 * @param {Blob} recording the .amr or .awb file itself
 * @returns {Promise<Blob>} WAV, at the recording's own rate
 */
export async function amrToWav(recording) {
  const { decodeAmrFile } = await import('./amr.js');
  const buffer = await decodeAmrFile(recording);
  return wavOf(buffer.getChannelData(0), buffer.sampleRate);
}
