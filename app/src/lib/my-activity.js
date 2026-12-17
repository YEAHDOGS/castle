// My Activity: the signed-in person's own uploads, downloads and backups, for Home's Activity
// section (castled/src/my_activity.rs, GET /api/v1/my-activity?limit=N). The box answers only
// the asker's own items, whoever asks; this keeps it that way on the device:
//
// - what was fetched is kept in memory only (never localStorage or sessionStorage), under the
//   account it was fetched for (the box's address and the person's id together);
// - reading it for another account answers nothing, and the moment the account changes
//   (signed out, or someone else signed in) everything kept is dropped (resetMyActivity);
// - an answer that arrives after the account changed is thrown away, never shown to the next
//   person;
// - only the fields Home shows are taken from an item: anything else the box might one day
//   add (an address, another person's name, a path on disk) never reaches the page.

export const DEFAULT_LIMIT = 100;
/** The box's own ceiling (my_activity.rs MAX_LIMIT). */
export const MAX_LIMIT = 500;
/** How long a fetched feed is shown again without asking the box. */
export const FRESH_MS = 15_000;

const SOURCES = ['transfer', 'backup'];
const KINDS = ['upload', 'download', 'fetch', 'backup', 'copy'];
const STATUSES = ['running', 'done', 'failed', 'stopped', 'sending', 'verifying', 'verified'];
const LIVE = ['running', 'sending', 'verifying'];
const MAX_TEXT = 300;
// Lock's own folder: nothing of it is ever in a feed (the box leaves it out; so does this).
const LOCK_PLACE = /(^|[\\/])\.castle[\\/]lock([\\/]|$)/i;

/** The limit the box is asked for: a whole number from 1 to MAX_LIMIT. */
export function clampLimit(limit) {
  const n = Math.floor(Number(limit));
  if (!Number.isFinite(n)) return DEFAULT_LIMIT;
  return Math.min(MAX_LIMIT, Math.max(1, n));
}

/** One account on one castle, as a cache key. '' when either half is missing: nothing is kept for nobody. */
export function accountKey(boxUrl, personId) {
  let box = typeof boxUrl === 'string' ? boxUrl.trim() : '';
  let end = box.length;
  while (end > 0 && box.charCodeAt(end - 1) === 47) end -= 1;
  box = box.slice(0, end);
  const person = typeof personId === 'string' ? personId.trim() : '';
  return box && person ? `${box}\n${person}` : '';
}

// Text for the page: no control characters (a file's name can hold any), bounded.
const text = (value) => (typeof value === 'string' ? value.replace(/[\u0000-\u001f\u007f-\u009f\u200b-\u200f\u2028-\u202e\u2066-\u2069\ufeff]/g, '').slice(0, MAX_TEXT) : '');
const count = (value) => (Number.isFinite(value) && value >= 0 ? Math.floor(value) : 0);

/**
 * One item of the feed as Home shows it, or null for anything that is not one. Only these
 * fields pass; a kind, source or status the app does not know is not shown as something else.
 * @returns {{ id: string, source: string, kind: string, status: string, title: string, place: string, device: string, bytes: number, totalBytes: number | null, at: number, started: number, error: string, live: boolean, progress: number | null } | null}
 */
export function cleanItem(raw) {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const id = text(raw.id);
  if (!id || !SOURCES.includes(raw.source) || !KINDS.includes(raw.kind) || !STATUSES.includes(raw.status)) return null;
  const place = text(raw.place);
  const title = text(raw.title);
  if (LOCK_PLACE.test(place) || LOCK_PLACE.test(title)) return null;
  const bytes = count(raw.bytes);
  const totalBytes = Number.isFinite(raw.totalBytes) && raw.totalBytes >= 0 ? Math.floor(raw.totalBytes) : null;
  const live = LIVE.includes(raw.status);
  return {
    id,
    source: raw.source,
    kind: raw.kind,
    status: raw.status,
    title,
    place,
    device: text(raw.device),
    bytes,
    totalBytes,
    at: count(raw.at),
    started: count(raw.started),
    error: text(raw.error),
    live,
    progress: totalBytes ? Math.min(1, bytes / totalBytes) : null,
  };
}

/** The box's answer as a feed: items that are items, newest first, each id once, at most `limit`. */
export function cleanFeed(raw, limit = MAX_LIMIT) {
  const seen = new Set();
  const items = [];
  for (const entry of Array.isArray(raw) ? raw : []) {
    const item = cleanItem(entry);
    const key = item && `${item.source}:${item.id}`;
    if (!item || seen.has(key)) continue;
    seen.add(key);
    items.push(item);
  }
  items.sort((a, b) => b.at - a.at || b.started - a.started);
  return items.slice(0, clampLimit(limit));
}

const WORDS = {
  upload: { running: 'Uploading', done: 'Uploaded', failed: 'Upload failed', stopped: 'Upload stopped' },
  download: { running: 'Downloading', done: 'Downloaded', failed: 'Download failed', stopped: 'Download stopped' },
  fetch: { running: 'Fetching', done: 'Fetched', failed: 'Fetch failed', stopped: 'Fetch stopped' },
  backup: { running: 'Backing up', sending: 'Backing up', verifying: 'Checking the backup', verified: 'Backed up and checked', done: 'Backed up', failed: 'Backup failed', stopped: 'Backup stopped' },
  copy: { running: 'Copying', sending: 'Copying', verifying: 'Checking the copy', verified: 'Copied and checked', done: 'Copied', failed: 'Copy failed', stopped: 'Copy stopped' },
};

/** What happened, in two or three words: "Uploaded", "Backup failed", "Checking the copy". */
export function activityWords(item) {
  const own = (of, name) => (typeof name === 'string' && Object.hasOwn(of, name) ? of[name] : null);
  const words = own(own(WORDS, item?.kind) || {}, item?.status);
  return typeof words === 'string' ? words : '';
}

/** How an item is drawn: 'live' (still going), 'ok', 'failed' or 'stopped'. */
export function activityTone(item) {
  if (LIVE.includes(item?.status)) return 'live';
  if (item?.status === 'failed') return 'failed';
  if (item?.status === 'stopped') return 'stopped';
  return 'ok';
}

/**
 * The person's own activity, for one castle's adapter (`box.call(path, init)` answering a
 * Response, as lib/box.js HttpAdapter does).
 *
 * `account()` says whose page this is right now: { boxUrl, personId }, or null when signed
 * out. It is asked before every read and again when an answer arrives, so a feed never
 * crosses from one account to the next.
 */
export function createMyActivity({ box, account, now = () => Date.now() }) {
  // One account's feed at a time: { key, limit, items, at }.
  let kept = null;
  let asking = null; // { key, limit, promise }
  let turn = 0; // goes up on every reset: an answer from before one is dropped

  const keyNow = () => {
    const who = typeof account === 'function' ? account() : account;
    return accountKey(who?.boxUrl, who?.personId);
  };

  /** Drops everything kept: at sign-out, and whenever the account changes. */
  function reset() {
    kept = null;
    asking = null;
    turn += 1;
  }

  /** What is kept for the account whose page this is, or null. Never another account's. */
  function cached() {
    const key = keyNow();
    if (!key || !kept) return null;
    if (kept.key !== key) {
      reset();
      return null;
    }
    return { items: kept.items.slice(), at: kept.at, limit: kept.limit };
  }

  /**
   * The feed, newest first. Asks the box unless what is kept is fresh enough (`force` always
   * asks). Signed out: an empty feed, and the box is not asked.
   * @returns {Promise<Array>}
   */
  async function load({ limit = DEFAULT_LIMIT, force = false, signal } = {}) {
    const key = keyNow();
    if (!key || signal?.aborted) {
      reset();
      return [];
    }
    if (kept && kept.key !== key) reset();
    const want = clampLimit(limit);
    if (!force && kept && kept.limit >= want && now() - kept.at < FRESH_MS) return kept.items.slice(0, want);
    if (!force && asking && asking.key === key && asking.limit >= want) return (await asking.promise).slice(0, want);
    const mine = turn;
    const promise = (async () => {
      const res = await box.call(`/my-activity?limit=${want}`, signal ? { signal } : {});
      const items = cleanFeed(await res.json(), want);
      // The account changed while the box was answering: this is the last person's, so it goes.
      if (signal?.aborted || mine !== turn || keyNow() !== key) return [];
      kept = { key, limit: want, items, at: now() };
      return items.slice();
    })();
    asking = { key, limit: want, promise };
    try {
      return await promise;
    } finally {
      if (asking?.promise === promise) asking = null;
    }
  }

  return { load, cached, reset };
}
