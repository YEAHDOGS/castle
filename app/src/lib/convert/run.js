// Convert, done: one file, read from the castle, made into the new one on this device and put
// beside the original, or handed to the castle to make. The order is what keeps a person's
// files safe, and run.test.js holds it: the new file is there and whole before the original
// is touched, the box sees to that itself (castled/src/convert.rs `replace`), and whatever
// fails leaves the original where it was.

import { isHostId, hostPath, hostId, hostParent } from '../computer.js';
import { nameAs } from './rules.js';

const ROOT_ID = 'root';

/** The folder a file is in, as an upload is sent to it: a tile's own source, never the merged tile. */
export function folderOf(node) {
  if (isHostId(node.id)) return hostId(hostParent(hostPath(node.id)));
  const at = node.id.lastIndexOf('/');
  return at < 0 ? ROOT_ID : node.id.slice(0, at);
}

export const stopped = () => Object.assign(new Error('Stopped'), { stopped: true });

/**
 * Makes `to` out of `node` on this device, or asks the castle to.
 *
 * @param {object} job
 * @param {object} job.adapter the box (box.js): fileBytes, upload, convertStart, convertReplace
 * @param {object} job.node the file
 * @param {object} job.look what the box said of it (convertLook)
 * @param {{ to: string, where: string, backup: boolean }} job.offer the format chosen (rules.js)
 * @param {number} [job.lines] a video's size; 0 keeps its own
 * @param {boolean} job.replace the original goes to Trash afterwards
 * @param {(blob: Blob, name: string, to: string, onProgress: (f: number) => void, signal?: AbortSignal) => Promise<Blob>} job.make
 * @param {(step: 'reading'|'making'|'saving'|'replacing', fraction?: number) => void} [job.onStep]
 * @param {AbortSignal} [job.signal]
 * @returns {Promise<{ job: object } | { name: string }>} the castle's job to follow, or the new file's name
 */
export async function convertFile({ adapter, node, look, offer, lines = 0, replace, make, onStep = () => {}, signal }) {
  const unlessStopped = () => {
    if (signal?.aborted) throw stopped();
  };
  const byCastle = async () => {
    unlessStopped();
    const payload = { to: offer.to, lines, replace, modified: look.modified };
    let job;
    try {
      job = signal ? await adapter.convertStart(node.id, payload, { signal }) : await adapter.convertStart(node.id, payload);
    } catch (err) {
      unlessStopped();
      throw err;
    }
    if (signal?.aborted) {
      if (job?.id && adapter.jobStop) await adapter.jobStop(job.id).catch(() => {});
      throw stopped();
    }
    return { job };
  };
  if (offer.where === 'castle') return byCastle();

  let made;
  try {
    onStep('reading');
    const blob = await adapter.fileBytes(node.id, { signal });
    unlessStopped();
    if (look.size && blob.size !== look.size) throw new Error('The file did not arrive whole. Try again.');
    onStep('making', 0);
    made = await make(blob, node.name, offer.to, (f) => onStep('making', f), signal);
    if (!made?.size) throw new Error('The new file came out empty.');
  } catch (err) {
    unlessStopped();
    // Signed out, or the castle is not answering: asking it to convert would fail as well.
    if (!offer.backup || err?.signedOut || err?.unreachable) throw err;
    return byCastle();
  }
  unlessStopped();

  onStep('saving');
  const file = new File([made], nameAs(node.name, offer.to), { type: made.type });
  // The box never writes over: a taken name gets a number. A file that arrives short is
  // refused there, and nothing is added.
  const [kept] = await adapter.upload([file], folderOf(node));
  if (!kept?.name) throw new Error('The castle did not say the new file arrived. The original is as it was.');
  if (!replace) return { name: kept.name };

  onStep('replacing');
  try {
    return { name: (await adapter.convertReplace(node.id, { made: kept.name, size: made.size, modified: look.modified })).name };
  } catch (err) {
    // The box's own answer says both are there; a call that never got one may not.
    if (err?.status) throw err;
    throw new Error(`${kept.name} is ready, but the castle did not answer when asked to put the original in Trash. Look in the folder before trying again.`, { cause: err });
  }
}
