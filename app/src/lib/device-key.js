// This device's own key, and what it signs with it (castled/src/door/devices.rs,
// notes/zero-trust.md "Devices").
//
// castle.dogs.red carries every call to a castle, so a castle's box takes its word for
// nothing: a device comes in only when the box itself was told to allow that device, and
// every call after that is signed here. The key is a P-256 pair made on the device, kept in
// IndexedDB as a CryptoKey that cannot be exported: nothing, this code included, can read
// the private half. Only sign() leaves this module.
//
// Used by the apps (lib/cloud.js, lib/box.js), by castle.dogs.red's own entry page
// (accounts/lib/door-entry.js) and by the worker that signs an app page's calls
// (accounts/lib/device-worker.js): scripts/build-site.mjs copies this file as it is, so it
// imports nothing.
//
//   deviceKey() -> { publicKey, sign(bytes) }
//     publicKey: 65 bytes, uncompressed (04 || X || Y), lowercase hex
//     sign: ECDSA with SHA-256, 64 bytes (r || s), lowercase hex

const utf8 = (text) => new TextEncoder().encode(text);
const hex = (bytes) => Array.from(new Uint8Array(bytes), (b) => b.toString(16).padStart(2, '0')).join('');
const sha256 = async (bytes) => hex(await crypto.subtle.digest('SHA-256', bytes));
const request = (op) =>
  new Promise((resolve, reject) => {
    op.onsuccess = () => resolve(op.result);
    op.onerror = () => reject(op.error);
  });

const DB = 'castle-device-v1';
const KEYS = 'keys';
const TIME_HEADER = 'X-Castle-Time';
const PROOF_HEADER = 'Castle-Proof';
/** A box that approves devices says so on every answer; one from before does not. */
export const DEVICES_HEADER = 'X-Castle-Devices';
/**
 * Kept in place of a session id for a castle whose box is from before device approval: it
 * gives a session for the ticket alone and knows no signatures, so calls go as they always
 * did. The first time that box says it approves devices, this device signs in the new way.
 */
export const LEGACY = 'legacy';

let opened;
function db() {
  if (!opened) {
    const open = indexedDB.open(DB, 1);
    open.onupgradeneeded = () => open.result.createObjectStore(KEYS);
    opened = request(open).catch((error) => {
      opened = undefined;
      throw error;
    });
  }
  return opened;
}

async function write(name, value, onlyIfMissing = false) {
  const tx = (await db()).transaction(KEYS, 'readwrite');
  const store = tx.objectStore(KEYS);
  const done = new Promise((resolve, reject) => {
    tx.oncomplete = resolve;
    tx.onabort = () => reject(tx.error);
    tx.onerror = () => reject(tx.error);
  });
  if (onlyIfMissing) {
    // Two tabs opened at once on a new device end up with the one same key.
    const read = store.get(name);
    read.onsuccess = () => {
      if (!read.result) store.add(value, name);
    };
  } else store.put(value, name);
  await done;
}

async function read(name) {
  return request((await db()).transaction(KEYS).objectStore(KEYS).get(name));
}

/** Where this device keeps what it must remember: IndexedDB, or what a test hands in. */
const kept = { read, write };

async function load() {
  let pair = await kept.read('device');
  if (!pair) {
    const made = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign', 'verify']);
    await kept.write('device', made, true);
    pair = await kept.read('device');
  }
  if (!pair?.privateKey || pair.privateKey.extractable) throw new Error('This device could not keep a key of its own');
  return {
    publicKey: hex(await crypto.subtle.exportKey('raw', pair.publicKey)),
    sign: async (bytes) => hex(await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, pair.privateKey, bytes)),
  };
}

let current;
/** This device's key: made the first time, the same one ever after. */
export function deviceKey() {
  return (current ??= load().catch((error) => {
    current = undefined;
    throw error;
  }));
}

/** Whether this device can keep a key at all (a very old browser, or storage blocked, cannot). */
export const canKeepKey = () => typeof indexedDB !== 'undefined' && !!globalThis.crypto?.subtle;

const CODE_ABC = '0123456789ABCDEFGHJKMNPQRSTVWXYZ';
/**
 * What a person compares between this device and the prompt on the castle: 80 bits of
 * SHA-256("castle-device-key\n" || the key in hex), Crockford base32, four groups of four
 * (castled/src/door/devices.rs `code_of`). Too many to find another key with the same code
 * while a request waits.
 */
export async function deviceCode(key) {
  const h = new Uint8Array(await crypto.subtle.digest('SHA-256', utf8(`castle-device-key\n${key.publicKey}`)));
  let bits = 0n;
  for (const b of h.slice(0, 10)) bits = (bits << 8n) | BigInt(b);
  let out = '';
  for (let i = 0; i < 16; i++) {
    if (i && i % 4 === 0) out += '-';
    out += CODE_ABC[Number((bits >> BigInt(75 - 5 * i)) & 31n)];
  }
  return out;
}

/**
 * Signs this device in at a castle's door: asks for a challenge, signs it, sends the proof.
 * `fields`: { mode: 'app' | 'browser' | 'join' | 'migrate', t?, next?, device? }.
 * `post(path, body)` sends JSON to the door's `/api/v1` and answers the parsed JSON.
 * Answers the door's own answer ({ sessionId, session?, ... }), or { pending: true, code }
 * when the device waits to be allowed. From a box that is too old to ask, the answer is its
 * session with `sessionId: LEGACY`.
 */
export async function proveDevice(base, fields, post, getKey = deviceKey) {
  const key = await getKey();
  const first = await post('/enter', { ...fields, publicKey: key.publicKey });
  // A box from before device approval answers an app's ticket with the session itself.
  if (first && typeof first.session === 'string' && first.session && !first.nonce) return { ...first, sessionId: LEGACY };
  const nonce = first?.nonce;
  if (typeof nonce !== 'string' || !/^[a-f0-9]{64}$/.test(nonce)) throw new Error('The castle gave no challenge');
  const castle = new URL(base).pathname.replace(/^\/|\/$/g, '');
  const ticket = await sha256(utf8(fields.t || ''));
  const signature = await key.sign(utf8(['castle-device-v1', castle, fields.mode, ticket, key.publicKey, nonce].join('\n')));
  const answer = await post('/prove', { nonce, signature });
  if (answer?.pending) return { pending: true, code: await deviceCode(key) };
  if (!answer?.sessionId) throw new Error('The castle gave no session');
  return answer;
}

// A session's id is no secret (the box lists it); the session itself never goes in here.
// A browser's is a cookie this code cannot read, so there is one per castle; the app's are
// told apart by a hash of the session.
async function slot(base, secret) {
  return `session:${base}:${secret ? await sha256(utf8(secret)) : 'cookie'}`;
}

/** How far the castle's clock is from this device's, in seconds, by castle. */
const ahead = new Map();
const nowFor = (base) => Math.floor(Date.now() / 1000) + (ahead.get(base) || 0);
function learnTime(base, boxSeconds) {
  const told = Number(boxSeconds);
  if (Number.isFinite(told) && told > 0) ahead.set(base, Math.round(told - Date.now() / 1000));
}

/** After a sign-in: remembers which session this device's calls are signed for. */
export async function rememberDevice(base, answer) {
  learnTime(base, answer.now);
  await kept.write(await slot(base, answer.session), answer.sessionId);
}

/** Whether this device signed in at `base` before (and so has a session to sign for). */
export async function knownSession(base, secret = '') {
  try {
    return !!(await kept.read(await slot(base, secret)));
  } catch {
    return false;
  }
}

/** Signing out: the session's id is forgotten with it. */
export async function forgetDevice(base, secret = '') {
  try {
    const tx = (await db()).transaction(KEYS, 'readwrite');
    tx.objectStore(KEYS).delete(await slot(base, secret));
  } catch {
    /* nothing kept */
  }
}

async function bodyBytes(body) {
  if (body == null) return new Uint8Array();
  if (typeof body === 'string') return utf8(body);
  if (typeof Blob !== 'undefined' && body instanceof Blob) return body.arrayBuffer();
  if (body instanceof ArrayBuffer || ArrayBuffer.isView(body)) return body;
  if (typeof URLSearchParams !== 'undefined' && body instanceof URLSearchParams) return utf8(body.toString());
  throw new Error('This kind of upload cannot be signed');
}

/**
 * `Castle-Proof` for one call: `<secs>.<nonce>.<sha256(body)>.<signature>`, the signature over
 * `castle-request-v1\n<session id>\n<secs>\n<nonce>\n<METHOD>\n<path?query>\n<sha256(body)>`.
 */
export async function requestProof(key, sessionId, url, method, body, at = Math.floor(Date.now() / 1000)) {
  const nonce = hex(crypto.getRandomValues(new Uint8Array(16)));
  const digest = await sha256(await bodyBytes(body));
  const target = new URL(url);
  const signed = ['castle-request-v1', sessionId, at, nonce, String(method).toUpperCase(), target.pathname + target.search, digest].join('\n');
  return [at, nonce, digest, await key.sign(utf8(signed))].join('.');
}

const migrating = new Map();
/** The session id this device signs for at `base`: remembered from the sign-in. */
async function binding(base, secret, fetcher, getKey, store) {
  const name = await slot(base, secret);
  const known = await store.read(name);
  if (known) return known;
  // A member's session from before devices were approved keeps this device, once
  // (devices.rs "migrate"). Anything else is told to sign in again.
  if (!migrating.has(name)) {
    const post = async (path, body) => {
      const res = await fetcher(`${base}/api/v1${path}`, {
        method: 'POST',
        credentials: secret ? 'omit' : 'same-origin',
        cache: 'no-store',
        headers: { 'Content-Type': 'application/json', ...(secret ? { Authorization: `Bearer ${secret}` } : {}) },
        body: JSON.stringify(body),
      });
      if (!res.ok) throw Object.assign(new Error('This session has ended'), { status: res.status });
      return res.json();
    };
    const keep = async () => {
      const answer = await proveDevice(base, { mode: 'migrate' }, post, getKey);
      if (answer.pending) throw Object.assign(new Error('This session has ended'), { status: 401 });
      learnTime(base, answer.now);
      await store.write(name, answer.sessionId);
      return answer.sessionId;
    };
    migrating.set(
      name,
      keep().finally(() => migrating.delete(name)),
    );
  }
  return migrating.get(name);
}

/**
 * fetch(), for a call through a castle's door: adds `Castle-Proof`. `base` is the door
 * (https://castle.dogs.red/<castle>); the session is the call's own bearer, or the browser's
 * cookie. A call this device cannot sign answers 401, as a session that ended does.
 * `deps` is for tests: { getKey, store: { read, write } }.
 */
export async function doorFetch(base, url, init = {}, fetcher = fetch, deps = {}) {
  const getKey = deps.getKey || deviceKey;
  const headers = new Headers(init.headers);
  const secret = (headers.get('Authorization') || '').replace(/^Bearer /, '');
  let id;
  let key;
  try {
    id = await binding(base, secret, fetcher, getKey, deps.store || kept);
    key = await getKey();
  } catch (error) {
    if (error?.name === 'AbortError') throw error;
    return new Response(JSON.stringify({ error: 'signed out: connect to this box again' }), { status: 401, headers: { 'Content-Type': 'application/json' } });
  }
  if (id === LEGACY) {
    const res = await fetcher(url, init);
    // Still that old box, or it let the call through: nothing more to do.
    if (res.status !== 401 || !res.headers.get(DEVICES_HEADER)) return res;
    // The box was updated: it wants this device's own proof now. A member's session keeps
    // the device (once); anyone else's has ended, and they sign in again.
    try {
      await (deps.store || kept).write(await slot(base, secret), undefined);
      id = await binding(base, secret, fetcher, getKey, deps.store || kept);
    } catch (error) {
      if (error?.name === 'AbortError') throw error;
      return res;
    }
  }
  const method = init.method || 'GET';
  const send = async () => {
    headers.set(PROOF_HEADER, await requestProof(key, id, url, method, init.body, nowFor(base)));
    return fetcher(url, { ...init, headers });
  };
  const res = await send();
  // This device's clock is off: the castle said what time it has. Sign once more with that.
  const told = res.status === 401 ? res.headers.get(TIME_HEADER) : null;
  if (!told) return res;
  learnTime(base, told);
  return send();
}
