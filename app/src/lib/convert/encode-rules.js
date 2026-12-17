// How MP3 and OGG are written: what each format can hold, and how good it is made. Plain
// rules, tested without a page (make.test.js).

/** The only rates an MP3 can have. */
const MP3_RATES = [8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000];
/** As the castle's ffmpeg makes it (castled/src/convert.rs). */
const OGG_QUALITY = 6;

/** The rate a sound is written at: its own when the format has it, or the next one down. */
export function rateFor(to, rate) {
  if (to !== 'mp3') return rate;
  return MP3_RATES.findLast((r) => r <= rate) || MP3_RATES[0];
}

/**
 * Kilobits a second for an MP3: more than the ear needs, within what its rate allows. A steady
 * rate, because the encoder leaves out the index that tells a player how long a varying one is.
 */
export function mp3Bitrate(channels, rate) {
  if (rate < 16000) return 64; // the most there is
  if (rate < 32000) return channels === 1 ? 80 : 160;
  return channels === 1 ? 160 : 256;
}

/** @returns {{ mime: string, settings: object }} what encode-worker.js is told */
export function encoderFor(to, channels, sampleRate) {
  if (to === 'mp3') return { mime: 'audio/mpeg', settings: { channels, sampleRate, outputSampleRate: sampleRate, bitrate: mp3Bitrate(channels, sampleRate) } };
  return { mime: 'audio/ogg', settings: { channels, sampleRate, vbrQuality: OGG_QUALITY } };
}
