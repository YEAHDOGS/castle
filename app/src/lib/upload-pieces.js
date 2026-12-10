// A big file goes up in pieces (castled/src/parts.rs): every request stays well under the
// 100 MB Cloudflare takes in one, so any size goes through a castle's door, and a piece that
// breaks off is sent again from where the box is instead of starting the file over. It is
// the same on every device and every way in, at home or away.

/** Files bigger than this go in pieces of this size. */
export const PIECE_BYTES = 64 * 1024 * 1024;
/** Failed tries in a row, with nothing arriving in between, before the upload gives up. */
export const PIECE_TRIES = 6;
/** How often to ask about a file whose last piece is in and is still being put away. */
export const FINISHING_EVERY_MS = 2000;

const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
/** 1 s, 2 s, 4 s ... at most 30 s. */
export const backoff = (failures) => Math.min(30_000, 1000 * 2 ** Math.max(0, failures - 1));

// Answers that sending again will not change: signed out, not allowed, gone, not what was said.
const FINAL = new Set([401, 403, 404, 413, 422]);

/** The box this went to is too old for uploads in pieces. */
export const isNoPieces = (err) => !!err?.noPieces;

/**
 * Sends `file` in pieces. `call(path, init)` is the box's call: it resolves to the answer, or
 * throws an Error with `status` and `body` for an answer that is not ok. `start` is what the
 * box checks the upload against ({ parent, name, size, sha256?, batch?, batchName?, route }).
 * Resolves to the node the box added. A box without uploads in pieces throws an error that
 * `isNoPieces` recognises.
 */
export async function sendInPieces({ call, file, start, piece = PIECE_BYTES, tries = PIECE_TRIES, wait = pause, finishingEvery = FINISHING_EVERY_MS }) {
  let begun;
  try {
    begun = await (await call('/upload/parts/start', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(start) })).json();
  } catch (err) {
    if (err?.status === 404 || err?.status === 405) throw Object.assign(err, { noPieces: true });
    throw err;
  }
  const id = encodeURIComponent(begun.id);
  const size = Number(file.size);
  const where = async () => (await call(`/upload/parts/${id}`)).json();
  let at = Number(begun.got) || 0;
  let failures = 0;
  for (;;) {
    let answer;
    try {
      answer = at < size ? await (await call(`/upload/parts/${id}?at=${at}`, { method: 'PUT', body: file.slice(at, Math.min(size, at + piece)) })).json() : await where();
    } catch (err) {
      if (FINAL.has(err?.status)) throw err;
      failures += 1;
      if (failures > tries) throw err;
      await wait(backoff(failures));
      try {
        answer = await where();
      } catch (lost) {
        if (FINAL.has(lost?.status)) throw err;
        continue;
      }
    }
    if (answer.error) throw new Error(answer.error);
    if (answer.done) return answer.node;
    const got = Number(answer.got) || 0;
    if (got > at) failures = 0;
    at = got;
    // Every byte is in and the box is still putting it away (a big copy to another drive).
    if (answer.finishing) await wait(finishingEvery);
  }
}
