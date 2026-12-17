// A sound's own sample rate, read from the first few KB of its file. A browser does not say: it
// decodes at whatever rate it is asked for, so without this a 44.1 kHz song would come out
// stretched to 48 kHz.

const HEAD_BYTES = 64 * 1024;
const ADTS_RATES = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];
const MPEG_RATES = [44100, 48000, 32000];
/** AAC below this is most often the half-rate core of a fuller sound (HE-AAC). */
const AAC_WHOLE_FROM = 32000;
/** What a browser decodes at (OfflineAudioContext). */
const LEAST = 8000;
const MOST = 96000;

const ascii = (u8, at, n) => String.fromCharCode(...u8.subarray(at, at + n));
const u32le = (u8, at) => (u8[at] | (u8[at + 1] << 8) | (u8[at + 2] << 16)) + u8[at + 3] * 0x1000000;

function wav(u8) {
  for (let at = 12; at + 16 <= u8.length; ) {
    const size = u32le(u8, at + 4);
    if (ascii(u8, at, 4) === 'fmt ') return u32le(u8, at + 12);
    at += 8 + size + (size & 1);
  }
  return 0;
}

function ogg(u8) {
  const at = 27 + u8[26]; // past the page's header and its list of lengths
  if (ascii(u8, at, 8) === 'OpusHead') return 48000; // Opus always decodes at this
  return u8[at] === 1 && ascii(u8, at + 1, 6) === 'vorbis' ? u32le(u8, at + 12) : 0;
}

function mp3(u8) {
  for (let i = 0; i + 4 < u8.length; i++) {
    // A frame's start: eleven set bits, layer III, and a bitrate and a rate that exist.
    if (u8[i] !== 0xff || (u8[i + 1] & 0xe6) !== 0xe2) continue;
    const version = (u8[i + 1] >> 3) & 3; // 3 is MPEG-1, 2 is MPEG-2, 0 is MPEG-2.5
    const rate = MPEG_RATES[(u8[i + 2] >> 2) & 3];
    const bitrate = u8[i + 2] >> 4;
    if (version === 1 || !rate || bitrate === 0 || bitrate === 15) continue;
    return version === 3 ? rate : version === 2 ? rate / 2 : rate / 4;
  }
  return 0;
}

/** The rate written in an MP4's sound track ('mp4a'), wherever in these bytes it is. */
function mp4(u8) {
  for (let i = 4; i + 34 < u8.length; i++) {
    if (u8[i] === 0x6d && ascii(u8, i, 4) === 'mp4a') {
      const rate = (u8[i + 28] << 8) | u8[i + 29];
      if (rate) return rate >= AAC_WHOLE_FROM ? rate : 0;
    }
  }
  return 0;
}

/** @param {Uint8Array} u8 the start of the file */
export function rateIn(u8) {
  if (u8.length < 64) return 0;
  const magic = ascii(u8, 0, 4);
  if (magic === 'RIFF') return wav(u8);
  if (magic === 'fLaC') return (u8[18] << 12) | (u8[19] << 4) | (u8[20] >> 4);
  if (magic === 'OggS') return ogg(u8);
  if (ascii(u8, 4, 4) === 'ftyp') return mp4(u8);
  if (u8[0] === 0xff && (u8[1] & 0xf6) === 0xf0) {
    const rate = ADTS_RATES[(u8[2] >> 2) & 15] || 0;
    return rate >= AAC_WHOLE_FROM ? rate : 0;
  }
  return magic.startsWith('ID3') || u8[0] === 0xff ? mp3(u8) : 0;
}

/**
 * @param {Blob} blob
 * @returns {Promise<number>} samples a second, or 0 when the file does not say
 */
export async function soundRate(blob) {
  const read = async (from, to) => new Uint8Array(await blob.slice(from, to).arrayBuffer());
  let head = await read(0, HEAD_BYTES);
  if (ascii(head, 0, 3) === 'ID3') {
    // A song's title and cover come first, often more than this much of it: past them.
    const tag = 10 + (((head[6] & 127) << 21) | ((head[7] & 127) << 14) | ((head[8] & 127) << 7) | (head[9] & 127));
    head = await read(tag, tag + HEAD_BYTES);
    const rate = head.length ? mp3(head) : 0;
    return rate >= LEAST ? rate : 0;
  }
  let rate = rateIn(head);
  // An MP4 made in one go keeps its index at the end.
  if (!rate && ascii(head, 4, 4) === 'ftyp') rate = mp4(await read(Math.max(0, blob.size - 4 * HEAD_BYTES), blob.size));
  return rate >= LEAST && rate <= MOST ? rate : 0;
}
