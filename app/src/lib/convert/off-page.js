// The two codecs Convert brings along (encode.js, heic.js) each run in a worker of their own:
// the page stays smooth, a stop is at once, and all their memory goes back when they are done.

import { stopped } from './run.js';

/**
 * A codec's WebAssembly, one of the app's own files. Fetched by the page, as lib/amr does.
 * @param {string} url
 * @returns {Promise<ArrayBuffer>}
 */
export async function wasmBytes(url) {
  try {
    const response = await fetch(url);
    if (!response.ok) throw new Error(`HTTP ${response.status}`);
    return await response.arrayBuffer();
  } catch (err) {
    throw new Error('The converter could not be fetched from your castle. Check the connection and try again.', { cause: err });
  }
}

/**
 * Runs `work` with a worker, asked one thing at a time, and ends the worker afterwards
 * whatever happened. It answers each message with one of its own; { error } is a refusal.
 * @template T
 * @param {Worker} worker
 * @param {AbortSignal} [signal] ends it at once
 * @param {(ask: (message: object, give?: Transferable[]) => Promise<any>) => Promise<T>} work
 * @returns {Promise<T>}
 */
export async function withWorker(worker, signal, work) {
  let refuse;
  const failed = new Promise((_, reject) => (refuse = reject));
  const stop = () => refuse(stopped());
  let answer = () => {};
  worker.onmessage = ({ data }) => (data?.error ? refuse(new Error(data.error)) : answer(data));
  worker.onerror = (e) => refuse(new Error(e?.message || 'The converter did not start.'));
  worker.onmessageerror = () => refuse(new Error('The converter gave no readable answer.'));
  signal?.addEventListener('abort', stop);
  if (signal?.aborted) stop();
  const ask = (message, give = []) =>
    Promise.race([
      failed,
      new Promise((resolve) => {
        answer = resolve;
        worker.postMessage(message, give);
      }),
    ]);
  try {
    return await Promise.race([failed, work(ask)]);
  } finally {
    signal?.removeEventListener('abort', stop);
    worker.terminate();
  }
}
