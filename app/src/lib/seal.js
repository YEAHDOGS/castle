// The sealed channel, app side: end-to-end encryption between this app and a castle's box,
// so castle.dogs.red only carries ciphertext (notes/zero-trust.md, "The channel"). The box
// side is castled/src/door/seal.rs; both follow castled/src/door/seal-vectors.json.
//
// WebCrypto only (P-256 ECDH and ECDSA, HKDF-SHA256, AES-256-GCM): the same in the desktop
// app, the Android app and a browser.
//
//   handshake  POST <door>/api/v1/seal/hello  [1][app ephemeral 65][nonce 32]
//              <- [1][box identity 65][box ephemeral 65][sid 16][ECDSA(identity, th) 64]
//   exchange   POST <door>/api/v1/seal        [1][sid 16][n u64][records...]
//              <- [1][records...]
//   record     [length u32][AES-256-GCM(data || flag)], nonce = iv XOR seq, flag 1 = last
//   first record of each side: the head, JSON { m, p, h, d? } / { s, h }
//
// The box's identity key is pinned per castle. A pin heard straight from the box (this
// computer, the home network, the tailnet: `pinFromHello`) or checked by its code is
// `verified`; one first seen through castle.dogs.red is kept but not verified, and Settings
// says so. A pinned key that changes stops everything: no fallback, no plain requests.

const enc = new TextEncoder();
const dec = new TextDecoder();
export const VERSION = 1;
const LABEL = enc.encode('castle-seal-v1');
export const MAX_RECORD = 64 * 1024;
const TAG = 16;
const MAX_CIPHER = MAX_RECORD + 1 + TAG;
const PUBLIC_LEN = 65;
const SID_LEN = 16;
const SIG_LEN = 64;
const REPLY_LEN = 1 + PUBLIC_LEN + PUBLIC_LEN + SID_LEN + SIG_LEN;
const OLD_FOR_MS = 10 * 60_000;

export const CHANGED =
  "This castle's key changed. Someone may be in the way: don't continue unless its owner changed the box. Check its code in Settings.";
const ALTERED = "The castle's answer was changed on the way. Try again.";

const subtle = () => globalThis.crypto.subtle;

/** An address without the slashes at its end (no regex: a long run of them stays quick). */
function trimSlashes(s) {
  let end = s.length;
  while (end > 0 && s[end - 1] === '/') end--;
  return s.slice(0, end);
}

export class SealError extends Error {
  constructor(message, kind) {
    super(message);
    this.kind = kind; // 'changed' | 'altered' | 'refused' | 'old'
  }
}

// ---- bytes ----

export function concat(...parts) {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

export const hex = (bytes) => Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
export function unhex(s) {
  if (typeof s !== 'string' || s.length % 2 || /[^0-9a-f]/i.test(s)) throw new Error('not hex');
  return Uint8Array.from(s.match(/../g) || [], (h) => parseInt(h, 16));
}

const u64 = (n) => {
  const b = new Uint8Array(8);
  new DataView(b.buffer).setBigUint64(0, BigInt(n));
  return b;
};

const equal = (a, b) => a.length === b.length && a.every((x, i) => x === b[i]);

// ---- primitives (pinned by seal-vectors.json) ----

export async function sha256(...parts) {
  return new Uint8Array(await subtle().digest('SHA-256', concat(...parts)));
}

/** HKDF-SHA256, extract then expand (RFC 5869). */
export async function hkdf(salt, ikm, info, bytes) {
  const base = await subtle().importKey('raw', ikm, 'HKDF', false, ['deriveBits']);
  return new Uint8Array(await subtle().deriveBits({ name: 'HKDF', hash: 'SHA-256', salt, info }, base, bytes * 8));
}

export function transcript(castle, identity, ce, cn, be, sid) {
  const name = enc.encode(castle).slice(0, 255);
  return sha256(LABEL, enc.encode('\n'), Uint8Array.of(name.length), name, identity, ce, cn, be, sid);
}

export async function sessionSecrets(shared, th) {
  return {
    c2s: await hkdf(th, shared, concat(LABEL, enc.encode(' c2s')), 32),
    s2c: await hkdf(th, shared, concat(LABEL, enc.encode(' s2c')), 32),
  };
}

/** One direction of exchange `n`: { key (raw 32), iv (12) }. `dir`: 'req' or 'res'. */
export async function exchangeKey(secret, th, dir, n) {
  const okm = await hkdf(th, secret, concat(LABEL, enc.encode(` ${dir}`), u64(n)), 44);
  return { key: okm.slice(0, 32), iv: okm.slice(32) };
}

export const deviceMessage = (th) => sha256(LABEL, enc.encode(' device\n'), th);

const ABC = '0123456789ABCDEFGHJKMNPQRSTVWXYZ';
/** The code a person compares: 80 bits of SHA-256("castle-seal-key\n" || key), base32. */
export async function codeOf(publicKey) {
  const h = await sha256(enc.encode('castle-seal-key\n'), publicKey);
  let bits = 0n;
  for (const b of h.slice(0, 10)) bits = (bits << 8n) | BigInt(b);
  let out = '';
  for (let i = 0; i < 16; i++) {
    if (i && i % 4 === 0) out += '-';
    out += ABC[Number((bits >> BigInt(75 - 5 * i)) & 31n)];
  }
  return out;
}

const nonceOf = (iv, seq) => {
  const n = iv.slice();
  const s = u64(seq);
  for (let i = 0; i < 8; i++) n[4 + i] ^= s[i];
  return n;
};

const aesKey = (raw, use) => subtle().importKey('raw', raw, 'AES-GCM', false, [use]);

export class Sealer {
  constructor(key, iv) {
    this.key = aesKey(key, 'encrypt');
    this.iv = iv;
    this.seq = 0;
    this.done = false;
  }

  async record(data, last) {
    if (data.length > MAX_RECORD || this.done) throw new Error('record too large, or after the last');
    const seq = this.seq++;
    this.done = last;
    const ct = new Uint8Array(await subtle().encrypt({ name: 'AES-GCM', iv: nonceOf(this.iv, seq) }, await this.key, concat(data, Uint8Array.of(last ? 1 : 0))));
    const out = new Uint8Array(4 + ct.length);
    new DataView(out.buffer).setUint32(0, ct.length);
    out.set(ct, 4);
    return out;
  }

  /** Any amount, cut into records. */
  async records(data, last) {
    if (!data.length) return last ? [await this.record(data, true)] : [];
    const out = [];
    for (let at = 0; at < data.length; at += MAX_RECORD) {
      const piece = data.subarray(at, Math.min(at + MAX_RECORD, data.length));
      out.push(await this.record(piece, last && at + MAX_RECORD >= data.length));
    }
    return out;
  }
}

export class Opener {
  constructor(key, iv) {
    this.key = aesKey(key, 'decrypt');
    this.iv = iv;
    this.seq = 0;
    this.buf = new Uint8Array(0);
    this.done = false;
  }

  push(bytes) {
    this.buf = this.buf.length ? concat(this.buf, bytes) : bytes.slice();
  }

  get pending() {
    return this.buf.length;
  }

  /** The next whole record { data, last }, or null until more bytes come. Throws on forgery. */
  async next() {
    if (!this.buf.length) return null;
    if (this.done) throw new SealError(ALTERED, 'altered');
    if (this.buf.length < 4) return null;
    const len = new DataView(this.buf.buffer, this.buf.byteOffset, 4).getUint32(0);
    if (len < 1 + TAG || len > MAX_CIPHER) throw new SealError(ALTERED, 'altered');
    if (this.buf.length < 4 + len) return null;
    const ct = this.buf.slice(4, 4 + len);
    this.buf = this.buf.subarray(4 + len);
    let plain;
    try {
      plain = new Uint8Array(await subtle().decrypt({ name: 'AES-GCM', iv: nonceOf(this.iv, this.seq) }, await this.key, ct));
    } catch {
      throw new SealError(ALTERED, 'altered');
    }
    this.seq++;
    const flag = plain[plain.length - 1];
    if (flag > 1) throw new SealError(ALTERED, 'altered');
    this.done = flag === 1;
    return { data: plain.subarray(0, plain.length - 1), last: this.done };
  }
}

// ---- pins ----

/** A pin store: { get(castle) -> { key, verified } | null, set(castle, pin) }. */
export function memoryPins() {
  const kept = new Map();
  return { get: async (c) => kept.get(c) || null, set: async (c, pin) => void kept.set(c, pin), all: async () => Object.fromEntries(kept) };
}

/** Pins kept in IndexedDB (localStorage where it is missing). */
export function browserPins() {
  const LS = 'castle-seal-pins-v1';
  const fromLs = () => {
    try {
      return JSON.parse(localStorage.getItem(LS) || '{}') || {};
    } catch {
      return {};
    }
  };
  let db = null;
  const open = () =>
    (db ||= new Promise((resolve) => {
      try {
        const req = indexedDB.open('castle-seal', 1);
        req.onupgradeneeded = () => req.result.createObjectStore('pins');
        req.onsuccess = () => resolve(req.result);
        req.onerror = () => resolve(null);
      } catch {
        resolve(null);
      }
    }));
  const tx = async (mode, run) => {
    const d = await open();
    if (!d) return undefined;
    return new Promise((resolve) => {
      const store = d.transaction('pins', mode).objectStore('pins');
      const req = run(store);
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => resolve(undefined);
    });
  };
  return {
    async get(castle) {
      const got = typeof indexedDB === 'undefined' ? undefined : await tx('readonly', (s) => s.get(castle));
      return got || fromLs()[castle] || null;
    },
    async set(castle, pin) {
      if (typeof indexedDB !== 'undefined') await tx('readwrite', (s) => s.put(pin, castle));
      // Kept in both: a webview that loses one still knows the key.
      try {
        localStorage.setItem(LS, JSON.stringify({ ...fromLs(), [castle]: pin }));
      } catch {
        /* storage blocked */
      }
    },
    async all() {
      return fromLs();
    },
  };
}

let defaultPins = null;
export const pins = () => (defaultPins ||= typeof localStorage === 'undefined' && typeof indexedDB === 'undefined' ? memoryPins() : browserPins());

/**
 * The box said who it is straight to this device (not through castle.dogs.red): its /hello
 * `seal` ({ castle, key, code }). The key is pinned as checked. A different key than the one
 * pinned is kept too: this is the box itself speaking.
 */
export async function pinFromHello(seal, store = pins()) {
  if (!seal?.castle || typeof seal.key !== 'string' || seal.key.length !== PUBLIC_LEN * 2) return false;
  await store.set(seal.castle, { key: seal.key.toLowerCase(), verified: true, at: Date.now() });
  return true;
}

/** The person typed the code the box shows: pins `key` as checked when it matches. */
export async function checkCode(castle, typed, store = pins()) {
  const pin = await store.get(castle);
  if (!pin) return false;
  const want = await codeOf(unhex(pin.key));
  const clean = (s) => String(s || '').toUpperCase().replace(/[^0-9A-Z]/g, '').replace(/O/g, '0').replace(/[IL]/g, '1');
  if (clean(typed) !== clean(want)) return false;
  await store.set(castle, { ...pin, verified: true, at: Date.now() });
  return true;
}

// ---- the channel ----

const bodyBytes = async (body) => {
  if (body == null) return { bytes: null, type: '' };
  if (typeof body === 'string') return { bytes: enc.encode(body), type: 'text/plain;charset=UTF-8' };
  if (body instanceof Uint8Array) return { bytes: body, type: '' };
  if (body instanceof ArrayBuffer) return { bytes: new Uint8Array(body), type: '' };
  if (ArrayBuffer.isView(body)) return { bytes: new Uint8Array(body.buffer, body.byteOffset, body.byteLength), type: '' };
  if (typeof Blob !== 'undefined' && body instanceof Blob) return { blob: body, type: body.type || '' };
  if (typeof URLSearchParams !== 'undefined' && body instanceof URLSearchParams) return { bytes: enc.encode(body.toString()), type: 'application/x-www-form-urlencoded;charset=UTF-8' };
  throw new Error('This kind of body cannot go through the sealed channel');
};

const headerPairs = (headers) => {
  if (!headers) return [];
  if (typeof Headers !== 'undefined' && headers instanceof Headers) return [...headers.entries()];
  if (Array.isArray(headers)) return headers.map(([k, v]) => [String(k), String(v)]);
  return Object.entries(headers)
    .filter(([, v]) => v != null)
    .map(([k, v]) => [k, String(v)]);
};

const NULL_BODY = new Set([101, 204, 205, 304]);

/**
 * A sealed channel to one castle's door (`base`: https://castle.dogs.red/<castle>).
 * `fetch(url, init)` works like the browser's: the request and its answer travel sealed.
 *
 * Options: `fetch` (the real one), `pins` (a pin store), `device` (async () => the device key
 * of device-key.js: { publicKey, sign }), `cookie` (true in a browser at castle.dogs.red: the
 * door cookie rides outside, as the web app cannot read it).
 */
export class Channel {
  constructor({ base, castle, fetch: fetcher = (...a) => globalThis.fetch(...a), pins: store = pins(), device = null, cookie = false } = {}) {
    this.base = trimSlashes(String(base));
    this.castle = castle || new URL(this.base).pathname.split('/')[1] || '';
    this.realFetch = fetcher;
    this.pins = store;
    this.device = device;
    this.cookie = cookie;
    this.session = null;
    /** The box answered the channel at least once in this run: never go back to plain. */
    this.sealedOnce = false;
    this.oldUntil = 0;
  }

  /** A new session: checks the box's signature and its pinned key. */
  async handshake() {
    const pair = await subtle().generateKey({ name: 'ECDH', namedCurve: 'P-256' }, false, ['deriveBits']);
    const ce = new Uint8Array(await subtle().exportKey('raw', pair.publicKey));
    const cn = globalThis.crypto.getRandomValues(new Uint8Array(32));
    let res;
    try {
      res = await this.realFetch(`${this.base}/api/v1/seal/hello`, {
        method: 'POST',
        body: concat(Uint8Array.of(VERSION), ce, cn),
        cache: 'no-store',
        credentials: 'omit',
      });
    } catch (err) {
      throw Object.assign(new Error("Can't reach the box"), { cause: err, offline: true });
    }
    const pin = await this.pins.get(this.castle);
    if (res.status === 404 || res.status === 405) {
      // A box from before the channel. Only while nothing was ever pinned for it: a pinned
      // castle that "forgets" the channel is someone in the way.
      if (pin || this.sealedOnce) throw new SealError(CHANGED, 'changed');
      // Asked again in a while: the box may be updated meanwhile.
      this.oldUntil = Date.now() + OLD_FOR_MS;
      throw new SealError('This castle is too old for the sealed channel', 'old');
    }
    if (!res.ok) return { plain: res };
    const reply = new Uint8Array(await res.arrayBuffer());
    if (reply.length !== REPLY_LEN || reply[0] !== VERSION) throw new SealError(ALTERED, 'altered');
    const identity = reply.subarray(1, 66);
    const be = reply.subarray(66, 131);
    const sid = reply.slice(131, 147);
    const sig = reply.subarray(147);
    if (pin && pin.key !== hex(identity)) throw new SealError(CHANGED, 'changed');
    const th = await transcript(this.castle, identity, ce, cn, be, sid);
    const boxKey = await subtle().importKey('raw', identity, { name: 'ECDSA', namedCurve: 'P-256' }, false, ['verify']);
    if (!(await subtle().verify({ name: 'ECDSA', hash: 'SHA-256' }, boxKey, sig, th))) throw new SealError(ALTERED, 'altered');
    const peer = await subtle().importKey('raw', be, { name: 'ECDH', namedCurve: 'P-256' }, false, []);
    const shared = new Uint8Array(await subtle().deriveBits({ name: 'ECDH', public: peer }, pair.privateKey, 256));
    const { c2s, s2c } = await sessionSecrets(shared, th);
    // First time this device meets the castle through castle.dogs.red: kept, not yet checked.
    if (!pin) await this.pins.set(this.castle, { key: hex(identity), verified: false, at: Date.now() });
    this.sealedOnce = true;
    return { sid, th, c2s, s2c, n: 0, proved: false };
  }

  async ensure() {
    if (this.oldUntil > Date.now()) throw new SealError('This castle is too old for the sealed channel', 'old');
    if (!this.session) {
      const making = this.handshake();
      this.session = making;
      making.catch(() => {
        if (this.session === making) this.session = null;
      });
    }
    const s = await this.session;
    // castle.dogs.red's own answer (box offline, today's share used): handed back, not kept.
    if (s.plain) this.session = null;
    return s;
  }

  /** The device's proof for the first request of a session: { k, s }, or null. */
  async proof(s) {
    if (!this.device || s.proved) return null;
    try {
      const key = await this.device();
      if (!key?.publicKey || typeof key.sign !== 'function') return null;
      const sig = await key.sign(await deviceMessage(s.th));
      s.proved = true;
      return { k: key.publicKey, s: sig };
    } catch {
      return null;
    }
  }

  async fetch(input, init = {}) {
    const url = new URL(typeof input === 'string' ? input : input.url, `${this.base}/`);
    const path = `${url.pathname}${url.search}`;
    if (!path.startsWith(`/${this.castle}/`)) throw new Error('Only this castle is reached through its channel');
    const method = String(init.method || 'GET').toUpperCase();
    const given = await bodyBytes(init.body);
    const h = headerPairs(init.headers);
    const has = (name) => h.some(([k]) => k.toLowerCase() === name);
    if (given.type && !has('content-type')) h.push(['content-type', given.type]);
    const size = given.blob ? given.blob.size : given.bytes?.length;
    if (size != null && !has('content-length')) h.push(['content-length', String(size)]);
    for (let tries = 0; ; tries++) {
      const s = await this.ensure();
      if (s.plain) return s.plain;
      const n = ++s.n;
      const head = { m: method, p: path, h };
      const d = await this.proof(s);
      if (d) head.d = d;
      const { key, iv } = await exchangeKey(s.c2s, s.th, 'req', n);
      const sealer = new Sealer(key, iv);
      const noBody = given.bytes == null && !given.blob;
      const parts = [concat(Uint8Array.of(VERSION), s.sid, u64(n)), await sealer.record(enc.encode(JSON.stringify(head)), noBody)];
      if (given.bytes) parts.push(...(await sealer.records(given.bytes, true)));
      if (given.blob) {
        const blob = given.blob;
        if (!blob.size) parts.push(await sealer.record(new Uint8Array(0), true));
        for (let at = 0; at < blob.size; at += MAX_RECORD) {
          const piece = new Uint8Array(await blob.slice(at, Math.min(at + MAX_RECORD, blob.size)).arrayBuffer());
          parts.push(await sealer.record(piece, at + MAX_RECORD >= blob.size));
        }
      }
      const body = typeof Blob !== 'undefined' ? new Blob(parts) : concat(...parts);
      let res;
      try {
        res = await this.realFetch(`${this.base}/api/v1/seal`, {
          method: 'POST',
          body,
          signal: init.signal,
          cache: 'no-store',
          credentials: this.cookie ? 'same-origin' : 'omit',
        });
      } catch (err) {
        if (err?.name === 'AbortError') throw err;
        throw Object.assign(new TypeError("Can't reach the box"), { cause: err });
      }
      if (res.status === 409 && tries === 0) {
        let again = res.headers.get('x-castle-seal') === 'again';
        if (!again) {
          try {
            again = (await res.clone().json())?.seal === 'again';
          } catch {
            /* not the channel's */
          }
        }
        if (again) {
          this.session = null;
          continue;
        }
      }
      const type = (res.headers.get('content-type') || '').toLowerCase();
      // Not the box's sealed answer: castle.dogs.red's own (box offline, today's share used).
      if (!res.ok || !type.startsWith('application/octet-stream')) return res;
      const { key: rk, iv: riv } = await exchangeKey(s.s2c, s.th, 'res', n);
      return this.open(res, new Opener(rk, riv), init.signal);
    }
  }

  async open(res, opener, signal) {
    const reader = res.body.getReader();
    let started = false;
    const more = async () => {
      for (;;) {
        const rec = await opener.next();
        if (rec) return rec;
        const { done, value } = await reader.read();
        if (done) {
          if (opener.pending || !opener.done) throw new SealError(ALTERED, 'altered');
          return null;
        }
        let bytes = value;
        if (!started) {
          if (bytes[0] !== VERSION) throw new SealError(ALTERED, 'altered');
          started = true;
          bytes = bytes.subarray(1);
        }
        opener.push(bytes);
      }
    };
    const first = await more();
    if (!first) throw new SealError(ALTERED, 'altered');
    let head;
    try {
      head = JSON.parse(dec.decode(first.data));
    } catch {
      throw new SealError(ALTERED, 'altered');
    }
    const status = Number.isInteger(head.s) && head.s >= 200 && head.s <= 599 ? head.s : 502;
    const headers = new Headers();
    for (const [name, value] of Array.isArray(head.h) ? head.h : []) {
      try {
        headers.append(name, value);
      } catch {
        /* a header a Response cannot carry */
      }
    }
    if (NULL_BODY.has(status) || first.last) {
      reader.cancel().catch(() => {});
      return new Response(NULL_BODY.has(status) ? null : new Uint8Array(0), { status, headers });
    }
    const body = new ReadableStream({
      async pull(controller) {
        try {
          const rec = await more();
          if (!rec) return controller.close();
          if (rec.data.length) controller.enqueue(rec.data.slice());
          if (rec.last) {
            controller.close();
            reader.cancel().catch(() => {});
          }
        } catch (err) {
          controller.error(err);
        }
      },
      cancel() {
        reader.cancel().catch(() => {});
      },
    });
    signal?.addEventListener('abort', () => reader.cancel().catch(() => {}), { once: true });
    return new Response(body, { status, headers });
  }
}

const channels = new Map();
/** The one channel per castle door in this run. */
export function channelFor(base, options = {}) {
  const key = `${trimSlashes(String(base))}|${options.cookie ? 1 : 0}`;
  if (!channels.has(key)) channels.set(key, new Channel({ base, ...options }));
  return channels.get(key);
}
