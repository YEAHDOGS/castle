// What this device makes itself. Each kind's code is fetched the first time it is needed.

import { kindOf, endingOf } from './rules.js';

/**
 * @param {Blob} blob the file
 * @param {string} name its name, for its kind
 * @param {string} to the new ending
 * @param {(fraction: number) => void} [onProgress]
 * @param {AbortSignal} [signal] ends the longer work at once
 * @returns {Promise<Blob>}
 */
export async function makeHere(blob, name, to, onProgress, signal) {
  const kind = kindOf(name);
  if (kind === 'picture') {
    const { convertPicture } = await import('./picture.js');
    // A browser draws an SVG only when it is told that it is one.
    return convertPicture(endingOf(name) === 'svg' ? new Blob([blob], { type: 'image/svg+xml' }) : blob, to, signal);
  }
  if (kind === 'document') {
    const { convertDocument } = await import('./documents/document.js');
    return convertDocument(blob, endingOf(name), to);
  }
  // A recording in a video's wrapping is sound too (rules.js offers).
  const { convertSound } = await import('./sound.js');
  return convertSound(blob, to, onProgress, signal);
}
