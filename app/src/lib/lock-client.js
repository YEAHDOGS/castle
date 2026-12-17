// Lock, from the app: every call the box has for the Owner's encrypted vault
// (castled/src/lock.rs, /api/v1/lock/*), in one place.
//
// What this keeps to:
// - A passphrase or a recovery key is handed to one call, sent, and let go. It is never put in
//   localStorage or sessionStorage, never in an address, never in an error, and never kept in
//   this module: nothing here outlives the call it was given to.
// - No name in Lock is ever in an address either: what a call is about goes in its body
//   (lock.rs `routes`), so nothing of it lands in a log or a history.
// - What Lock showed while it was open (its listing, the recovery key on the set-up page,
//   tickets to open files) lives in memory only, and wipeMemory() drops all of it: when the
//   page is left, when Lock is shut, and when the box says it is shut (423). An answer still on
//   its way then is not kept when it comes. What the page was handed is the page's to drop, and
//   a file saved, copied or pictured is out of reach of all of this.
// - The box's answers are told apart by status, so the page can act on them: 403 (not the
//   Owner, or a wrong passphrase or recovery key), 423 (Lock is shut on this device), 429 (too
//   many wrong tries: wait), 409 (set up already, not set up, a name that is taken, damage),
//   410 (the set-up ran out). Never 401, which is the app's own "signed out".

/** The first line of an upload is at most this long (lock.rs MAX_UPLOAD_LINE). */
export const MAX_UPLOAD_LINE = 64 * 1024;

/** What a refusal is, by the box's status. */
export const LOCK_ERRORS = Object.freeze({
  400: 'bad-input',
  403: 'forbidden',
  404: 'not-found',
  409: 'conflict',
  410: 'setup-expired',
  413: 'too-large',
  416: 'range',
  423: 'locked',
  429: 'wait',
});

const FALLBACK_WORDS = {
  forbidden: 'That is not right, or Locked is not yours to open.',
  locked: 'Locked is shut. Open it with your PIN.',
  wait: 'Too many wrong tries. Wait a little and try again.',
  conflict: 'Locked could not do that as things are.',
  'setup-expired': 'That set-up ran out. Start again.',
  'not-found': 'That is not in Locked.',
  'bad-input': 'Locked could not take that.',
  'too-large': 'That is too large to send this way.',
  range: 'That part of the file is not there.',
  'signed-out': 'You are signed out.',
  unreachable: 'The box cannot be reached.',
  failed: 'Locked could not do that. Try again.',
};

/** An Error from a Lock call: `kind` says what it was, `status` the box's status, `retryAfterSecs` how long to wait (429). */
export class LockError extends Error {
  constructor(kind, message, { status = 0, retryAfterSecs = 0 } = {}) {
    super(message || FALLBACK_WORDS[kind] || FALLBACK_WORDS.failed);
    this.name = 'LockError';
    this.kind = kind;
    this.status = status;
    this.retryAfterSecs = retryAfterSecs;
  }
}

/** Minutes the box said to wait ("try again in 3 min"), as seconds. 0 when it did not say. */
export function waitSeconds(message) {
  const said = /try again in (\d{1,4}) min/i.exec(typeof message === 'string' ? message : '');
  return said ? Number(said[1]) * 60 : 0;
}

/** Whatever a call threw, as a LockError. Nothing of what was sent is in it. */
export function toLockError(err) {
  if (err instanceof LockError) return err;
  if (err?.signedOut) return new LockError('signed-out', '', { status: 401 });
  if (err?.unreachable || err?.slow) return new LockError('unreachable', typeof err.message === 'string' ? err.message : '');
  const status = Number(err?.status) || 0;
  const kind = LOCK_ERRORS[status] || 'failed';
  // The box's own words when it gave any ("Box error 423" is the adapter's stand-in for none).
  // A bare "not found" says nothing to a person: this file's own sentence for it is used.
  const said = typeof err?.body?.error === 'string' ? err.body.error.slice(0, 300) : '';
  const words = /^not found\.?$/i.test(said.trim()) ? '' : said;
  return new LockError(kind, words, { status, retryAfterSecs: kind === 'wait' ? waitSeconds(words) || 60 : 0 });
}

const isText = (value) => typeof value === 'string';

function needText(value, what) {
  if (!isText(value) || !value) throw new LockError('bad-input', `${what} is missing.`);
  return value;
}

/** A path inside Lock as the box takes it: '' is the top; no leading or trailing slash. */
export function lockPath(path) {
  if (path == null) return '';
  if (!isText(path)) throw new LockError('bad-input', 'A path in Lock is text.');
  return path.replace(/\\/g, '/').split('/').filter((part) => part && part !== '.').join('/');
}

function bytesOf(data) {
  if (typeof Blob !== 'undefined' && data instanceof Blob) return data;
  if (data instanceof ArrayBuffer || ArrayBuffer.isView(data)) return data;
  if (isText(data)) return new TextEncoder().encode(data);
  throw new LockError('bad-input', 'An upload needs a file.');
}

/**
 * The body of an upload, exactly as lock.rs `upload` reads it: one line of JSON
 * (`{"path":"Papers/will.pdf","mime":"application/pdf"}`), one newline, then the file's own
 * bytes with nothing added. The name is in the body, so it is in no address and no header.
 * @param {string} path where it goes in Lock
 * @param {Blob | ArrayBuffer | ArrayBufferView | string} data the file
 * @param {string} [mime]
 * @returns {Blob}
 */
export function uploadBody(path, data, mime = '') {
  const where = lockPath(needText(path, 'Where the file goes'));
  if (!where) throw new LockError('bad-input', 'Where the file goes is missing.');
  const kind = isText(mime) && mime ? mime : (typeof Blob !== 'undefined' && data instanceof Blob && data.type) || '';
  // JSON.stringify never writes a raw newline (one in a name is written as \n), so the first
  // newline in the body is always the end of this line.
  const line = new TextEncoder().encode(`${JSON.stringify({ path: where, mime: kind })}\n`);
  if (line.length > MAX_UPLOAD_LINE) throw new LockError('bad-input', 'That name is too long for Lock.');
  return new Blob([line, bytesOf(data)], { type: 'application/octet-stream' });
}

/** Overwrites what a list or a byte array held, then empties it. */
function scrub(value) {
  if (Array.isArray(value)) {
    for (let i = 0; i < value.length; i += 1) value[i] = null;
    value.length = 0;
  } else if (ArrayBuffer.isView(value)) value.fill(0);
}

/**
 * Lock's calls, for one castle's adapter (`box.call(path, init)` answering a Response and
 * throwing an Error with `status` and `body`, as lib/box.js HttpAdapter does).
 *
 * Every method rejects with a LockError. `onLocked` is called when the box says Lock is shut
 * here (423), after what was in memory is wiped, so the page can go back to the passphrase.
 */
export function createLockClient({ box, onLocked = null } = {}) {
  if (!box || typeof box.call !== 'function') throw new TypeError('createLockClient needs a box to call');

  // What Lock showed while open. Memory only; wipeMemory() drops it all.
  const blobUrls = new Set();
  let wipes = 0; // how many times it was wiped: what was asked before the last one is not kept
  const memory = {
    status: null,
    listings: new Map(), // path -> items
    tickets: new Map(), // path -> { ticket, until }
    pending: null, // { pendingId, recoveryKey, recoveryFingerprint, expiresInSecs }: shown once
  };

  /** Drops everything Lock showed: for leaving the page, shutting Lock, and a 423. */
  function wipeMemory() {
    wipes += 1;
    for (const items of memory.listings.values()) scrub(items);
    memory.listings.clear();
    for (const held of memory.tickets.values()) held.ticket = '';
    memory.tickets.clear();
    if (memory.pending) {
      memory.pending.recoveryKey = '';
      memory.pending.pendingId = '';
    }
    memory.pending = null;
    memory.status = null;
    if (typeof URL !== 'undefined' && typeof URL.revokeObjectURL === 'function') {
      for (const u of blobUrls) URL.revokeObjectURL(u);
    }
    blobUrls.clear();
  }

  async function ask(path, init) {
    try {
      return await box.call(path, init);
    } catch (err) {
      const failure = toLockError(err);
      if (failure.kind === 'locked' || failure.kind === 'signed-out') {
        wipeMemory();
        if (failure.kind === 'locked') onLocked?.(failure);
      }
      throw failure;
    }
  }

  const post = (path, body) => ask(path, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  const read = async (res) => {
    try {
      return await res.json();
    } catch {
      throw new LockError('failed', 'The box gave an answer the app could not read.');
    }
  };

  /**
   * How Lock is: { setUp, unlocked, retryAfterSecs, pinDigits (0 for a passphrase), recoveryOnly,
   * onBigDrive, recoveryFingerprint, idleLeftSecs, longestLeftSecs, holds, waiting, moving }.
   */
  async function status() {
    const asked = wipes;
    const said = await read(await ask('/lock', {}));
    if (asked !== wipes) {
      // Shut here since it was asked: "open" is no longer so, and must not bring the page back.
      if (said?.unlocked === true) throw new LockError('locked');
      return said;
    }
    memory.status = said;
    if (said?.unlocked !== true && (memory.listings.size || memory.tickets.size || blobUrls.size)) {
      // It shut by itself (left unused, or its longest time passed).
      wipeMemory();
      memory.status = said;
    }
    return said;
  }

  /**
   * Starts setting Lock up with a passphrase. Answers { pendingId, recoveryKey,
   * recoveryFingerprint, expiresInSecs }: the recovery key is shown once, for the person to
   * write down, and typed back to confirmSetup. It is held in memory only until then.
   */
  async function beginSetup(passphrase) {
    const asked = wipes;
    const said = await read(await post('/lock/setup/begin', { passphrase: needText(passphrase, 'A passphrase') }));
    if (asked === wipes) memory.pending = said;
    return said;
  }

  /** Finishes setting up: the recovery key typed back. What was shown is then forgotten. */
  async function confirmSetup(pendingId, recoveryKey) {
    await post('/lock/setup/confirm', { pendingId: needText(pendingId, 'The set-up'), recoveryKey: needText(recoveryKey, 'The recovery key') });
    if (memory.pending) memory.pending.recoveryKey = '';
    memory.pending = null;
  }

  /** Opens Lock on this device. Answers its status. A wrong passphrase is a 403; too many, a 429. */
  async function unlock(passphrase) {
    const asked = wipes;
    const said = await read(await post('/lock/unlock', { passphrase: needText(passphrase, 'A passphrase') }));
    if (asked === wipes) memory.status = said;
    return said;
  }

  /** Sets a new passphrase with the recovery key. Lock stays shut: it is opened with the new one. */
  async function recover(recoveryKey, passphrase) {
    // A PIN is sent the same way: the box tells them apart.
    await post('/lock/recover', { recoveryKey: needText(recoveryKey, 'The recovery key'), passphrase: needText(passphrase, 'A new passphrase') });
    wipeMemory();
  }

  /** Another PIN or passphrase, by the one there is. This device stays as it is; every other one is shut. */
  async function change(passphrase, next) {
    await post('/lock/change', { passphrase: needText(passphrase, 'Your PIN'), next: needText(next, 'A new PIN') });
  }

  /** Starts moving in what waits on the castle's own drives. Answers the status; `moving` in it says how it goes. */
  async function moveIn() {
    const asked = wipes;
    const said = await read(await post('/lock/move-in', {}));
    if (asked === wipes) memory.status = said;
    return said;
  }

  /**
   * Shuts Lock on this device (`all`: on every device). What it showed is dropped here first,
   * so it is gone even when the box cannot be told.
   */
  async function close({ all = false } = {}) {
    wipeMemory();
    await post('/lock/close', { all: all === true });
  }

  /** What is in a folder of Lock ('' is the top): [{ name, path, kind, entryId, mime, size, created, modified }]. */
  async function list(path = '') {
    const where = lockPath(path);
    const asked = wipes;
    const items = await read(await post('/lock/list', { path: where }));
    // Names that come after it was shut are neither kept nor shown.
    if (asked !== wipes) {
      scrub(items);
      throw new LockError('locked');
    }
    if (!Array.isArray(items)) throw new LockError('failed', 'The box gave an answer the app could not read.');
    // Its own copy: wiping what is kept here never empties a list the page was handed.
    memory.listings.set(where, items.slice());
    return items;
  }

  // A change inside Lock: every listing kept may show what is no longer so.
  const changed = () => {
    for (const items of memory.listings.values()) scrub(items);
    memory.listings.clear();
    for (const held of memory.tickets.values()) held.ticket = '';
    memory.tickets.clear();
  };

  async function mkdir(path) {
    await post('/lock/mkdir', { path: lockPath(needText(path, 'The folder')) });
    changed();
  }

  /**
   * Puts a file into Lock. Answers { entryId, size, sha256 }: the SHA-256 of what the box
   * kept, to check the original against before it is removed.
   */
  async function upload(path, data, { mime = '', signal } = {}) {
    const body = uploadBody(path, data, mime);
    const res = await ask('/lock/upload', { method: 'PUT', headers: { 'Content-Type': 'application/octet-stream' }, body, ...(signal ? { signal } : {}) });
    changed();
    return read(res);
  }

  async function rename(from, to) {
    await post('/lock/rename', { from: lockPath(needText(from, 'What to rename')), to: lockPath(needText(to, 'Its new name')) });
    changed();
  }

  /** Removes a file, or a folder and everything in it. Answers { files }: how many files went. */
  async function remove(path) {
    const where = lockPath(needText(path, 'What to delete'));
    if (!where) throw new LockError('bad-input', 'What to delete is missing.');
    const said = await read(await post('/lock/delete', { path: where }));
    changed();
    return said;
  }

  /** Opens every file to check it: { files, bytes, damaged: [paths], strays }. */
  async function verify() {
    return read(await post('/lock/verify', {}));
  }

  /**
   * A ticket that opens one file for a short while: { ticket, expiresInSecs, url }. `url` is
   * the address to show or save it from (`download`: save rather than show). The ticket is the
   * permission, so it is kept in memory only, and gone at wipeMemory().
   */
  async function ticket(path, { download = false } = {}) {
    const where = lockPath(needText(path, 'The file'));
    const asked = wipes;
    const said = await read(await post('/lock/ticket', { path: where }));
    if (!isText(said?.ticket) || !said.ticket) throw new LockError('failed', 'The box gave no ticket.');
    if (asked === wipes) memory.tickets.set(where, { ticket: said.ticket, until: Date.now() + (Number(said.expiresInSecs) || 0) * 1000 });
    return { ...said, url: openUrl(said.ticket, { download }) };
  }

  /** Where a ticket opens its file. The ticket is the only thing in the address: no name. */
  function openUrl(ticketId, { download = false } = {}) {
    const raw = String(box.url || '');
    let end = raw.length;
    while (end > 0 && raw.charCodeAt(end - 1) === 47) end -= 1;
    const base = `${raw.slice(0, end)}${box.apiBase || '/api/v1'}`;
    return `${base}/lock/open/${encodeURIComponent(needText(ticketId, 'The ticket'))}${download ? '?download=true' : ''}`;
  }

  /**
   * Opens a ticketed file through box.call (stays inside the E2E sealed channel over the door).
   * `url` is '' when Lock was shut here meanwhile: an address made then would never be revoked.
   */
  async function openBlob(ticketId, { download = false, signal } = {}) {
    const path = `/lock/open/${encodeURIComponent(needText(ticketId, 'The ticket'))}${download ? '?download=true' : ''}`;
    const asked = wipes;
    const res = await ask(path, signal ? { signal } : {});
    const blob = await res.blob();
    const mime = res.headers?.get?.('content-type') || blob.type || '';
    let url = '';
    if (asked === wipes && typeof URL !== 'undefined' && typeof URL.createObjectURL === 'function') {
      url = URL.createObjectURL(blob);
      blobUrls.add(url);
    }
    return { blob, mime, url };
  }

  /** What is in memory right now, for the page (copies; never the passphrase, which is nowhere). */
  function remembered() {
    return {
      status: memory.status,
      listings: memory.listings.size,
      tickets: memory.tickets.size,
      pendingSetup: !!memory.pending,
    };
  }

  /** The listing kept for a folder, or null: so going back up a folder does not ask the box again. */
  function cachedList(path = '') {
    const items = memory.listings.get(lockPath(path));
    return items ? items.slice() : null;
  }

  return {
    status,
    beginSetup,
    confirmSetup,
    unlock,
    recover,
    change,
    moveIn,
    close,
    list,
    mkdir,
    upload,
    rename,
    delete: remove,
    remove,
    verify,
    ticket,
    openUrl,
    openBlob,
    cachedList,
    remembered,
    wipeMemory,
  };
}
