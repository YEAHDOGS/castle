// The HEIC reader, off the page (heic.js). Told { wasm, file }, it answers { picture }, an
// ImageBitmap, or { error }.

import { decodeHeic } from './heic-decode.js';
import { colourSpaceOf } from './heic-file.js';

self.onmessage = async ({ data: { wasm, file } }) => {
  try {
    const bytes = new Uint8Array(file);
    const { width, height, data } = await decodeHeic(wasm, bytes);
    const picture = await createImageBitmap(new ImageData(data, width, height, { colorSpace: colourSpaceOf(bytes) }));
    self.postMessage({ picture }, [picture]);
  } catch (err) {
    self.postMessage({ error: err?.message || String(err) });
  }
};
