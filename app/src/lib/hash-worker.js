// Hashes a file off the page's thread (lib/hashing.js hashOffThread): a 4 GB file takes
// minutes, and done on the page every slice would hold up scrolling and taps meanwhile.
// Told { file, slice }, it says { bytes } as each slice is read, then { done } or { error }.

import { hashBlob } from './hashing.js';

self.onmessage = async (e) => {
  const { file, slice } = e.data;
  try {
    const done = await hashBlob(file, { slice, onBytes: (bytes) => self.postMessage({ bytes }) });
    self.postMessage({ done });
  } catch (err) {
    self.postMessage({ error: err?.message || String(err) });
  }
};
