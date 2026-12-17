// A HEIC photo's dots, by libheif. Used in heic-worker.js, and tested without a page.

import libheif from 'libheif-js/libheif-wasm/libheif.js';

const DAMAGED = 'This device cannot open that photo. It may be damaged.';
const BYTES_A_DOT = 4;

/**
 * The main photo in the file, turned the right way up.
 * @param {ArrayBuffer|Uint8Array} wasm libheif.wasm
 * @param {Uint8Array} bytes the file
 * @returns {Promise<{ width: number, height: number, data: Uint8ClampedArray }>} red, green, blue and see-through for each dot
 */
export async function decodeHeic(wasm, bytes) {
  const heif = libheif({ wasmBinary: wasm, print: () => {}, printErr: () => {} });
  const photos = new heif.HeifDecoder().decode(bytes);
  const photo = photos.find((p) => p.is_primary()) || photos[0];
  if (!photo) throw new Error(DAMAGED);
  const read = await heif.heif_js_decode_image2(photo.handle, heif.heif_colorspace.heif_colorspace_RGB, heif.heif_chroma.heif_chroma_interleaved_RGBA);
  const dots = read?.channels?.find((c) => c.id === heif.heif_channel.heif_channel_interleaved);
  if (!dots) throw new Error(DAMAGED);
  // A phone keeps a photo in many squares. Those that are missing or broken are left green
  // and only counted here: half a photo must not take the place of the original.
  if (heif._heif_image_get_decoding_warnings(read.image.$$.ptr, 0, 0, 0)) throw new Error('Part of that photo is missing or damaged, so it was not converted.');
  const { width, height, stride } = dots;
  const data = new Uint8ClampedArray(width * height * BYTES_A_DOT);
  for (let y = 0; y < height; y++) data.set(dots.data.subarray(y * stride, y * stride + width * BYTES_A_DOT), y * width * BYTES_A_DOT);
  return { width, height, data };
}
