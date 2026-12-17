// The encoder itself, off the page (encode.js). Told { mime, wasm, settings } once, then
// { planes } for each part of the sound and { end }: it answers each, with the { bytes }
// that were ready, or { error }.

import { createEncoder } from 'wasm-media-encoders/esnext';

let encoder = null;

self.onmessage = async ({ data }) => {
  try {
    if (data.wasm) {
      encoder = await createEncoder(data.mime, data.wasm);
      encoder.configure(data.settings);
      self.postMessage({ ready: true });
      return;
    }
    // A copy: what it hands back is its own memory, used again for the next part.
    const bytes = (data.end ? encoder.finalize() : encoder.encode(data.planes)).slice();
    self.postMessage({ bytes }, [bytes.buffer]);
  } catch (err) {
    self.postMessage({ error: err?.message || String(err) });
  }
};
