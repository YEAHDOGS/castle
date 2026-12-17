// What a HEIC file says of itself, read from its first bytes. No decoder here (heic.js).

const HEAD_BYTES = 12;
/** The names a HEIC or HEIF file gives its own kind. */
const BRANDS = ['heic', 'heix', 'heim', 'heis', 'hevc', 'hevx', 'mif1', 'msf1'];
/** How far in the colours are told: in the index, ahead of the picture. */
const INDEX_BYTES = 1024 * 1024;
const P3_PRIMARIES = 12; // the number for Display P3 in a short colour note
const P3_NAME = 'Display P3';

const ascii = (u8, at, n) => String.fromCharCode(...u8.subarray(at, at + n));

/** Whether a file is a HEIC photo inside, whatever it is called. */
export async function isHeic(blob) {
  const head = new Uint8Array(await blob.slice(0, HEAD_BYTES).arrayBuffer());
  return ascii(head, 4, 4) === 'ftyp' && BRANDS.includes(ascii(head, 8, 4));
}

/**
 * The colours the photo's numbers stand for. An iPhone's are Display P3: read as the usual
 * sRGB they would come out pale.
 * @param {Uint8Array} bytes the file
 * @returns {'srgb'|'display-p3'}
 */
export function colourSpaceOf(bytes) {
  const index = bytes.subarray(0, INDEX_BYTES);
  for (let at = index.indexOf(0x63, 4); at >= 0; at = index.indexOf(0x63, at + 1)) {
    if (ascii(index, at, 4) !== 'colr') continue;
    const kind = ascii(index, at + 4, 4);
    if (kind === 'nclx' && ((index[at + 8] << 8) | index[at + 9]) === P3_PRIMARIES) return 'display-p3';
    if (kind !== 'prof' && kind !== 'rICC') continue;
    const size = new DataView(index.buffer, index.byteOffset + at - 4, 4).getUint32(0);
    // The profile's name, in either way one is written: a byte or two to a letter.
    const profile = new TextDecoder('latin1').decode(index.subarray(at + 8, at - 4 + size)).replaceAll('\0', '');
    if (profile.includes(P3_NAME)) return 'display-p3';
  }
  return 'srgb';
}
