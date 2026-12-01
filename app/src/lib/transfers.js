// What this device is sending to the box and saving from it, for the Transfers section.
// The box keeps its own copies and conversions (castled/src/jobs.rs, GET /jobs); uploads
// and downloads happen in this page, so this page keeps them. Plain functions over a list,
// so the store can hold the list in its state and node --test can check them.
//
// A transfer: { id, kind: 'upload' | 'download', name, size, to, state, error, started, ended }
//   state  waiting: picked, not sent yet (uploads go one file at a time)
//          running: on its way
//          handed:  a download link given to the browser, which saves it by itself and does
//                   not say when it is done (see box.js, saveLink)
//          done, failed, stopped (an upload after one that failed is not sent)

/** How many ended transfers are kept; the running ones are always kept. */
export const KEEP_ENDED = 50;

const ENDED = new Set(['handed', 'done', 'failed', 'stopped']);

export const isEnded = (t) => ENDED.has(t.state);

/** The list with `items` added at the top, ended ones beyond KEEP_ENDED dropped (oldest first). */
export function addTransfers(list, items, now = Date.now()) {
  const added = items.map((t) => ({ size: 0, to: '', error: '', state: 'waiting', ...t, started: now, ended: isEnded(t) ? now : 0 }));
  return trim([...added, ...list]);
}

/** The list with transfer `id` changed by `patch`; an ended state stamps when it ended. */
export function updateTransfer(list, id, patch, now = Date.now()) {
  return trim(list.map((t) => (t.id === id ? { ...t, ...patch, ended: patch.state && ENDED.has(patch.state) ? now : t.ended } : t)));
}

/** The list without what has ended. */
export const clearEnded = (list) => list.filter((t) => !isEnded(t));

function trim(list) {
  let ended = 0;
  return list.filter((t) => !isEnded(t) || ++ended <= KEEP_ENDED);
}

/** How many are waiting or running, and how many ended badly: for the section's header. */
export function countTransfers(list) {
  let active = 0;
  let failed = 0;
  for (const t of list) {
    if (t.state === 'waiting' || t.state === 'running') active++;
    else if (t.state === 'failed') failed++;
  }
  return { active, failed };
}

/** A box job (jobs.rs) as a share of 0 to 100, or null when it cannot say yet. */
export function jobPercent(job) {
  if (!job?.bytesTotal) return null;
  return Math.min(100, Math.floor((job.bytes / job.bytesTotal) * 100));
}

const WORDS = { waiting: 'Waiting', running: 'Sending', handed: 'Saving', done: 'Done', failed: 'Failed', stopped: 'Not sent' };

/** The state of a transfer in a word or two: a download in progress is "Saving", not "Sending". */
export function transferWord(t) {
  if (t.kind === 'download') {
    if (t.state === 'running') return 'Saving';
    if (t.state === 'handed') return 'To the browser';
    if (t.state === 'done') return 'Saved';
  }
  return WORDS[t.state] || t.state;
}

/** Sample copies for the demo, where there is no box to make them (shapes as jobs.rs gives them). */
export const DEMO_JOBS = [
  { id: 'demo-copy', what: 'copy', name: 'Summer 2019', to: 'Shared/Family', state: 'running', error: '', bytes: 1_610_612_736, bytesTotal: 4_294_967_296, files: 212, filesTotal: 530, started: Date.now() - 95_000, ended: 0 },
  { id: 'demo-convert', what: 'convert', name: 'Birthday.mkv', to: 'Birthday (720p).mp4', state: 'running', error: '', bytes: 0, bytesTotal: 0, files: 0, filesTotal: 1, started: Date.now() - 20_000, ended: 0 },
  { id: 'demo-done', what: 'copy', name: '3 items', to: 'People/Mom', state: 'done', error: '', bytes: 52_428_800, bytesTotal: 52_428_800, files: 3, filesTotal: 3, started: Date.now() - 600_000, ended: Date.now() - 560_000 },
];
