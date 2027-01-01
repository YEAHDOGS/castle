import { localLogPage } from './global-log.js';
// Box connection: the adapter that talks to a real Castle box (the castled daemon) over
// its HTTP API, plus where the connection is remembered.
//
// Every client -- web, desktop, Android, iOS -- uses this same adapter. Nothing here needs
// Samba or any other file-sharing protocol on the device.
//
// Signing in. The box token opens the whole box, so a device shows it once and keeps
// something smaller: it trades the token for a session of its own (POST /session/start)
// and stores only that. The box checks the session on every request and can end it at any
// time: Sign out here, Security on another device, or a new box token. Once it has ended,
// nothing left on this device opens the box, whatever the page, its history or a cache
// still holds. A box too old to give sessions is kept with its token, as before.
//
// The adapter also refuses to send anything once this device no longer holds the session
// it was made with (signed out in another tab, or the stored session wiped), and tells the
// app, which then drops everything it was showing (store.svelte.js, lostSession).

import { trimEndOf } from './text.js';
import { boxWords } from './box-words.js';
import { doorFetch, deviceKey, canKeepKey, forgetDevice } from './device-key.js';
import { StorageAdapter, LocalStorageAdapter } from './adapter.js';
import { isDemoRoute, demoNodes, demoComputer, demoHiding } from './demo.js';
import { HOST_ROOT, isHostId, hostPath, hostId } from './computer.js';
import { isBucketId, bucketKey, bucketId } from './bucket.js';
import { SHOWCASE, readOnly } from './showcase.js';
import { foundLine, parentOf } from './inside-search.js';
import { sendInPieces, isNoPieces, PIECE_BYTES } from './upload-pieces.js';
import { downloadWatch } from './download-watch.svelte.js';
import { liveOff } from './live.js';
import { channelFor, helloChecked, pinFromHello, SealError } from './seal.js';

/**
 * Everything to and from a castle's door (castle.dogs.red/<castle>) goes through the sealed
 * channel (seal.js): castle.dogs.red carries only ciphertext. A box reached straight (this
 * computer, the home network, the tailnet) is fetched as it is. A box too old for the channel,
 * that this device never saw sealed, is fetched plain until it is updated.
 */
export async function boxFetch(box, url, init = {}) {
  if (!box?.door) return fetch(url, init);
  // The device key (device-key.js) proves this device in the channel's first request.
  const channel = channelFor(box.url, { cookie: !!box.cookie, device: deviceKey });
  try {
    return await channel.fetch(url, init);
  } catch (err) {
    if (err?.kind === 'old') return fetch(url, init);
    throw err;
  }
}

/**
 * A call that carries a session: through a castle's door it is also signed by this device's
 * key (`Castle-Proof`, device-key.js), inside the sealed channel. A box that had the device
 * proved by the channel's handshake takes that instead (castled/src/door/devices.rs).
 */
export function signedFetch(box, url, init = {}) {
  return box?.door ? doorFetch(box.url, url, init, (u, i) => boxFetch(box, u, i)) : fetch(url, init);
}

/** The channel's own words (a changed key, an altered answer) are fit to show; others are not. */
const sealWords = (err) => (err instanceof SealError ? err.message : null);

/** A host reached without castle.dogs.red: this computer, the home network, or the tailnet. */
export function directHost(url) {
  let host;
  try {
    host = new URL(url).hostname.toLowerCase().replace(/^\[|\]$/g, '');
  } catch {
    return false;
  }
  if (host === 'localhost' || host === '::1' || host.endsWith('.ts.net') || host.endsWith('.local')) return true;
  const ip = host.split('.').map(Number);
  if (ip.length !== 4 || ip.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) return false;
  const [a, b] = ip;
  return a === 127 || a === 10 || (a === 192 && b === 168) || (a === 172 && b >= 16 && b <= 31) || (a === 100 && b >= 64 && b <= 127);
}

/**
 * Pins the sealed channel's key of the castle a box is the door of, heard straight from the
 * box (its /hello), never through castle.dogs.red. Nothing to do for a box with no door.
 *
 * Checked (`verified`) only where nothing else could have answered: this computer's own box,
 * or a box this device just signed in to (`signedIn`: it took this device's token, password,
 * session or Tailscale identity) over the tailnet. The home network and .local names pin
 * unchecked: anything on the network can answer there. A pin is never replaced (seal.js).
 */
export async function learnBoxKey(url, { hello = null, signedIn = false } = {}) {
  if (!directHost(url)) return false;
  try {
    const said = hello || (await (await fetch(`${url}${API_BASE}/hello`, { cache: 'no-store' })).json());
    if (!said?.seal) return false;
    return await pinFromHello(said.seal, { verified: helloChecked(url, signedIn) });
  } catch {
    return false;
  }
}

const BOX_KEY = 'castle-box-v1';
const API_BASE = '/api/v1';
const ROOT_ID = 'root'; // what the UI calls the top folder; the box calls it ''
const CONNECT_HASH = '#connect=';
export const DEFAULT_BOX_URL = 'http://127.0.0.1:8787';
const THUMB_MAX_BYTES = 3 * 1024 * 1024; // images up to this size get a grid thumbnail
const TEXT_MAX_BYTES = 20000; // text files up to this size get an inline preview
const TEXT_MIMES = ['application/json'];
const UNREACHABLE = "Can't reach the box";
// Reads that should be quick get a time limit (`within` on call): a box that has stopped
// answering then shows a message instead of leaving the screen waiting for good.
const QUICK_MS = 10_000;
const REPORT_MS = 30_000;
const slowWords = (ms) => `The box did not answer within ${Math.round(ms / 1000)} seconds. It may be busy or stuck; try again in a minute.`;
const LOCAL_HOSTS = ['127.0.0.1', 'localhost']; // a connect link may only name a box on this computer
// A folder on the computer can hold thousands of pictures: only this many get a thumbnail.
// The box makes them small (a frame of a video, a photo shrunk), so this can be generous.
// A bucket has no such maker: there a thumbnail is the whole picture, from the provider.
const HOST_PREVIEWS_PER_FOLDER = 240;
// Previews are whole files: a few at a time, so a phone on a slow link still gets them one by one.
const PREVIEWS_AT_ONCE = 3;
const NO_STARS = 'A bucket has no stars';
const NO_BUCKET_COPY = 'Copying to or from a bucket is not here yet';
const NO_MIXING = 'Moving between My Drive, the computer and a bucket is not here yet';
const NO_BUCKET_TRASH = 'A bucket has no trash';
const NOT_FOUND = 'not found'; // what the box says for a file that is not there
const NO_BUCKET_ZIP = 'A bucket’s files download one at a time, not in a zip';

const SESSION_START = '/session/start';
const SESSION_END = '/session/end';
const SIGNED_OUT = 'Signed out. Connect to the box again with its token.';
const DOOR_SIGNED_OUT = 'Your time in this castle ended. Sign in again.';
// Through a castle's public door every request crosses Cloudflare, which takes at most 100 MB
// in one. A big file goes in pieces (upload-pieces.js); a box too old for pieces takes a
// file in one request, so there a bigger one cannot come through the door.
export const DOOR_UPLOAD_MAX = 100_000_000;
const TOO_BIG_FOR_DOOR = (name) => `${name} is larger than 100 MB, and this castle's box is too old to take it in pieces through its door. Update the box, or send it at home.`;
const SIGN_OUT_MS = 4000; // how long Sign out waits for the box to hear it before going anyway

/**
 * What a device sends to its box: its own session, or (a box too old for sessions) the
 * box token itself.
 * @param {{ session?: string, token?: string } | null | undefined} box
 */
export const secretOf = (box) => box?.session || box?.token || '';

/** @returns {{ url: string, session?: string, token?: string } | null} the box this device is signed in to, if any */
export function readBox() {
  try {
    const box = JSON.parse(localStorage.getItem(BOX_KEY));
    return box?.url && secretOf(box) ? box : null;
  } catch {
    return null;
  }
}

/**
 * Only what is needed: the address and the session (or a session-less box's token). A session
 * that came through a castle's public door (lib/signin.js) also keeps which castle it is.
 */
const keptOf = (box) =>
  box.session ? { url: box.url, session: box.session, ...(box.door ? { door: true, castle: box.castle || '', title: box.title || '' } : {}) } : { url: box.url, token: box.token };

/** An access-log filter as a query string, without the empty fields. */
const accessQuery = (filter) =>
  new URLSearchParams(Object.entries(filter).filter(([, v]) => v !== '' && v != null && v !== false).map(([k, v]) => [k, String(v)])).toString();

function writeBox(box) {
  try {
    localStorage.setItem(BOX_KEY, JSON.stringify(keptOf(box)));
  } catch {
    /* storage blocked: the connection lasts for this session only */
  }
  // A castle entered with a Castle account is found again through the account, not this list.
  if (!box.door) rememberBox(box);
}

// Who this device is, in the box's list of signed-in devices (Security > Access).
export function deviceName() {
  if (typeof navigator === 'undefined') return '';
  const ua = navigator.userAgent || '';
  const system = /Android/i.test(ua) ? 'Android' : /iPhone|iPad|iPod/i.test(ua) ? 'iPhone or iPad' : /Windows/i.test(ua) ? 'Windows' : /Mac OS X|Macintosh/i.test(ua) ? 'Mac' : /Linux/i.test(ua) ? 'Linux' : 'a device';
  if (isDesktopApp()) return `Castle app on ${system}`;
  const browser = /Edg\//.test(ua) ? 'Edge' : /Firefox\//.test(ua) ? 'Firefox' : /Chrome\//.test(ua) ? 'Chrome' : /Safari\//.test(ua) ? 'Safari' : 'A browser';
  return `${browser} on ${system}`;
}

/**
 * Trades the box token for a session of this device's own.
 * @returns {Promise<{ url: string, session: string } | { url: string, token: string }>}
 */
async function signIn(url, token) {
  let res;
  try {
    res = await fetch(url + API_BASE + SESSION_START, {
      method: 'POST',
      headers: { Authorization: `Bearer ${token}`, 'Content-Type': 'application/json' },
      body: JSON.stringify({ device: deviceName() }),
      cache: 'no-store',
    });
  } catch {
    throw new Error(UNREACHABLE);
  }
  if (res.ok) {
    const { session } = await res.json();
    if (session) return { url, session };
  }
  // A box from before sessions has no such route: it is kept with its token, as it always was.
  if (res.status === 404 || res.status === 405) {
    const legacy = new HttpAdapter({ url, token });
    await legacy.stats(); // proves the token
    return { url, token };
  }
  let message = res.status === 401 ? 'That token is not this box’s token' : `Box error ${res.status}`;
  try {
    if (res.status !== 401) message = (await res.json()).error || message;
  } catch {
    /* no JSON body: keep the status message */
  }
  throw new Error(message);
}

/**
 * Signs in to a box as a person, by name and password: a session of their own, kept like
 * any other (castled/src/people.rs). Throws with a message fit to show.
 * @returns {Promise<HttpAdapter>}
 */
export async function signInPerson(rawUrl, name, password) {
  const url = cleanBoxUrl(rawUrl);
  const session = await requestSession(url, name, password, deviceName());
  learnBoxKey(url, { signedIn: true });
  const box = { url, session };
  const adapter = new HttpAdapter(box);
  writeBox(box);
  adapter.guarded = true;
  return adapter;
}

/**
 * Signs this device in to the box at `url` over Tailscale, with nothing typed: the box asks
 * Tailscale whose device this is, and lets its owner in (castled/src/tailnet.rs, owner_device).
 * Throws with a message fit to show.
 * @returns {Promise<HttpAdapter>}
 */
export async function signInByTailnet(rawUrl) {
  const url = cleanBoxUrl(rawUrl);
  let res;
  try {
    res = await fetch(url + API_BASE + '/session/tailnet', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ device: deviceName() }),
      cache: 'no-store',
    });
  } catch {
    throw new Error(`${UNREACHABLE}: is Tailscale on on this device?`);
  }
  if (!res.ok) {
    let message = res.status === 404 ? 'This box is too old to let you in over Tailscale' : `Box error ${res.status}`;
    try {
      message = (await res.json()).error || message;
    } catch {
      /* no JSON body */
    }
    throw new Error(message.charAt(0).toUpperCase() + message.slice(1));
  }
  const { session } = await res.json();
  learnBoxKey(url, { signedIn: true });
  const box = { url, session };
  const adapter = new HttpAdapter(box);
  writeBox(box);
  adapter.guarded = true;
  return adapter;
}

/** The MCP door on a box, for an AI assistant (castled/src/mcp.rs). */
export function mcpAddress(url) {
  return cleanBoxUrl(url) + API_BASE + '/mcp';
}

/**
 * A session of the person's own for an AI assistant, named so it can be told apart and
 * ended under Security like any device. It is handed back, never kept on this device.
 * Throws with a message fit to show.
 */
export async function connectAi(rawUrl, name, password, aiName) {
  const label = (aiName || '').trim() || 'AI';
  return requestSession(cleanBoxUrl(rawUrl), name, password, `AI: ${label}`.slice(0, 60));
}

/** Signs `name` in on the box at `url` for `device`; resolves to the new session. */
async function requestSession(url, name, password, device) {
  let res;
  try {
    res = await fetch(url + API_BASE + '/session/signin', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ name: (name || '').trim(), password: password || '', device }),
      cache: 'no-store',
    });
  } catch {
    throw new Error(UNREACHABLE);
  }
  if (!res.ok) {
    let message = res.status === 404 ? 'This box is older than sign-in by name: use its token' : `Box error ${res.status}`;
    try {
      message = (await res.json()).error || message;
    } catch {
      /* no JSON body */
    }
    throw new Error(message.charAt(0).toUpperCase() + message.slice(1));
  }
  const { session } = await res.json();
  return session;
}

/**
 * A forgotten password: the person's recovery key sets a new one (castled/src/people.rs).
 * Throws with a message fit to show.
 */
export async function recoverPerson(rawUrl, name, recovery, password) {
  const url = cleanBoxUrl(rawUrl);
  let res;
  try {
    res = await fetch(url + API_BASE + '/people/recover', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ name: (name || '').trim(), recovery: (recovery || '').trim(), password: password || '' }),
      cache: 'no-store',
    });
  } catch {
    throw new Error(UNREACHABLE);
  }
  if (!res.ok) {
    let message = `Box error ${res.status}`;
    try {
      message = (await res.json()).error || message;
    } catch {
      /* no JSON body */
    }
    throw new Error(message.charAt(0).toUpperCase() + message.slice(1));
  }
}

/**
 * Tells a box to end a session. Resolves to whether the box heard it: one that does not
 * answer ends it by itself after IDLE unused (sessions.rs), or from Security elsewhere.
 */
async function endSession(box) {
  if (!box?.session) return true;
  const stop = new AbortController();
  const timer = setTimeout(() => stop.abort(), SIGN_OUT_MS);
  try {
    const headers = { Authorization: `Bearer ${box.session}` };
    let res = await signedFetch(box, box.url + API_BASE + SESSION_END, { method: 'POST', headers, signal: stop.signal, cache: 'no-store' });
    // A castle's public door may know sign-out only by its own name (castled/src/door.rs).
    if (box.door && (res.status === 404 || res.status === 405)) {
      res = await boxFetch(box, `${box.url}/signout`, { method: 'POST', headers: { ...headers, 'x-castle-door': '1' }, signal: stop.signal, cache: 'no-store' });
    }
    return res.ok || res.status === 401; // 401: it had already ended
  } catch {
    return false;
  } finally {
    clearTimeout(timer);
    if (box.door) forgetDevice(box.url, box.session);
  }
}

/**
 * Boxes remembered by an older version of the app keep the box token itself. Each one that
 * answers trades it for a session now, so the token is not left in this device's storage.
 * A box too old for sessions keeps its token. Runs in the background; nothing waits on it.
 */
export async function upgradeKnownBoxes() {
  for (const box of knownBoxes()) {
    if (box.session || !box.token || readBox()?.url === box.url) continue;
    try {
      if (!(await probeBox(box.url))) continue;
      const signed = await signIn(box.url, box.token);
      if (!signed.session) continue;
      saveBoxes(knownBoxes().map((b) => (b.url === box.url ? { url: b.url, session: signed.session, name: b.name, last: b.last } : b)));
    } catch (err) {
      // The token no longer opens that box: nothing worth keeping.
      if (/not this box/.test(err?.message || '')) dropSession(box.url);
    }
  }
}

/**
 * Takes this device's session for a box off the device: the box stays in the list, by
 * address and name only, and connecting again needs the token.
 */
export function dropSession(url) {
  if (readBox()?.url === url) forgetBox();
  saveBoxes(knownBoxes().map((b) => (b.url === url ? { url: b.url, name: b.name, last: b.last } : b)));
}

/** Who to tell when the box says this device is no longer signed in (store.svelte.js). */
let onLost = null;
/** @param {(message: string, why: { expired: boolean }) => void} handler */
export function whenSignedOut(handler) {
  onLost = handler;
}

// ---- the boxes this device has connected to ----
//
// Kept on this device so a box can be connected to again with one tap, and so the app can
// say which of them answers right now. Signing out keeps a box in the list by its address
// only; Forget signs out and takes it off this device.

const BOXES_KEY = 'castle-boxes-v1';
const PROBE_MS = 4000;

/**
 * A box with neither a session nor a token has been signed out of: it is listed so it can
 * be found again, and connecting to it needs the token.
 * @returns {{ url: string, session?: string, token?: string, name: string, last: number }[]} the newest first
 */
export function knownBoxes() {
  let list = [];
  try {
    list = (JSON.parse(localStorage.getItem(BOXES_KEY)) || []).filter((b) => b?.url);
  } catch {
    /* a list that cannot be read is an empty one */
  }
  // A box connected to before this list existed is in it all the same.
  const current = readBox();
  if (current && !current.door && !list.some((b) => b.url === current.url)) list.push({ ...current, name: '', last: 0 });
  return list.sort((a, b) => (b.last || 0) - (a.last || 0));
}

function saveBoxes(list) {
  try {
    localStorage.setItem(BOXES_KEY, JSON.stringify(list));
  } catch {
    /* storage blocked: the list lasts for this session only */
  }
}

function rememberBox(box, name = '') {
  const rest = knownBoxes().filter((b) => b.url !== box.url);
  const before = knownBoxes().find((b) => b.url === box.url);
  saveBoxes([{ ...keptOf(box), name: name || before?.name || '', last: Date.now() }, ...rest]);
}

/** Takes a box off this device: its session is ended on the box, then it leaves the list. */
export function forgetKnownBox(url) {
  const box = knownBoxes().find((b) => b.url === url);
  saveBoxes(knownBoxes().filter((b) => b.url !== url));
  if (readBox()?.url === url) forgetBox();
  endSession(box);
}

/**
 * Asks an address whether a Castle box is there. No token is sent: the box says hello to
 * anyone. Resolves to { version } or null when nothing answers in time.
 */
export async function probeBox(url, ms = PROBE_MS, signal = null) {
  const stop = new AbortController();
  const timer = setTimeout(() => stop.abort(), ms);
  const onOuter = () => stop.abort();
  signal?.addEventListener('abort', onOuter);
  try {
    const res = await fetch(`${url}${API_BASE}/hello`, { signal: stop.signal, cache: 'no-store' });
    // Anything on the network can answer a probe: no key is learned from it.
    const hello = res.ok ? await res.json() : null;
    return hello?.name === 'castle' ? { version: hello.version || '' } : null;
  } catch {
    return null;
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener('abort', onOuter);
  }
}

export function forgetBox() {
  try {
    localStorage.removeItem(BOX_KEY);
  } catch {
    /* nothing to forget */
  }
}

/**
 * When the box serves this app it prints a link ending in #connect=<token>. Opening that
 * link connects in one step: take the token, then wipe it from the address bar and history.
 * @returns {{ url: string, token: string } | null}
 */
export function takeConnectLink() {
  if (typeof location === 'undefined' || !location.hash.startsWith(CONNECT_HASH)) return null;
  if (isDemoRoute() || SHOWCASE) return null; // the demo never talks to a box
  // "#connect=<token>" means the box serving this page. "#connect=<token>&box=<address>"
  // names another one, which is how the live development interface reaches the box.
  const [token, ...rest] = location.hash.slice(CONNECT_HASH.length).split('&');
  const named = new URLSearchParams(rest.join('&')).get('box');
  history.replaceState(null, '', location.pathname + location.search);
  if (!token) return null;
  if (!named) return { url: location.origin, token };
  // Only a box on this computer: a link must not be able to send your files to someone else's box.
  try {
    const url = new URL(named);
    return LOCAL_HOSTS.includes(url.hostname) && url.protocol === 'http:' ? { url: url.origin, token } : null;
  } catch {
    return null;
  }
}

/** "127.0.0.1:8787/" -> "http://127.0.0.1:8787". Throws on anything that is not an http(s) address. */
export function cleanBoxUrl(raw) {
  const text = (raw || '').trim();
  const parsed = new URL(/^https?:\/\//i.test(text) ? text : `http://${text}`);
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') throw new Error('Not a web address');
  return parsed.origin;
}

const toBoxId = (id) => (id === ROOT_ID ? '' : id);

/** A file as the convert routes name it: a path on the computer, or an id. */
const convertTarget = (id) => (isHostId(id) ? { host: hostPath(id) } : { id: toBoxId(id) });

export class HttpAdapter extends StorageAdapter {
  isBox = true;

  /** @param {{ url: string, session?: string, token?: string }} box */
  constructor(box) {
    super();
    this.url = box.url;
    this.session = box.session || '';
    this.token = secretOf(box); // what is sent: the session, or a session-less box's token
    // Came in through the castle's public door with a Castle account: which castle, by name.
    this.door = !!box.door;
    this.cookie = !!box.cookie;
    this.castle = box.castle || '';
    this.castleTitle = box.title || '';
    // Set once this device keeps the session (writeBox): from then on, losing it here signs out.
    this.guarded = false;
    this.thumbs = new Map(); // `${id}:${modified}` -> object URL
    this.texts = new Map(); // `${id}:${modified}` -> preview text
    this.art = new Map(); // `${system}:${game}:${kind}` -> object URL of arcade art
    this.abouts = new Map(); // `${system}:${game}` -> what Wikipedia says about the game, or null
  }

  /** Whether this device still keeps the session this adapter was made with. */
  stillHeld() {
    if (this.cookie) return true;
    return !this.guarded || secretOf(readBox()) === this.token;
  }

  /**
   * The box, or this device, says the session is over: the app drops what it shows. `expired`:
   * the box said time alone ended it (castled door/devices.rs `ended`), so nobody took it back.
   */
  lost({ expired = false } = {}) {
    if (this.cookie) {
      if (typeof location !== 'undefined') location.assign(this.url);
      return;
    }
    this.token = '';
    if (this.guarded) onLost?.(this.door ? DOOR_SIGNED_OUT : SIGNED_OUT, { expired });
  }

  /**
   * fetch(), for this box. Through a castle's door every call goes through the sealed channel
   * and is signed by this device's key (lib/device-key.js): the session alone opens nothing.
   */
  send(url, init) {
    return signedFetch(this, url, init);
  }

  /** One request to the box. Throws an Error whose message is fit to show in a toast. */
  async call(path, { within = 0, ...init } = {}) {
    if (!this.cookie && (!this.token || !this.stillHeld())) {
      this.lost();
      throw Object.assign(new Error(SIGNED_OUT), { signedOut: true });
    }
    // `within` (ms): give up on an answer that takes longer, and say so.
    let timer = null;
    let late = false;
    if (within > 0) {
      const stop = new AbortController();
      const outer = init.signal;
      if (outer?.aborted) stop.abort();
      else outer?.addEventListener('abort', () => stop.abort(), { once: true });
      timer = setTimeout(() => {
        late = true;
        stop.abort();
      }, within);
      init = { ...init, signal: stop.signal };
    }
    let res;
    try {
      const headers = this.cookie
        ? { ...init.headers, 'X-Castle-Door': '1' }
        : { ...init.headers, Authorization: `Bearer ${this.token}` };
      res = await this.send(this.url + API_BASE + path, {
        cache: 'no-store',
        ...(this.cookie ? { credentials: 'same-origin' } : {}),
        ...init,
        headers,
      });
    } catch (err) {
      const sealed = sealWords(err);
      if (sealed) throw Object.assign(new Error(sealed), { sealed: err.kind });
      throw Object.assign(new Error(late ? slowWords(within) : UNREACHABLE), { slow: late, unreachable: true });
    } finally {
      clearTimeout(timer);
    }
    if (res.ok) return res;
    if (res.status === 401) {
      const said = await res.json().catch(() => null); // no JSON body: nothing said why
      this.lost({ expired: said?.expired === true });
      throw Object.assign(new Error(SIGNED_OUT), { signedOut: true, status: 401 });
    }
    const body = await res.json().catch(() => null); // no JSON body: the status says it
    const message = boxWords(res.status, body?.error);
    // The status and the box's whole answer go along, for a caller that acts on more than
    // the words (a copy out of a private space answers { unseal: true }).
    throw Object.assign(new Error(message), { status: res.status, body });
  }

  post(path, body) {
    return this.call(path, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body),
    });
  }

  /** Box node -> UI node: the top folder is 'root' here, and previews are attached. */
  toNode(raw) {
    const node = { ...raw, parentId: raw.parentId === '' ? ROOT_ID : raw.parentId };
    const key = `${node.id}:${node.modified}`;
    if (this.thumbs.has(key)) node.thumb = this.thumbs.get(key);
    if (this.texts.has(key)) node.text = this.texts.get(key);
    return node;
  }

  /** Computer item from the box -> UI node: ids carry "host:", drives sit in This computer. */
  toHostNode(raw) {
    const node = {
      ...raw,
      id: hostId(raw.id),
      parentId: raw.parentId ? hostId(raw.parentId) : HOST_ROOT,
      starred: !!raw.starred,
      trashed: false,
      shared: false,
    };
    const key = `${node.id}:${node.modified}`;
    if (this.thumbs.has(key)) node.thumb = this.thumbs.get(key);
    if (this.texts.has(key)) node.text = this.texts.get(key);
    return node;
  }

  /** Bucket item from the box -> UI node: ids carry "bucket:". Nothing there is starred, shared or trashed. */
  toBucketNode(raw) {
    const node = { ...raw, id: bucketId(raw.id), parentId: bucketId(raw.parentId), starred: false, trashed: false, shared: false };
    const key = `${node.id}:${node.modified}`;
    if (this.thumbs.has(key)) node.thumb = this.thumbs.get(key);
    if (this.texts.has(key)) node.text = this.texts.get(key);
    return node;
  }

  /** Where the bytes of a vault file, a computer file or a bucket file are fetched from. */
  fileUrl(id) {
    if (isBucketId(id)) return `/bucket/file?path=${encodeURIComponent(bucketKey(id))}`;
    return isHostId(id) ? `/host/file?path=${encodeURIComponent(hostPath(id))}` : `/file?path=${encodeURIComponent(id)}`;
  }

  /** Where a small picture of a file comes from. A bucket has none: its picture is the file. */
  thumbUrl(id) {
    if (isBucketId(id)) return this.fileUrl(id);
    return isHostId(id) ? `/host/thumb?path=${encodeURIComponent(hostPath(id))}` : `/thumb?path=${encodeURIComponent(id)}`;
  }

  /**
   * A listing as it is, at once. Pictures and text fetched before are already on their
   * files (toNode and its siblings put them there); the rest arrive through loadPreviews
   * after the folder is on screen.
   */
  attachPreviews(nodes) {
    return nodes;
  }

  /**
   * Fetches thumbnails and text previews for small files, a few at a time, handing each to
   * `onPreview(id, { thumb })` or `onPreview(id, { text })` as it arrives. A folder is shown
   * before any of this starts, and `signal` stops it when the folder is left: a folder of
   * photos used to hold its own listing back until dozens of them had been downloaded.
   */
  async loadPreviews(nodes, onPreview, signal) {
    let hostBudget = HOST_PREVIEWS_PER_FOLDER;
    const wanted = [];
    for (const node of nodes) {
      if (node.kind !== 'file' || node.trashed) continue;
      const key = `${node.id}:${node.modified}`;
      const mime = node.mime || '';
      const isText = mime.startsWith('text/') || TEXT_MIMES.includes(mime);
      const bucket = isBucketId(node.id);
      // From the box: any photo, video or song, however large, since the box sends a small
      // picture of it. From a bucket: only a picture small enough to fetch whole.
      const pictured = /^(image|video|audio)\//.test(mime);
      const wantsThumb = !this.thumbs.has(key) && (bucket ? mime.startsWith('image/') && node.size <= THUMB_MAX_BYTES : pictured);
      const wantsText = isText && node.size <= TEXT_MAX_BYTES && !this.texts.has(key);
      if (!wantsThumb && !wantsText) continue;
      if ((isHostId(node.id) || bucket) && hostBudget-- <= 0) continue;
      wanted.push({ node, key, wantsThumb, wantsText });
    }
    let next = 0;
    const worker = async () => {
      while (next < wanted.length && !signal?.aborted) {
        const { node, key, wantsThumb, wantsText } = wanted[next++];
        try {
          if (wantsThumb) {
            const blob = await (await this.call(this.thumbUrl(node.id), { signal })).blob();
            this.thumbs.set(key, URL.createObjectURL(blob));
            if (!signal?.aborted) onPreview(node.id, { thumb: this.thumbs.get(key) });
          }
          if (wantsText) {
            this.texts.set(key, await (await this.call(this.fileUrl(node.id), { signal })).text());
            if (!signal?.aborted) onPreview(node.id, { text: this.texts.get(key) });
          }
        } catch {
          // A missing preview is not worth a message, and a stopped one is what was asked for.
        }
      }
    };
    await Promise.all(Array.from({ length: PREVIEWS_AT_ONCE }, worker));
  }

  async listChildren(parentId) {
    if (isBucketId(parentId)) {
      const res = await this.call(`/bucket/list?path=${encodeURIComponent(bucketKey(parentId))}`);
      return this.attachPreviews((await res.json()).map((n) => this.toBucketNode(n)));
    }
    if (isHostId(parentId)) {
      const res = await this.call(`/host/list?path=${encodeURIComponent(hostPath(parentId))}`);
      return this.attachPreviews((await res.json()).map((n) => this.toHostNode(n)));
    }
    const res = await this.call(`/list?path=${encodeURIComponent(toBoxId(parentId))}`);
    return this.attachPreviews((await res.json()).map((n) => this.toNode(n)));
  }

  async all() {
    return (await (await this.call('/tree')).json()).map((n) => this.toNode(n));
  }

  /**
   * Everything this person starred: kept on the box, each person's own, so every device they
   * sign in on shows the same. Vault items, and with Master on the computer's (This computer,
   * BIGSHIP). Ones that are gone are left out.
   */
  async starred() {
    const got = await (await this.call('/starred')).json();
    return [...(got.vault || []).map((n) => this.toNode(n)), ...(got.host || []).map((n) => this.toHostNode(n))];
  }

  async get(id) {
    try {
      if (isBucketId(id)) return this.toBucketNode(await (await this.call(`/bucket/stat?path=${encodeURIComponent(bucketKey(id))}`)).json());
      if (isHostId(id)) return this.toHostNode(await (await this.call(`/host/stat?path=${encodeURIComponent(hostPath(id))}`)).json());
      return this.toNode(await (await this.call(`/stat?path=${encodeURIComponent(id)}`)).json());
    } catch {
      return null;
    }
  }

  async createFolder(name, parentId) {
    if (isBucketId(parentId)) return this.toBucketNode(await (await this.post('/bucket/mkdir', { parent: bucketKey(parentId), name })).json());
    if (isHostId(parentId)) return this.toHostNode(await (await this.post('/host/mkdir', { parent: hostPath(parentId), name })).json());
    return this.toNode(await (await this.post('/mkdir', { parent: toBoxId(parentId), name })).json());
  }

  async rename(id, name) {
    if (isBucketId(id)) return this.toBucketNode(await (await this.post('/bucket/rename', { path: bucketKey(id), name })).json());
    if (isHostId(id)) return this.toHostNode(await (await this.post('/host/rename', { path: hostPath(id), name })).json());
    return this.toNode(await (await this.post('/rename', { id, name })).json());
  }

  /** A star is Castle's own note about a file, so it works in a sealed folder too. */
  async toggleStar(id) {
    if (isBucketId(id)) throw new Error(NO_STARS);
    if (isHostId(id)) return this.toHostNode(await (await this.post('/host/star', { path: hostPath(id) })).json());
    return this.toNode(await (await this.post('/star', { id })).json());
  }

  /**
   * What may be done in a folder: { rule: 'sealed' | 'add' | 'open', add, change }.
   * `add`: new things may be put in. `change`: what is in it may be renamed, moved or removed.
   */
  async folderRule(folderId) {
    if (isBucketId(folderId)) return { rule: 'open', add: true, change: true };
    if (folderId === HOST_ROOT) return { rule: 'sealed', add: false, change: false };
    const route = isHostId(folderId) ? `/host/rules?path=${encodeURIComponent(hostPath(folderId))}` : `/rules?path=${encodeURIComponent(toBoxId(folderId))}`;
    return (await this.call(route)).json();
  }

  /** Where a vault item is on the box's own disk, for a copy between My Drive and the computer. */
  async diskPath(id) {
    if (isHostId(id)) return hostPath(id);
    this.disk ||= await this.hostDrives();
    const inside = toBoxId(id);
    return inside ? `${this.disk.vault}${this.disk.separator}${inside.split('/').join(this.disk.separator)}` : this.disk.vault;
  }

  /**
   * Starts copying items into a folder. The box does it in the background and answers with
   * a job to follow (see `jobs`). Nothing is written over: a taken name gets " (2)".
   * Out of the person's encrypted space the box asks first (an error with `body.unseal`);
   * `unseal` says they agreed that the copy comes out readable.
   */
  async copy(ids, targetFolderId, { unseal = false } = {}) {
    if (isBucketId(targetFolderId) || ids.some(isBucketId)) throw new Error(NO_BUCKET_COPY);
    if (!isHostId(targetFolderId) && !ids.some(isHostId)) {
      return (await this.post('/copy', { ids, target: toBoxId(targetFolderId), ...(unseal && { unseal: true }) })).json();
    }
    const paths = await Promise.all(ids.map((id) => this.diskPath(id)));
    return (await this.post('/host/copy', { paths, target: await this.diskPath(targetFolderId) })).json();
  }

  /** Copies that are running or ended a short while ago, the newest first. */
  /**
   * Makes a kept MP4 copy of a video that plays everywhere (castled/src/jobs.rs). `target` is
   * { id } for a vault file or { host } for a path on the computer; `quality` is '480',
   * '720', '1080' or '' for the video's own size. Resolves to the job.
   */
  async convert(target, quality = '') {
    return (await this.post('/convert', { id: target.id ? toBoxId(target.id) : '', host: target.host || '', quality })).json();
  }

  /** What the box can make of a file, and whether a new one can go beside it (castled/src/convert.rs). */
  async convertLook(id) {
    return (await this.post('/convert/look', convertTarget(id))).json();
  }

  /** Has the box make `to` beside the file, and with `replace` put the original in Trash after. Resolves to a job. */
  async convertStart(id, { to, lines = 0, replace = false, modified }) {
    return (await this.post('/convert/start', { ...convertTarget(id), to, replace, modified, ...(lines && { lines }) })).json();
  }

  /** The original to Trash, now that `made` (sent beside it, `size` bytes) is there whole. Resolves to { name }. */
  async convertReplace(id, { made, size, modified }) {
    return (await this.post('/convert/replace', { ...convertTarget(id), made, size, modified })).json();
  }

  /** A whole file, into memory. */
  async fileBytes(id, { signal } = {}) {
    return (await this.call(this.fileUrl(id), { signal })).blob();
  }

  async conversionHistory(before) {
    const page = before ? '&before=' + encodeURIComponent(before) : '';
    return (await this.call('/transfers?conversions=true&limit=20' + page)).json();
  }

  async convertMedia(url, format, quality) {
    return (await this.post('/jobs/media', { url, format, quality })).json();
  }

  async previewMedia(url, { signal } = {}) {
    return (await this.call('/jobs/media/preview', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ url }),
      signal,
    })).json();
  }

  async jobs() {
    return (await this.call('/jobs')).json();
  }

  /**
   * What is moving to, from and on the box now, and a page of the kept history, newest first
   * (castled/src/transfers.rs). The owner sees everyone's but those kept private; `person`
   * narrows to one; `before` (a row's seq) is the next page. An older box answers null.
   */
  async transfers({ person = '', before = null, limit = 100 } = {}) {
    const q = new URLSearchParams({ limit: String(limit) });
    if (person) q.set('person', person);
    if (before != null) q.set('before', String(before));
    try {
      return await (await this.call(`/transfers?${q}`)).json();
    } catch (err) {
      if (err?.status === 404) return null;
      throw err;
    }
  }

  /** Reads the whole history on the box and says whether every entry is as it was written. */
  async transfersVerify() {
    return (await this.call('/transfers/verify')).json();
  }

  /** Keeps this person's transfers from the owner's view, or shows them again. */
  async transfersPrivate(hidden) {
    return (await this.post('/transfers/private', { private: !!hidden })).json();
  }

  async jobStop(id) {
    await this.post('/jobs/stop', { id });
  }

  /** A vault file goes to Castle's Trash; a computer file to the Recycle Bin. */
  async trash(id) {
    if (isBucketId(id)) throw new Error(NO_BUCKET_TRASH); // the store asks, then deletes for good
    if (isHostId(id)) await this.post('/host/trash', { path: hostPath(id) });
    else await this.post('/trash', { id });
  }

  async restore(id) {
    await this.post('/restore', { id });
  }

  async deleteForever(id) {
    if (isBucketId(id)) await this.post('/bucket/delete', { path: bucketKey(id) });
    else if (isHostId(id)) await this.post('/host/delete', { path: hostPath(id) });
    else await this.post('/delete', { id });
  }

  async move(id, targetFolderId) {
    if (isHostId(id) !== isHostId(targetFolderId) || isBucketId(id) !== isBucketId(targetFolderId)) throw new Error(NO_MIXING);
    if (isBucketId(id)) return this.toBucketNode(await (await this.post('/bucket/move', { path: bucketKey(id), target: bucketKey(targetFolderId) })).json());
    if (isHostId(id)) return this.toHostNode(await (await this.post('/host/move', { path: hostPath(id), target: hostPath(targetFolderId) })).json());
    return this.toNode(await (await this.post('/move', { id, target: toBoxId(targetFolderId) })).json());
  }

  /**
   * Sends each file straight from disk to the box, one at a time; the box never overwrites,
   * it renames. `onEach(index, state, error)` hears each file start ('running'), arrive
   * ('done') or fail ('failed'), for the Transfers section. A failure stops the rest.
   */
  async upload(files, parentId, { onEach = () => {}, batch = '', batchName = '' } = {}) {
    const made = [];
    const host = isHostId(parentId);
    const bucket = isBucketId(parentId);
    const route = bucket ? '/bucket/upload' : host ? '/host/upload' : '/upload';
    for (const [index, file] of files.entries()) {
      const parent = bucket ? bucketKey(parentId) : host ? hostPath(parentId) : toBoxId(parentId);
      // To the vault or a folder on the box, the size goes too: a file that arrives short is
      // refused there and nothing is added (castled/src/landing.rs). An older box ignores it.
      const size = !bucket && Number.isFinite(file.size) ? `&size=${file.size}` : '';
      // Files sent together are one batch in the box's transfer history (castled/src/transfers.rs).
      const together = batch ? `&batch=${encodeURIComponent(batch)}&batchName=${encodeURIComponent(batchName)}` : '';
      const query = `parent=${encodeURIComponent(parent)}&name=${encodeURIComponent(file.name || 'untitled')}${size}${together}`;
      onEach(index, 'running');
      try {
        const raw = !bucket && Number(file.size) > PIECE_BYTES ? await this.uploadInPieces(file, parent, { host, batch, batchName, route, query }) : await (await this.call(`${route}?${query}`, { method: 'PUT', body: file })).json();
        made.push(bucket ? this.toBucketNode(raw) : host ? this.toHostNode(raw) : this.toNode(raw));
      } catch (err) {
        onEach(index, 'failed', err);
        throw err;
      }
      onEach(index, 'done');
    }
    return made;
  }

  /**
   * One big file in pieces (castled/src/parts.rs), the same on every device and every way
   * in. A box too old for pieces takes it in one request at home; through the door, where
   * one request takes at most 100 MB, it cannot.
   */
  async uploadInPieces(file, parent, { host, batch, batchName, route, query }) {
    const start = { parent, name: file.name || 'untitled', size: Number(file.size), batch, batchName, route: host ? 'host' : 'vault' };
    try {
      return await sendInPieces({ call: (path, init) => this.call(path, init), file, start });
    } catch (err) {
      if (!isNoPieces(err)) throw err;
      if (this.door && Number(file.size) > DOOR_UPLOAD_MAX) throw new Error(TOO_BIG_FOR_DOOR(file.name || 'That file'));
      return (await this.call(`${route}?${query}`, { method: 'PUT', body: file })).json();
    }
  }

  /**
   * The whole address of a path the box gave (a download, a share link, a film). A castle's
   * door lives under its own path (castle.dogs.red/<castle>): a path the box gave with that
   * prefix already on it is not given it twice.
   */
  href(path) {
    try {
      const { origin, pathname } = new URL(this.url);
      const prefix = trimEndOf(pathname, '/');
      if (prefix && (path === prefix || path.startsWith(`${prefix}/`))) return origin + path;
    } catch {
      /* not an address: as it is */
    }
    return this.url + path;
  }

  objectUrl(node) {
    return this.thumbs.get(`${node.id}:${node.modified}`) || null;
  }

  /**
   * A link that saves what `ids` name, straight to the disk (castled/src/download.rs): one
   * file as it is, or a zip of several things or of any folder. A bucket's files are not
   * zipped. Resolves to { url, name, zip }.
   */
  async downloadLink(ids, { zip = false, pack = false } = {}) {
    if (ids.some(isBucketId)) throw new Error(NO_BUCKET_ZIP);
    const vault = ids.filter((id) => !isHostId(id)).map(toBoxId);
    const host = ids.filter(isHostId).map(hostPath);
    return (await this.post('/download', { ids: vault, host, zip, pack })).json();
  }

  /**
   * Opens a download link: the browser saves it by itself, never through this page. The box
   * says how far it got, for the download bar (lib/download-watch.svelte.js).
   */
  saveLink(link) {
    const a = document.createElement('a');
    a.href = this.href(link.url);
    a.download = link.name;
    a.rel = 'noopener';
    document.body.appendChild(a);
    a.click();
    a.remove();
    downloadWatch.watch(this, link);
  }

  /**
   * Saves a file from the box to this device, streamed straight to the disk by a download
   * link. A bucket's file, or a box too old for links, passes through memory instead.
   */
  /**
   * `track(state, error)`, when given, hears how it went for the Transfers section: 'handed'
   * when a link went to the browser (which then saves it by itself), or 'running' then
   * 'done' or 'failed' for a file that passes through memory.
   */
  download(node, track = () => {}) {
    track('running'); // at once, so the store knows this one reports back
    if (!isBucketId(node.id)) {
      this.downloadLink([node.id])
        .then((link) => {
          this.saveLink(link);
          track('handed');
        })
        .catch(() => this.downloadThroughMemory(node, track));
      return true;
    }
    return this.downloadThroughMemory(node, track);
  }

  downloadThroughMemory(node, track = () => {}) {
    track('running');
    this.call(this.fileUrl(node.id))
      .then((res) => res.blob())
      .then((blob) => {
        const href = URL.createObjectURL(blob);
        const a = document.createElement('a');
        a.href = href;
        a.download = node.name;
        a.click();
        setTimeout(() => URL.revokeObjectURL(href), 60000);
        track('done');
      })
      .catch((err) => track('failed', err)); // the store already said "Downloading"; nothing was saved
    return true;
  }

  async search(q) {
    const s = q.trim().toLowerCase();
    if (!s) return [];
    return (await this.all()).filter((n) => !n.trashed && n.name.toLowerCase().includes(s));
  }

  async recent(limit = 15) {
    return (await this.all())
      .filter((n) => !n.trashed && n.kind === 'file')
      .sort((a, b) => b.modified - a.modified)
      .slice(0, limit);
  }

  async stats() {
    return (await this.call('/stats')).json();
  }

  // ---- This computer: drives and folders beyond the vault ----

  /** { vault, separator, drives, gone, at }. Fails when the box does not allow it. */
  async hostDrives() {
    return (await this.call('/host/drives')).json();
  }

  /** Times a drive. `write` false only reads files already on it. */
  /** The Owner marks a folder on the computer as a system folder for everyone, or takes the mark away. */
  async hostSystemMark(path, on) {
    return (await this.post('/host/system-mark', { path, on })).json();
  }

  async hostSpeedTest(path, write = true) {
    return (await this.post('/host/speedtest', { path, write })).json();
  }

  // ---- A cloud bucket: files kept with a storage provider (see bucket.js) ----

  /** { connected, endpoint, bucket, publicUrl, keyId, quota }. The keys themselves stay on the box. */
  async bucketStatus() {
    return (await this.call('/bucket')).json();
  }

  /** Hands the box a bucket's address and keys. It keeps them only if the provider accepts them. */
  async bucketConnect(details) {
    return (await this.post('/bucket/connect', details)).json();
  }

  /** The box forgets the keys. Nothing in the bucket changes. */
  async bucketDisconnect() {
    return (await this.call('/bucket/disconnect', { method: 'POST' })).json();
  }

  /** { used, objects, quota, complete }: what the whole bucket holds. */
  async bucketUsage() {
    return (await this.call('/bucket/usage')).json();
  }

  /** The text of a small file in the bucket, or null when there is no such file. */
  async bucketRead(key) {
    try {
      return await (await this.call(`/bucket/file?path=${encodeURIComponent(key)}`)).text();
    } catch (err) {
      if (err?.message === NOT_FOUND) return null;
      throw err;
    }
  }

  /** Replaces a small text file in the bucket, or makes it. */
  async bucketWrite(key, text) {
    return this.toBucketNode(await (await this.call(`/bucket/write?path=${encodeURIComponent(key)}`, { method: 'PUT', body: text })).json());
  }

  // ---- Automation Stable: automations in Clonewars VMs (box started with --clonewars) ----

  async clones() {
    return (await this.call('/clones')).json();
  }

  /** The Android phones plugged into the box, with what each says of itself. */
  async docked() {
    return (await this.call('/docked')).json();
  }

  /** @returns {Promise<string>} an object URL of a docked phone's screen right now; revoke it when replaced */
  async dockedScreen(serial) {
    const res = await this.call(`/docked/screen?serial=${encodeURIComponent(serial)}`);
    return URL.createObjectURL(await res.blob());
  }

  /** action: { action: tap|longPress|swipe|key|text, ... } in the phone's pixels. @returns { skipped } characters left out */
  /** What a docked phone's screen shows, in words: { app, items: [{ text, label, id, tappable, x, y }], more }. */
  async dockedWords(serial) {
    return (await this.call(`/docked/words?serial=${encodeURIComponent(serial)}`)).json();
  }

  async dockedInput(serial, action) {
    return (await this.post('/docked/input', { serial, ...action })).json();
  }

  /** Dark mode on a docked phone (lowest brightness, never sleeping while plugged in), or back
   * to what it had (castled/src/docked/dark.rs). @returns { serial, dark } */
  async dockedDark(serial, on) {
    return (await this.post('/docked/dark', { serial, on: Boolean(on) })).json();
  }

  /** A docked phone's saved tasks and whether they run on it now (castled/src/docked/tasks.rs):
   * { serial, tasks: [{ name, command }], restart, running: true|false|null, log: [line] }. */
  async dockedTasks(serial) {
    return (await this.call(`/docked/tasks?serial=${encodeURIComponent(serial)}`)).json();
  }

  /** Saves a phone's list (an empty one forgets it). A running list changes on its next Start. */
  async dockedTasksSave(serial, tasks, restart) {
    return (await this.post('/docked/tasks/save', { serial, tasks, restart: Boolean(restart) })).json();
  }

  /** Pushes the saved list to the phone and starts it there, unless it already runs. */
  async dockedTasksStart(serial) {
    return (await this.post('/docked/tasks/start', { serial })).json();
  }

  async dockedTasksStop(serial) {
    return (await this.post('/docked/tasks/stop', { serial })).json();
  }

  // ---- Deployments: plans of person steps and machine steps, and their runs (deployments.rs) ----

  async deployments() {
    return (await this.call('/deployments')).json();
  }

  /** What machine steps can do, for the editor. */
  async deploymentCatalog() {
    return (await this.call('/deployments/catalog')).json();
  }

  /** Makes a deployment (no id) or changes one of the box's own. Returns it as saved. */
  async deploymentSave(def) {
    return (await this.post('/deployments/save', def)).json();
  }

  async deploymentDelete(id) {
    return (await this.post('/deployments/delete', { id })).json();
  }

  /** Starts a run. `phone` is the docked phone's id, for a deployment run against one. */
  async deploymentStart(deployment, phone = '') {
    return (await this.post('/deployments/start', { deployment, phone })).json();
  }

  /** Runs, newest first; only one deployment's when it is named. */
  async deploymentRuns(deployment = '') {
    return (await this.call(`/deployments/runs?deployment=${encodeURIComponent(deployment)}`)).json();
  }

  async deploymentRun(id) {
    return (await this.call(`/deployments/run?id=${encodeURIComponent(id)}`)).json();
  }

  /** act: confirm, run, run-through, retry or skip. extra: { answer } or { reason }. */
  async deploymentStep(run, step, act, extra = {}) {
    return (await this.post('/deployments/step', { run, step, act, ...extra })).json();
  }

  async deploymentStop(run) {
    return (await this.post('/deployments/stop', { run })).json();
  }

  /** Turns Automation Stable on in a running box. The box finds its own clonewars folder. */
  async clonesEnable() {
    return (await this.call('/clones/enable', { method: 'POST' })).json();
  }

  /** Starts one bot of an automation. An empty bot means its first one. */
  async cloneStart(id, bot = '') {
    return (await this.post('/clones/start', { id, bot })).json();
  }

  async cloneStop(id, bot = '') {
    return (await this.post('/clones/stop', { id, bot })).json();
  }

  /** Creates an automation (no id) or changes one. Returns it as the box now has it. */
  async cloneAutomationSave(def) {
    return (await this.post('/clones/automation/save', def)).json();
  }

  /** @returns the automations that are left */
  /** Clears what an automation's runs found (rows, pictures, kept pages, logs); the automation stays. */
  async cloneClearResults(id) {
    return (await this.post('/clones/results/clear', { id })).json();
  }

  async cloneAutomationDelete(id) {
    return (await this.post('/clones/automation/delete', { id })).json();
  }

  /** Adds a bot (empty bot id) or saves one's name and sign-in values. */
  async cloneBotSave(id, bot, name, values) {
    return (await this.post('/clones/bot/save', { id, bot, name, values })).json();
  }

  async cloneBotDelete(id, bot) {
    return (await this.post('/clones/bot/delete', { id, bot })).json();
  }

  /** The operating systems the box can boot, the machines it has, and recent launch times. */
  async cloneMachines() {
    return (await this.call('/clones/machines')).json();
  }

  /** body: { target, mode: existing|new|temporary, machine, name, memoryGb, cores, fresh, apt, pacman, rootCommands, userCommands, paths } */
  async cloneMachineStart(body) {
    return (await this.post('/clones/machine/start', body)).json();
  }

  async cloneMachineStop(id) {
    return (await this.post('/clones/machine/stop', { id })).json();
  }

  async cloneMachineDelete(id) {
    return (await this.post('/clones/machine/delete', { id })).json();
  }

  /** @returns {Promise<string>} an object URL of the machine's screen right now; revoke it when replaced */
  /** Live control of a machine in a container: { url } of a viewer behind a one-time password, or off. */
  async cloneLive(key, on) {
    return (await this.post('/clones/live', { key, on })).json();
  }

  async cloneScreen(id) {
    const res = await this.call(`/clones/screen?path=${encodeURIComponent(id)}`);
    return URL.createObjectURL(await res.blob());
  }

  /** A tap, long press (right button on a desktop), swipe, scroll, key or text on a running machine, in its picture's pixels. */
  async cloneInput(key, action) {
    return (await this.post('/clones/input', { key, ...action })).json();
  }

  /** What the box has for running machines: { on, loopback, folder, os, docker, qemu, pwsh }. */
  async cloneHost() {
    return (await this.call('/clones/host')).json();
  }

  /** Checks a Castle script without running it: { ok, problems: [{ line, message }], python, ... }. */
  async cloneScriptCheck(script) {
    return (await this.post('/clones/script/check', { script })).json();
  }

  /** An automation's runs, the rows its datasets hold now, its tracked values and its update. */
  async cloneResults(id) {
    return (await this.call(`/clones/results?path=${encodeURIComponent(id)}`)).json();
  }

  /** @returns {Promise<string>} an object URL of a picture a run took ("<run>/<n>"); revoke it when done */
  async cloneResultShot(path) {
    const res = await this.call(`/clones/results/shot?path=${encodeURIComponent(path)}`);
    return URL.createObjectURL(await res.blob());
  }

  /** @returns {Promise<string>} the HTML of a page a run kept ("<run>/<n>"), as text */
  async cloneResultPage(path) {
    const res = await this.call(`/clones/results/page?path=${encodeURIComponent(path)}`);
    return res.text();
  }

  // ---- Network: the box's own connection ----

  async network() {
    return (await this.call('/network')).json();
  }

  /**
   * The link between this device and the box: the round trip (the median of a few hellos)
   * and how fast data goes each way, measured from here. Grows the test until it takes long
   * enough to mean something. `onStep` hears 'ping', 'down', 'up'.
   * @returns {Promise<{ pingMs: number, downBps: number, upBps: number, at: number }>}
   */
  async deviceLinkTest(onStep = () => {}) {
    const ENOUGH_MS = 1500;
    const PINGS = 5;
    onStep('ping');
    const times = [];
    for (let i = 0; i < PINGS; i++) {
      const start = performance.now();
      await boxFetch(this, `${this.url}${API_BASE}/hello`, { cache: 'no-store' });
      times.push(performance.now() - start);
    }
    times.sort((a, b) => a - b);
    const pingMs = times[Math.floor(times.length / 2)];

    onStep('down');
    let downBps = 0;
    for (let bytes = 2 * 1024 * 1024; bytes <= 128 * 1024 * 1024; bytes *= 4) {
      const start = performance.now();
      const res = await this.call(`/link/down?bytes=${bytes}`);
      const got = (await res.arrayBuffer()).byteLength;
      const ms = performance.now() - start;
      downBps = (got / ms) * 1000;
      if (ms >= ENOUGH_MS) break;
    }

    onStep('up');
    let upBps = 0;
    for (let bytes = 1024 * 1024; bytes <= 64 * 1024 * 1024; bytes *= 4) {
      const body = new Uint8Array(bytes);
      for (let i = 0; i < bytes; i += 65536) crypto.getRandomValues(body.subarray(i, Math.min(bytes, i + 65536)));
      const start = performance.now();
      await this.call('/link/up', { method: 'POST', body, headers: { 'Content-Type': 'application/octet-stream' } });
      const ms = performance.now() - start;
      upBps = (bytes / ms) * 1000;
      if (ms >= ENOUGH_MS) break;
    }
    return { pingMs, downBps, upBps, at: Date.now() };
  }

  /** Takes 10 to 30 seconds: the box downloads and uploads test data. */
  async networkSpeedTest() {
    return (await this.call('/network/speedtest', { method: 'POST' })).json();
  }

  async networkProvider() {
    return (await this.call('/network/provider')).json();
  }

  // ---- Sites: websites the box serves from vault folders (castled/src/sites.rs) ----

  /** @returns {Promise<{ sites: object[] }>} */
  async sites() {
    return (await this.call('/sites')).json();
  }

  /** Adds a site, or changes one (with its id). Answers the site as it is now. */
  async siteSave(site) {
    return (await this.post('/sites/save', site)).json();
  }

  async siteDelete(id) {
    await this.post('/sites/delete', { id });
  }

  /** The site's last requests, newest first. @returns {Promise<{ requests: object[] }>} */
  async siteRequests(id) {
    return (await this.call(`/sites/requests?id=${encodeURIComponent(id)}`)).json();
  }

  // ---- Settings kept on the box, and facts about the box ----

  async settings() {
    return (await this.call('/settings')).json();
  }

  async saveSettings(changes) {
    const res = await this.call('/settings', { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(changes) });
    return res.json();
  }

  async boxInfo() {
    return (await this.call('/box')).json();
  }

  /** Where the vault is and where it could be: { current, canChoose, missing, places: [{ id, name, path, free, total, current, hasVault }] } */
  async storagePlaces() {
    return (await this.call('/storage/places')).json();
  }

  /** Moves the vault to a place by its id. The box restarts there; files are not moved. */
  async storagePlaceChoose(id) {
    return (await this.post('/storage/place', { id })).json();
  }

  /**
   * The storage root (castled storage.rs): where everyone's files live.
   * { root, vault, there, folders, user, shared, moving, old: [path], canSet }. null on a box
   * that has none to offer (older, or Master is off).
   */
  async storageRoot() {
    try {
      return await (await this.call('/storage/root')).json();
    } catch (err) {
      if (err?.status === 404 || err?.status === 405 || err?.status === 403) return null;
      throw err;
    }
  }

  /**
   * The Owner sets the storage root (`move: false`, the first time) or moves it to another
   * folder (`move: true`: a background copy, read back, then the switch; the old copy stays).
   * Answers { root, job? }.
   */
  async storageRootSet(path, move = false) {
    return (await this.post('/storage/root', { path, move })).json();
  }

  /**
   * Hides one of the eight folders from this person's My Drive top, or shows it again (each
   * person's own; nothing on the disk changes). Answers { hidden: [name] }.
   */
  async hideFolder(name, hidden) {
    return (await this.post('/me/folders', { name, hidden })).json();
  }

  /** Stops listing an old copy a move left behind. Nothing on the disk is touched. */
  async storageRootForget(path) {
    return (await this.post('/storage/root/forget', { path })).json();
  }

  /** Processor, memory, disk and uptime of the machine the box runs on. */
  async system() {
    return (await this.call('/system', { within: QUICK_MS })).json();
  }

  // ---- The box itself: its inventory, terminal and screen (castled/src/inventory.rs, relay.rs) ----

  /** The reports about the machine: { available, reason, reports: [{ id, label, about }] } */
  async hostInventory() {
    return (await this.call('/host/inventory', { within: QUICK_MS })).json();
  }

  /** One report: { id, at, columns, rows, limited } */
  async hostInventoryReport(id) {
    return (await this.call(`/host/inventory/report?id=${encodeURIComponent(id)}`, { within: REPORT_MS })).json();
  }

  /** Whether this box has its terminal and screen set up: { terminal, screen, reason } */
  async hostConsole() {
    return (await this.call('/host/console', { within: QUICK_MS })).json();
  }

  /** What the box is doing now: processor, memory, each disk's reads and writes, network, busiest processes, failed units (castled/src/activity.rs). */
  async hostActivity() {
    return (await this.call('/host/activity', { within: QUICK_MS })).json();
  }

  /** Which programs are reading and writing the disks: { available, reason?, writers: [{ pid, name, account, command, writeBytesPerSec, readBytesPerSec }] } */
  async hostActivityWriters() {
    return (await this.call('/host/activity/writers', { within: QUICK_MS })).json();
  }

  /** Home > Specs > Updates: cached OS update overview, kernel state, pending packages and history. */
  async hostUpdates() {
    return (await this.call('/host/updates', { within: QUICK_MS })).json();
  }

  /** Explicit on-demand check for pending OS updates (read-only mirror sync into private check DB). */
  async hostUpdatesCheck() {
    return (await this.post('/host/updates/check', {})).json();
  }

  /** Explicit system upgrade through /opt/castle/bin/castle-update. */
  async hostUpdatesApply() {
    return (await this.post('/host/updates/apply', {})).json();
  }

  /** Switch between explicit-only (auto=false) and daily 06:20 timer (auto=true). */
  async hostUpdatesPolicy(auto) {
    return (await this.post('/host/updates/policy', { auto: Boolean(auto) })).json();
  }

  /** Metadata and Arch packaging commits/changelog for one package. */
  async hostUpdatesChangelog(pkg) {
    return (await this.call(`/host/updates/changelog?pkg=${encodeURIComponent(pkg)}`, { within: REPORT_MS })).json();
  }

  /** Connects to the box's terminal or screen; answers the connection's id. */
  async relayOpen(kind) {
    const door = kind === 'screen' ? 'screen' : kind === 'torrents' ? 'torrents' : 'terminal';
    const { id } = await (await this.post(`/host/${door}/open`, {})).json();
    return id;
  }

  /** What the box sends on a connection: a response whose body keeps arriving. */
  relayOut(id, signal) {
    return this.call(`/host/relay/out?id=${encodeURIComponent(id)}`, { signal });
  }

  /** What the app sends on a connection. */
  async relayIn(id, bytes) {
    await this.call(`/host/relay/in?id=${encodeURIComponent(id)}`, { method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: bytes });
  }

  async relayClose(id) {
    await this.post('/host/relay/close', { id });
  }

  // ---- Security: checks, the activity record, the token, audits ----

  async security() {
    return (await this.call('/security')).json();
  }

  async securityLog(limit) {
    return (await this.call(`/security/log?limit=${limit}`)).json();
  }

  async securityVerify() {
    return (await this.call('/security/verify', { method: 'POST' })).json();
  }

  /** Security > Global log: the box's own story (starts, shutdowns, power cuts, network, updates, sign-ins). */
  async globalLog({ limit = 1000, group = '', ...filters } = {}) {
    const query = new URLSearchParams({ limit: String(limit) });
    if (group) query.set('group', group);
    for (const [key, value] of Object.entries(filters)) {
      if (value != null && value !== '') query.set(key, String(value));
    }
    const result = await (await this.call(`/security/global?${query}`)).json();
    if (result.total != null || filters.offset == null) return result;
    const legacy = await (await this.call('/security/global?limit=5000')).json();
    return { ...legacy, ...localLogPage(legacy.entries, { limit, group, ...filters }), legacy: true };
  }

  /** Security > Lockdown (castled/src/lockdown.rs): { available, on, since, why }. */
  async lockdown() {
    return (await this.call('/security/lockdown')).json();
  }

  async setLockdown(on) {
    return (await this.post('/security/lockdown', { on })).json();
  }

  async globalVerify() {
    return (await this.call('/security/global/verify', { method: 'POST' })).json();
  }

  /** What a sign-in in the global log ran: its session's commands and how each ended. */
  async globalSession(seq) {
    return (await this.call(`/security/global/session?seq=${encodeURIComponent(seq)}`)).json();
  }

  /** Settings > Notifications: the box's hosted apps, and whether this person is told of each one's own work (castled/src/notices.rs). */
  async notices() {
    return (await this.call('/me/notices')).json();
  }

  async setNotice(app, tell) {
    const res = await this.call('/me/notices', { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ app, tell }) });
    return res.json();
  }

  // ---- Links and Downloads: the box downloads for people (castled/src/downloads.rs) ----

  async downloads() {
    return (await this.call('/downloads')).json();
  }

  /** Reads pasted addresses with nothing sent to any of them. */
  async downloadsLook(text) {
    return (await this.post('/downloads/look', { text })).json();
  }

  /** Asks the server about one address, through `route` (home or mullvad), without downloading the file. */
  async downloadsCheck(url, route = 'home') {
    return (await this.post('/downloads/check', { url, route })).json();
  }

  async downloadsStart(ask) {
    return (await this.post('/downloads/start', ask)).json();
  }

  async downloadsAct(job, item, action, to = '') {
    return (await this.post('/downloads/act', { job, item, action, to })).json();
  }

  async downloadsSpeedTest(route = 'home') {
    return (await this.post('/downloads/speedtest', { route })).json();
  }

  /**
   * Follows every download live: calls `onData(overview)` with each change until `signal`
   * aborts or the line drops (then it resolves; the caller decides whether to follow again).
   */
  async followDownloads(onData, signal) {
    const res = await this.send(this.url + API_BASE + '/downloads/stream', { headers: { ...(this.cookie ? {} : { Authorization: `Bearer ${this.token}` }), Accept: 'text/event-stream' }, signal, cache: 'no-store' });
    // A self-hosted castle reached through castle.dogs.red holds no line open: ask now and then instead.
    if (liveOff(res)) return 'off';
    if (!res.ok || !res.body) throw new Error(res.status === 403 ? 'Only an admin can see downloads' : 'The box did not answer');
    const reader = res.body.getReader();
    const decoder = new TextDecoder();
    let buffer = '';
    for (;;) {
      const { value, done } = await reader.read();
      if (done) return;
      buffer += decoder.decode(value, { stream: true });
      let cut;
      while ((cut = buffer.indexOf('\n\n')) >= 0) {
        const block = buffer.slice(0, cut);
        buffer = buffer.slice(cut + 2);
        if (!/^event: downloads$/m.test(block)) continue;
        const data = /^data: (.*)$/m.exec(block)?.[1];
        try {
          if (data) onData(JSON.parse(data));
        } catch {
          /* a half line: the next change brings it whole */
        }
      }
    }
  }

  /** Later: notes and links kept for later. Read from the addresses alone; nothing is fetched. */
  async later() {
    return (await this.call('/later')).json();
  }

  async laterAdd(text) {
    return (await this.post('/later/add', { text })).json();
  }

  async laterEdit(id, change) {
    return (await this.post('/later/edit', { id, ...change })).json();
  }

  /** Settings > Add-ons: the outside software Castle uses, and the install going on. */
  async addons() {
    return (await this.call('/addons')).json();
  }

  async addonInstall(id) {
    return (await this.post('/addons/install', { id })).json();
  }

  /** Mullvad through castle-net: the tunnel's state. */
  async mullvad() {
    return (await this.call('/mullvad')).json();
  }

  /** status, relays, login (account), logout (account), connect (place), disconnect. */
  async mullvadAsk(body) {
    return (await this.post('/mullvad', body)).json();
  }

  // ---- Torrents: the box's qBittorrent, sealed into Mullvad (castled/src/torrents.rs) ----

  /** { client, door, settings, torrents, connections, dl, up, raiseTotal, window } */
  async torrents() {
    return (await this.call('/torrents', { within: QUICK_MS })).json();
  }

  /** Adds a torrent: { magnet } or { file: base64, fileName }. Answers it, as listed. */
  async torrentAdd(body) {
    return (await this.post('/torrents/add', body)).json();
  }

  /** stop, start, remove (the files stay), delete (with its files), recheck, reannounce. */
  async torrentAct(hash, action) {
    return (await this.post('/torrents/act', { hash, action })).json();
  }

  /** { trackers: [{ url, working, message, peers, verdict }], webSeeds: [{ url, verdict }] } */
  async torrentTrackers(hash) {
    return (await this.call(`/torrents/trackers?hash=${encodeURIComponent(hash)}`, { within: QUICK_MS })).json();
  }

  async torrentSettingsSave(settings) {
    return (await this.post('/torrents/settings', settings)).json();
  }

  /** The one-tap raise: which is perTorrent or total. Answers the settings. */
  async torrentRaise(which, to) {
    return (await this.post('/torrents/raise', { which, to })).json();
  }

  /**
   * Follows what happens to this person's torrents: calls `on(event, data)` for hello,
   * notice and progress until `signal` aborts or the line drops (then it resolves).
   */
  async followTorrents(on, signal) {
    const res = await this.send(this.url + API_BASE + '/torrents/notices', { headers: { ...(this.cookie ? {} : { Authorization: `Bearer ${this.token}` }), Accept: 'text/event-stream' }, signal, cache: 'no-store' });
    if (res.status === 401 || res.status === 403) return 'refused';
    if (liveOff(res)) return 'off';
    if (!res.ok || !res.body) throw new Error('The box did not answer');
    const reader = res.body.getReader();
    const decoder = new TextDecoder();
    let buffer = '';
    for (;;) {
      const { value, done } = await reader.read();
      if (done) return 'ended';
      buffer += decoder.decode(value, { stream: true });
      let cut;
      while ((cut = buffer.indexOf('\n\n')) >= 0) {
        const block = buffer.slice(0, cut);
        buffer = buffer.slice(cut + 2);
        const event = /^event: (.*)$/m.exec(block)?.[1];
        const data = /^data: (.*)$/m.exec(block)?.[1];
        try {
          if (event && data) on(event, JSON.parse(data));
        } catch {
          /* a half line: skipped */
        }
      }
    }
  }

  /**
   * Replaces the box token. Every other device is signed out; this one keeps its session.
   * A box without sessions is kept with its new token, as before. Returns the new token, to
   * show once: it is how another device connects from now on. A device signed in with a
   * session gives the token in use now as `current`.
   */
  async securityRotate(current = '') {
    // A device signed in with a session proves it has the token in use now (see main.rs).
    const { token } = await (await this.post('/security/token/rotate', { token: current })).json();
    if (!this.session) {
      this.token = token;
      writeBox({ url: this.url, token });
    }
    return token;
  }

  // ---- What changed in the watched folders (castled/src/changes.rs) ----

  /** { folders, running, reports: [{ at, folder, first, files, added, removed, changed, items }] } */
  async changes() {
    return (await this.call('/changes')).json();
  }

  /** Looks now instead of tonight; the look runs in the background. */
  async changesCheck() {
    return (await this.call('/changes/check', { method: 'POST' })).json();
  }

  // ---- People: accounts on this box (castled/src/people.rs) ----

  /** { me, people: [{ id, name, role, hasPassword, created }] } */
  async people() {
    return (await this.call('/people')).json();
  }

  /** An admin adds a person with a first password; their private folder comes with them. */
  async peopleAdd(name, password, role = 'member') {
    return (await this.post('/people/add', { name, password, role })).json();
  }

  /** Changes this person's own password. */
  async peoplePassword(old, next) {
    return (await this.post('/people/password', { old, new: next })).json();
  }

  async peopleRename(id, name) {
    return (await this.post('/people/rename', { id, name })).json();
  }

  /**
   * The Owner lets a person have Master, or takes it back (castled/src/master.rs). Only the
   * Owner's device may call it. Answers the person.
   */
  async peopleMaster(id, on) {
    return (await this.post('/people/master', { id, on })).json();
  }

  /**
   * Master on this device: { may, on, until, needsPassword }, or null on a box from before
   * Master (there an admin has the box's storage as before).
   */
  async master() {
    return (await this.sessionCheck()).master || null;
  }

  /** Turns Master on (with the person's own password) or off for this device. Answers like `master`. */
  async masterSet(on, password = '') {
    return (await this.post('/master', { on, password })).json();
  }

  async peopleRemove(id) {
    await this.post('/people/remove', { id });
  }

  /**
   * Through the public door: an address at castle.dogs.red that signs the device's browser in
   * as this same person for one minute and goes on to `next` (/<castle>/apps/...), since the
   * browser's own sign-in may have ended (castled/src/door.rs, POST /handoff). Null when this
   * session cannot (at home, a cookie session, or a box from before hand-offs).
   */
  async handoff(next) {
    if (!this.door || this.cookie) return null;
    try {
      const answer = await (await this.post('/handoff', { next })).json();
      return typeof answer?.url === 'string' && answer.url.startsWith('https://') ? answer.url : null;
    } catch {
      return null;
    }
  }

  // ---- The public door: invites and join requests (castled/src/door.rs, kept at castle.dogs.red) ----

  /**
   * { on, name, address, door, requests: [{ person, name, status, asked, providers, local,
   * invite, label, role, grants }], invites }. `role: 'owner'` is the Owner linking their own
   * Castle account, confirmed like any request.
   */
  /**
   * The devices allowed through castle.dogs.red, the ones waiting, and the newest calls that
   * came that way (castled/src/door/devices.rs): { on, devices: [{ id, person, name, device,
   * place, at, by, code, current, active }], pending: [...], recent: [{ at, until, count,
   * person, device, place, category, allowed }] }. A member gets their own only.
   */
  async doorDevices() {
    return (await this.call('/door/devices')).json();
  }

  /** 'allow' or 'deny' a waiting device; 'revoke' an allowed one (its sessions end). */
  async decideDoorDevice({ id, person }, action) {
    return (await this.post('/door/devices', { id, person, action })).json();
  }

  /**
   * At home, on the castle computer or over Tailscale: this device is the person's own
   * through castle.dogs.red too, with nobody asked. The box takes it from its Owner only
   * (and once from a member signed in before devices were approved); anyone else's is
   * refused, which is fine. Never through the door.
   */
  async enrollDevice() {
    if (this.door || !canKeepKey()) return false;
    try {
      await this.post('/door/devices/enroll', { publicKey: (await deviceKey()).publicKey });
      return true;
    } catch {
      return false;
    }
  }

  async doorStatus() {
    return (await this.call('/door')).json();
  }

  /**
   * A new invite link. Accepts `{ label?, expires?, expiresIn?, maxUses?, onePerson?, grants?,
   * note? }` (or legacy positional args). Answers `{ invite, url }`.
   */
  async doorInvite(options, maxUses, label = '', grants = null) {
    const body =
      options && typeof options === 'object'
        ? options
        : { expiresIn: options, maxUses, ...(label ? { label } : {}), ...(grants ? { grants } : {}) };
    return (await this.post('/door/invites', body)).json();
  }

  /** Edits an invite's label, expiry, maxUses, onePerson, note or grant preset. Admins only. */
  async doorInviteEdit(patch) {
    return (await this.post('/door/invites/edit', patch)).json();
  }

  /** What one person may open: { storage: { shared, home, folders }, apps }. Admins only. */
  async personGrants(id) {
    return (await this.call(`/people/${encodeURIComponent(id)}/grants`)).json();
  }

  /** Sets what one person may open. It takes effect on their next call; nobody is signed out. */
  async setPersonGrants(id, grants) {
    return (await this.call(`/people/${encodeURIComponent(id)}/grants`, { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(grants) })).json();
  }

  /** The castle's own page at castle.dogs.red/<castle>, as the Owner last saved it (lib/page.js). */
  async doorPage() {
    return (await this.call('/door/page')).json();
  }

  /** Saves the castle's page: the box checks it, then sends it to castle.dogs.red. */
  async doorPageSave(page) {
    return (await this.call('/door/page', { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(page) })).json();
  }

  /** A one-use address for the Owner to link this castle to their Castle account: { code, url, expires_in }. */
  async doorLink() {
    return (await this.post('/door/link', {})).json();
  }

  /**
   * The apps on this box (its registry), who may open each, and the devices waiting to open
   * a sensitive one: { apps: [{ id, title, sensitive, granted }], pending: [{ session, app,
   * person, name, device, address, asked }] }.
   */
  async doorApps() {
    return (await this.call('/door/apps')).json();
  }

  /** Lets one device open a sensitive app, or refuses it. */
  async doorAppDecide(session, app, approve) {
    return (await this.post('/door/apps/decide', { session, app, approve })).json();
  }

  /**
   * What this session may open: { admin, door, grants, apps } (castled, GET /me on both
   * doors). An older box has no such call: null, and the app falls back to admin or member.
   */
  async me() {
    try {
      return await (await this.call('/me', { within: QUICK_MS })).json();
    } catch (err) {
      if (err?.status === 404 || err?.status === 405) return null;
      throw err;
    }
  }

  async doorRevoke(id) {
    return (await this.post('/door/invites/revoke', { id })).json();
  }

  /**
   * Approve or deny a join request (or end an approved member's way in). Optionally applies
   * edited grants on approval. `device`: the waiting device the request showed
   * (`joiningDevice.id`), which comes in with a new member; `owner`: what the request said it
   * was, so nothing between can turn a member's request into an owner link.
   */
  async doorDecide(person, approve, grants = null, device = undefined, owner = false) {
    return (await this.post('/door/decide', { person, approve, owner, ...(device ? { device } : {}), ...(approve && grants ? { grants } : {}) })).json();
  }

  // ---- Shared spaces and share links (castled/src/spaces.rs) ----

  /** The shared spaces this person is in: [{ id, name, members, madeBy, created }]. */
  async spaces() {
    return (await this.call('/spaces')).json();
  }

  async spacesAdd(name, members) {
    return (await this.post('/spaces/add', { name, members })).json();
  }

  async spacesMembers(id, members) {
    return (await this.post('/spaces/members', { id, members })).json();
  }

  async spacesRemove(id) {
    await this.post('/spaces/remove', { id });
  }

  /** A share link for one vault file: resolves to the whole address, to copy. */
  async shareLink(id, days = 0) {
    const { url } = await (await this.post('/share', { id, days })).json();
    return this.href(url);
  }

  /** This person's share links: [{ hint, id, created, ends }]. */
  async shares() {
    return (await this.call('/shares')).json();
  }

  async shareEnd(hint) {
    return (await this.post('/share/end', { hint })).json();
  }

  // ---- Sessions: the devices signed in to this box (castled/src/sessions.rs) ----

  /** [{ id, device, created, lastSeen, ends, current }], the one used most recently first. */
  async sessions() {
    return (await this.call('/sessions')).json();
  }

  /** Signs out one device ({ id }) or every device but this one ({ others: true }). */
  async sessionsEnd(which) {
    return (await this.post('/sessions/end', which)).json();
  }

  /** Asks the box whether this device is still signed in. Throws (and signs out) when it is not. */
  async sessionCheck() {
    return (await this.call('/session')).json();
  }

  /** Signs this device out: the box ends the session, then this device forgets it. */
  /**
   * Ends this device's session. In a browser through a castle's door, `account` also signs the
   * Castle account out (Sign out); without it the browser goes back to the castles (Leave).
   */
  async signOut({ account = false } = {}) {
    if (this.cookie) {
      let heard = false;
      try {
        const res = await this.send(`${this.url}${API_BASE}/signout`, {
          method: 'POST',
          credentials: 'same-origin',
          headers: { 'X-Castle-Door': '1' },
        });
        heard = res.ok;
      } catch {
        /* redirect either way */
      }
      await forgetDevice(this.url);
      if (typeof location !== 'undefined') {
        if (account) {
          await fetch(`${location.origin}/api/door/signout`, { method: 'POST', credentials: 'same-origin' }).catch(() => {});
          location.assign(`${location.origin}/account?out`);
        } else {
          location.assign(`${location.origin}/account`);
        }
      }
      return heard;
    }
    const box = { url: this.url, session: this.session, door: this.door };
    this.token = '';
    this.guarded = false;
    const heard = await endSession(box);
    dropSession(this.url);
    return heard;
  }

  async securityAudits() {
    return (await this.call('/security/audits')).json();
  }

  // ---- The access log: every call the box answered (castled/src/access.rs) ----

  /**
   * One page of the access log, newest first: { entries, next }. `filter` takes from, to,
   * person, device, addr, status ('denied', '4xx', ...), method, path, q, before (the
   * `next` of the page before) and limit; empty values are left out.
   */
  async accessLog(filter = {}) {
    return (await this.call(`/security/access?${accessQuery(filter)}`)).json();
  }

  /** { total, denied, errors, distinctAddresses, newAddresses, devices, hours, addresses, people } */
  async accessSummary(hours = 24) {
    return (await this.call(`/security/access/summary?hours=${hours}`)).json();
  }

  /** The matching entries as one CSV or JSONL file, as a Blob to save. */
  async accessExport(filter = {}, format = 'csv') {
    return (await this.call(`/security/access/export?${accessQuery({ ...filter, format })}`)).blob();
  }

  /** { intact, entries, files, head, prunedBefore, brokenAt, brokenFile, brokenLine } */
  async accessVerify() {
    return (await this.call('/security/access/verify', { method: 'POST' })).json();
  }

  /** The box's own sign-ins from its journal: { available, reason, since, entries, history } */
  async boxLogins(days = 7) {
    return (await this.call(`/security/logins?days=${days}`)).json();
  }

  async securityAudit(id) {
    return (await this.post('/security/audits/run', { id })).json();
  }

  // ---- Presence: radar nodes on the walls (see castled/src/presence.rs, gatehouse/) ----

  /** { nodes, rooms, events, now, targetLife, offlineAfter } */
  async presence() {
    return (await this.call('/presence')).json();
  }

  /** { node, key }: the key is shown once and the box never gives it out again. */
  async presenceNodeAdd(node) {
    return (await this.post('/presence/node/add', node)).json();
  }

  async presenceNodeUpdate(changes) {
    return (await this.post('/presence/node/update', changes)).json();
  }

  async presenceNodeRemove(id) {
    await this.post('/presence/node/remove', { id });
  }

  /** A new key for a node; the old one stops working. { key } */
  async presenceNodeRekey(id) {
    return (await this.post('/presence/node/rekey', { id })).json();
  }

  // ---- Machines: what was installed and changed on the box and the PCs that report to it
  //      (see castled/src/watch.rs) ----

  /** { machines, days, looking, unavailable, lookEvery } */
  async watch() {
    return (await this.call('/watch')).json();
  }

  /**
   * One page of events, newest first: { events, next }. `filter` takes machine, kind (one or
   * several, comma-separated), q, from, to, flagged, routine, before (the `next` of the page
   * before) and limit; empty values are left out.
   */
  async watchEvents(filter = {}) {
    return (await this.call(`/watch/events?${accessQuery(filter)}`)).json();
  }

  /** The matching events (the newest 1000) as one CSV or JSONL file, as a Blob to save. */
  async watchExport(filter = {}, format = 'csv') {
    return (await this.call(`/watch/export?${accessQuery({ ...filter, format })}`)).blob();
  }

  /** The box looks at itself now. { looking } */
  async watchCheck() {
    return (await this.post('/watch/check', {})).json();
  }

  /** { intact, events, head, brokenAt } */
  async watchVerify(id) {
    return (await this.post('/watch/verify', { id })).json();
  }

  /** { machine, key }: the key is shown once and the box never gives it out again. */
  async watchMachineAdd(name) {
    return (await this.post('/watch/machine/add', { name })).json();
  }

  async watchMachineRemove(id) {
    await this.post('/watch/machine/remove', { id });
  }

  /** A new key for a machine; the old one stops working. { key } */
  async watchMachineRekey(id) {
    return (await this.post('/watch/machine/rekey', { id })).json();
  }

  // ---- Calendar: each person's events (see castled/src/calendar.rs) ----
  // Times are the house's clock time: '2026-12-24T19:00', or '2026-12-24' for a whole day.

  /** [{ id, title, start, end, allDay, place, repeats, reminders }]: every time something
   *  happens from day `from` to day `to` ('YYYY-MM-DD', both included), repeats worked out. */
  async calendar(person, from, to) {
    const query = `person=${encodeURIComponent(person)}&from=${encodeURIComponent(from)}&to=${encodeURIComponent(to)}`;
    return (await this.call(`/calendar?${query}`)).json();
  }

  /** Every event as kept, repeat rules included, for editing. */
  async calendarEvents(person) {
    return (await this.call(`/calendar/events?person=${encodeURIComponent(person)}`)).json();
  }

  /** What is on next, for Home: up to `limit` times in the next `days` days. */
  async calendarUpcoming(person, days = 7, limit = 5) {
    return (await this.call(`/calendar/upcoming?person=${encodeURIComponent(person)}&days=${days}&limit=${limit}`)).json();
  }

  /** Adds an event (no id) or replaces one. Answers the event as kept. */
  async calendarSave(person, event) {
    return (await this.post('/calendar/save', { person, event })).json();
  }

  /** { deleted } */
  async calendarDelete(person, ids) {
    return (await this.post('/calendar/delete', { person, ids })).json();
  }

  /** Takes one time (its start) out of a repeating event. Answers the event. */
  async calendarSkip(person, id, start) {
    return (await this.post('/calendar/skip', { person, id, start })).json();
  }

  /** An .ics from a phone or another calendar. { added, updated, skipped, simplified, zoned } */
  async calendarImport(person, file) {
    const query = `person=${encodeURIComponent(person)}&name=${encodeURIComponent(file.name || 'calendar.ics')}`;
    return (await this.call(`/calendar/import?${query}`, { method: 'PUT', body: file })).json();
  }

  /** The calendar (or some events) as one .ics, as a Blob to save. */
  async calendarExport(person, ids = null) {
    const query = `person=${encodeURIComponent(person)}${ids ? `&ids=${encodeURIComponent(ids.join(','))}` : ''}`;
    return (await this.call(`/calendar/export?${query}`)).blob();
  }

  // ---- Contacts: each person's address book (see castled/src/contacts.rs) ----
  // `person` is the signed-in person's id; a box without accounts has only 'owner'.

  async contacts(person) {
    return (await this.call(`/contacts?person=${encodeURIComponent(person)}`)).json();
  }

  /** Adds a card (no id) or replaces one. Answers the card as kept. */
  async contactSave(person, contact) {
    return (await this.post('/contacts/save', { person, contact })).json();
  }

  /** { deleted } — the book is kept as it was first, so History can undo it. */
  async contactsDelete(person, ids) {
    return (await this.post('/contacts/delete', { person, ids })).json();
  }

  /** A .vcf from a phone, Google or iCloud. { added, skipped, empty } */
  async contactsImport(person, file) {
    const query = `person=${encodeURIComponent(person)}&name=${encodeURIComponent(file.name || 'contacts.vcf')}`;
    return (await this.call(`/contacts/import?${query}`, { method: 'PUT', body: file })).json();
  }

  /** The book (or some cards) as one .vcf, as a Blob to save. */
  async contactsExport(person, ids = null) {
    const query = `person=${encodeURIComponent(person)}${ids ? `&ids=${encodeURIComponent(ids.join(','))}` : ''}`;
    return (await this.call(`/contacts/export?${query}`)).blob();
  }

  /** [{ ids, reasons }]: cards that look like one person, the fullest first. */
  async contactDuplicates(person) {
    return (await this.call(`/contacts/duplicates?person=${encodeURIComponent(person)}`)).json();
  }

  /** Folds the other cards into the first. Answers the merged card. */
  async contactsMerge(person, ids) {
    return (await this.post('/contacts/merge', { person, ids })).json();
  }

  /** [{ at, reason, count }]: earlier copies of the book, newest first. */
  async contactHistory(person) {
    return (await this.call(`/contacts/history?person=${encodeURIComponent(person)}`)).json();
  }

  async contactsRestore(person, at) {
    return (await this.post('/contacts/restore', { person, at })).json();
  }

  /** A card's picture as an address the page can show, or null. Kept for the visit. */
  async contactPhoto(person, id, version = 0) {
    const key = `contact:${person}:${id}:${version}`;
    if (this.art.has(key)) return this.art.get(key);
    try {
      const blob = await (await this.call(`/contacts/photo?person=${encodeURIComponent(person)}&id=${encodeURIComponent(id)}`)).blob();
      this.art.set(key, URL.createObjectURL(blob));
    } catch {
      this.art.set(key, null);
    }
    return this.art.get(key);
  }

  /** Sets a card's picture from an image File, or takes it away with null. */
  async contactPhotoSet(person, id, file) {
    const query = `person=${encodeURIComponent(person)}&id=${encodeURIComponent(id)}`;
    const init = { method: 'PUT', body: file || new Blob([]), headers: { 'Content-Type': file?.type || 'application/octet-stream' } };
    return (await this.call(`/contacts/photo?${query}`, init)).json();
  }

  // ---- Phoenix: the cleaner and the set-up of a fresh Windows PC (see castled/src/phoenix.rs) ----

  /** Whether Phoenix can run on the box: { available, reason?, engine, isAdmin, android, canChange }. */
  async phoenixStatus() {
    return (await this.call('/phoenix')).json();
  }

  /** Android phones plugged into the box: { devices: [{ serial, state, model }] }. */
  async phoenixDevices() {
    return (await this.call('/phoenix/devices')).json();
  }

  /** What could be cleaned, rule by rule. Deletes nothing. `platform` is 'windows' or 'android'. */
  async phoenixScan(platform = 'windows', serial = '') {
    return (await this.call(`/phoenix/clean?platform=${encodeURIComponent(platform)}&serial=${encodeURIComponent(serial)}`)).json();
  }

  /** Deletes what the rules in `ids` cover, and only those. */
  async phoenixClean(platform, serial, ids) {
    return (await this.post('/phoenix/clean', { platform, serial: serial || '', ids })).json();
  }

  /** The app list, Phoenix's catalog, the account names and the hardening choices. */
  async phoenixSetup() {
    return (await this.call('/phoenix/setup')).json();
  }

  /** Saves any of { apps, computerName, adminName, userName, harden: { enabled, chosen } }. */
  async phoenixSaveSetup(body) {
    return (await this.call('/phoenix/setup', { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) })).json();
  }

  /** Chocolatey packages matching `q`: [{ id, title, version, summary, downloads }]. */
  async phoenixChoco(q) {
    return (await this.call(`/phoenix/choco?q=${encodeURIComponent(q)}`)).json();
  }

  /** The set-up script for the saved list: { script, apps, harden }. */
  async phoenixScript() {
    return (await this.post('/phoenix/script', {})).json();
  }

  /** A Windows answer file for the saved set-up: { xml, accounts, apps, warnings }. */
  async phoenixAnswerFile(adminPassword, userPassword = '') {
    return (await this.post('/phoenix/answerfile', { adminPassword, userPassword })).json();
  }

  // ---- Links: pages a person saved from the internet (see castled/src/links.rs) ----

  /** A person's links, newest first; with `q`, only those that hold every word of it. */
  async links(person, q = '') {
    return (await this.call(`/links?person=${encodeURIComponent(person)}&q=${encodeURIComponent(q)}`)).json();
  }

  /** One link with everything the box read: its text, its recipe, the addresses it named. */
  async link(person, id) {
    return (await this.call(`/links/item?person=${encodeURIComponent(person)}&id=${encodeURIComponent(id)}`)).json();
  }

  /** Saves an address (or shared words with one in them). The box reads the page before it answers. */
  async linkAdd(person, url, note = '') {
    return (await this.post('/links/add', { person, url, note })).json();
  }

  /** Reads a link's page again. */
  async linkRefresh(person, id) {
    return (await this.post('/links/refresh', { person, id })).json();
  }

  /** Changes what the person wrote on a link: { title, note, tags }, any of them. */
  async linkUpdate(person, id, changes) {
    return (await this.post('/links/update', { person, id, ...changes })).json();
  }

  async linkDelete(person, id) {
    await this.post('/links/delete', { person, id });
  }

  /** A link's picture as an address the page can show, or null. Kept for the visit. */
  async linkPicture(person, id) {
    const key = `link:${person}:${id}`;
    if (this.art.has(key)) return this.art.get(key);
    try {
      const blob = await (await this.call(`/links/picture?person=${encodeURIComponent(person)}&id=${encodeURIComponent(id)}`)).blob();
      this.art.set(key, URL.createObjectURL(blob));
    } catch {
      this.art.set(key, null);
    }
    return this.art.get(key);
  }

  // ---- Comms: each person's texts, calls, email and chats (see castled/src/comms.rs) ----

  /** { conversations, imports, importing, problem } */
  async comms(person) {
    return (await this.call(`/comms?person=${encodeURIComponent(person)}`)).json();
  }

  /** { conversation, messages, more }: the newest messages, or the ones before `before`. */
  async commsThread(person, id, before = null) {
    const query = `person=${encodeURIComponent(person)}&id=${encodeURIComponent(id)}${before ? `&before=${before}` : ''}`;
    return (await this.call(`/comms/thread?${query}`)).json();
  }

  /** [{ conversation, message }] */
  async commsSearch(person, q) {
    return (await this.call(`/comms/search?person=${encodeURIComponent(person)}&q=${encodeURIComponent(q)}`)).json();
  }

  async commsDelete(person, id) {
    await this.post('/comms/delete', { person, id });
  }

  /** An attachment (a picture, a recording) as an address the page can use. Kept for the visit. */
  async commsFile(person, name) {
    const key = `comms:${person}:${name}`;
    if (this.art.has(key)) return this.art.get(key);
    try {
      const blob = await (await this.call(`/comms/file?person=${encodeURIComponent(person)}&name=${encodeURIComponent(name)}`)).blob();
      this.art.set(key, URL.createObjectURL(blob));
    } catch {
      this.art.set(key, null);
    }
    return this.art.get(key);
  }

  /**
   * Sends an export to the box; it is read in the background (watch comms().importing).
   * The phone's time zone goes with it, for recordings named in local time.
   */
  async commsImport(person, file) {
    const query = `person=${encodeURIComponent(person)}&name=${encodeURIComponent(file.name)}&offset=${new Date().getTimezoneOffset()}`;
    return (await this.call(`/comms/import?${query}`, { method: 'PUT', body: file })).json();
  }

  // ---- Arcade: the games folder on the box (box started with --arcade) ----

  async arcadeSystems() {
    return (await this.call('/arcade')).json();
  }

  // ---- Arcade save data: every save file, its game, and every version recorded ----

  async arcadeSaves() {
    return (await this.call('/arcade/saves')).json();
  }

  /** Records every save that changed since it was last recorded. Reads the drive only. */
  async arcadeSavesRecord() {
    return (await this.call('/arcade/saves/record', { method: 'POST' })).json();
  }

  async arcadeSaveHistory(id) {
    return (await this.call(`/arcade/saves/history?path=${encodeURIComponent(id)}`)).json();
  }

  /** Puts a recorded version back in place of the save file on the games drive. */
  async arcadeSaveRestore(id, hash) {
    return (await this.post('/arcade/saves/restore', { id, hash })).json();
  }

  /** Turns Arcade on in a running box. The box looks for a Games folder on its drives. */
  async arcadeEnable() {
    return (await this.call('/arcade/enable', { method: 'POST' })).json();
  }

  async arcadeGames(system) {
    return (await this.call(`/arcade/games?system=${encodeURIComponent(system)}`)).json();
  }

  /** @returns {Promise<string | null>} an object URL for the game's image, or null if it has none */
  async arcadeArt(system, game, kind = 'boxart') {
    const key = `${system}:${game}:${kind}`;
    if (this.art.has(key)) return this.art.get(key);
    try {
      const query = `system=${encodeURIComponent(system)}&game=${game}&kind=${kind}`;
      const url = URL.createObjectURL(await (await this.call(`/arcade/art?${query}`)).blob());
      this.art.set(key, url);
      return url;
    } catch {
      return null;
    }
  }

  /** How fetching box art is going, or went: { running, wanted, found, missing, stopped }. */
  async arcadeArtStatus() {
    return (await this.call('/arcade/art/fetch')).json();
  }

  /** An admin has the box art fetched for every game that has none (castled arcade.rs). Answers at once. */
  async arcadeArtFetch() {
    this.art.clear();
    return (await this.post('/arcade/art/fetch', {})).json();
  }

  /** Starts a game on the box's machine. `disc` picks one disc of a multi-disc game. */
  async arcadePlay(system, game, disc = 0) {
    return (await this.post('/arcade/play', { system, game, disc })).json();
  }

  // ---- Play on the castle: a game the castle runs, shown here (castled/src/arcade_stream.rs;
  // the bytes: arcade-stream.js) ----

  /** { reason, systems: { [system]: what it lacks, '' for nothing }, playing: { id, title, mine, minutes } | null } */
  async arcadeStream() {
    return (await this.call('/arcade/stream')).json();
  }

  /** Starts a game on the castle. Resolves to { id, title }. */
  async arcadeStreamStart(system, game, disc = 0) {
    return (await this.post('/arcade/stream/start', { system, game, disc, away: !!this.door })).json();
  }

  /** The picture and the sound of a game, as one long answer to read. */
  arcadeStreamOut(id, signal) {
    return this.call(`/arcade/stream/out?id=${encodeURIComponent(id)}`, { signal });
  }

  /** What the player holds. */
  async arcadeStreamIn(id, bytes) {
    await this.call(`/arcade/stream/in?id=${encodeURIComponent(id)}`, { method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body: bytes });
  }

  /** @param {'save' | 'load' | 'pause' | 'resume'} act */
  async arcadeStreamDo(id, act) {
    await this.post('/arcade/stream/do', { id, act });
  }

  /** Ends the game the castle is playing. */
  async arcadeStreamStop(id) {
    if (!id) throw new Error('Update your castle before stopping this game.');
    await this.post('/arcade/stream/stop', { id });
  }

  // ---- Arcade on this computer: what a laptop needs to play a game itself, and its saves back
  // (castled/src/arcade_here.rs; what it is for: arcade-here.js) ----

  /** { castle, systems: { [id]: { emulator, statesOnly } } } */
  async arcadeHere() {
    return (await this.call('/arcade/here')).json();
  }

  /** What one disc of a game needs to be played elsewhere: its sets of files and its newest saves. */
  async arcadeHerePlan(system, game, disc = 0, signal) {
    return (await this.call(`/arcade/here/plan?system=${encodeURIComponent(system)}&game=${game}&disc=${disc}`, { signal })).json();
  }

  async arcadeHereFiles(set, stamp, signal) {
    return (await this.call(`/arcade/here/files?set=${encodeURIComponent(set)}&stamp=${stamp}`, { signal })).json();
  }

  /** @returns {Promise<{ bytes: Uint8Array, hash: string }>} `size` bytes of a set from `at`, and their SHA-256 */
  async arcadeHerePiece(set, stamp, at, size, signal) {
    const res = await this.call(`/arcade/here/piece?set=${encodeURIComponent(set)}&stamp=${stamp}&at=${at}&size=${size}`, { signal });
    return { bytes: new Uint8Array(await res.arrayBuffer()), hash: res.headers.get('x-castle-sha256') || '' };
  }

  async arcadeHereSave(hash, signal) {
    const res = await this.call(`/arcade/here/save?hash=${hash}`, { signal });
    return { bytes: new Uint8Array(await res.arrayBuffer()) };
  }

  /** Sends a save back. Answers { kept }: 'current', 'same', or 'aside' when the castle's changed meanwhile. */
  async arcadeHereSavePut({ emulator, place, hash, base = '', replace = false }, bytes, signal) {
    const query = new URLSearchParams({ emulator, place, hash, base, replace: String(replace) });
    return (await this.call(`/arcade/here/save?${query}`, { method: 'PUT', body: bytes, signal })).json();
  }

  /**
   * What a game is, from Wikipedia. The box asks Wikipedia the first time and keeps the answer.
   * @returns {Promise<{ title: string, extract: string, url: string } | null>} null when nothing fits
   */
  async arcadeAbout(system, game) {
    const key = `${system}:${game}`;
    if (!this.abouts.has(key)) {
      const query = `system=${encodeURIComponent(system)}&game=${game}`;
      this.abouts.set(key, (await (await this.call(`/arcade/about?${query}`)).json()).about);
    }
    return this.abouts.get(key);
  }

  /** Frees every preview held in memory; call when leaving this box. */
  // ---- AI: DOGS AI's server, run by the box ----

  /** { running, ours, port, dir, built, installed, node, key, log } */
  async aiStatus() {
    return (await this.call('/ai')).json();
  }

  async aiStart() {
    return (await this.post('/ai/start', {})).json();
  }

  async aiStop() {
    return (await this.post('/ai/stop', {})).json();
  }

  // ---- Steam cache: games kept on the box for every PC in the home ----

  /** Where the cache listens, how Steam finds it, the games in it and who is downloading. */
  async steamCache() {
    return (await this.call('/steam')).json();
  }

  /** A game's header picture, kept for the visit; null when there is none yet. */
  async steamArt(app) {
    const key = `steam:${app}`;
    if (this.art.has(key) && this.art.get(key)) return this.art.get(key);
    try {
      const url = URL.createObjectURL(await (await this.call(`/steam/art?app=${app}`)).blob());
      this.art.set(key, url);
      return url;
    } catch {
      return null;
    }
  }

  async steamSearch(q) {
    return (await this.call(`/steam/search?q=${encodeURIComponent(q)}`)).json();
  }

  async steamLocal() {
    return (await this.call('/steam/local')).json();
  }

  async steamKeep(app, keep = true) {
    await this.post('/steam/keep', { app, keep });
  }

  /** Deletes a game's chunks from the cache. { freed } */
  async steamPurge(app) {
    return (await this.post('/steam/purge', { app })).json();
  }

  async steamRefresh() {
    await this.post('/steam/refresh', {});
  }

  async steamEnable() {
    return (await this.post('/steam/enable', {})).json();
  }

  async steamDnsEnable() {
    return (await this.post('/steam/dns/enable', {})).json();
  }

  // ---- Theater: films, shows, music, photos and videos from folders on the box ----

  /** { libraries, scanning, ffmpeg, suggestions } */
  async theater() {
    return (await this.call('/theater')).json();
  }

  /** One page of a kind's cards, sorted and grouped on the box: { total, offset, cards, groups, sort, group, groupings }. */
  async theaterCards({ kind, q = '', sort = 'title', group = '', role = '', offset = 0, limit = 60 }) {
    const query = new URLSearchParams({ kind, q, sort, group, role, offset: String(offset), limit: String(limit) });
    return (await this.call(`/theater/cards?${query}`)).json();
  }
  /** Artists, songs and each kind's cards that match, in one answer (lib/theater-search.js). */
  async theaterSearch({ q, kind = '', role = '', limit = 12 }) {
    const query = new URLSearchParams({ q, kind, role, limit: String(limit) });
    return (await this.call(`/theater/search?${query}`)).json();
  }

  /** Saves Theater's files to this device: one as it is, several (an album, a season) as a zip named `name`. */
  async theaterDownload(ids, name = '') {
    this.saveLink(await (await this.post('/theater/download', { ids, name })).json());
  }

  async theaterItems(library = null) {
    return (await this.call(`/theater/items${library ? `?library=${encodeURIComponent(library)}` : ''}`)).json();
  }

  /** What is known about an item. `fetch` asks the internet the first time. */
  async theaterDetails(id, fetch = false) {
    return (await this.call(`/theater/details?id=${encodeURIComponent(id)}${fetch ? '&fetch=true' : ''}`)).json();
  }

  /**
   * A picture of an item as an address the page can show: 'thumb' (from the file) or
   * 'poster' (from the internet). Kept for the visit; null when there is none.
   */
  async theaterArt(id, kind = 'thumb', version = '') {
    const key = `theater:${id}:${kind}:${version}`;
    if (this.art.has(key)) return this.art.get(key);
    try {
      const url = URL.createObjectURL(await (await this.call(`/theater/art?id=${encodeURIComponent(id)}&kind=${kind}`)).blob());
      this.art.set(key, url);
      return url;
    } catch {
      this.art.set(key, null);
      return null;
    }
  }

  /** A link a player can open (the box's own address in front), with its captions and subtitle tracks. */
  async theaterPlay(id) {
    return this.heard(await (await this.post('/theater/play', { id })).json());
  }

  /**
   * A play link the player can read. A phone's call recording or voicemail (AMR) is one no
   * browser plays, so its own bytes are fetched and decoded here, in the app (lib/amr): the
   * file on the castle stays as it is, and the box makes no copy of it.
   */
  async heard(raw) {
    const link = this.playLink(raw);
    if (!/^audio\/(amr|amr-wb)\b/i.test(String(raw.mime || '')) || typeof raw.url !== 'string') return link;
    const { amrToWav } = await import('./amr/play.js');
    const recording = await (await this.call(raw.url.replace(/^\/api\/v1/, ''))).blob();
    const url = URL.createObjectURL(await amrToWav(recording));
    // The few last ones stay for going back and forth; older ones are let go.
    this.decoded = [...(this.decoded || []), url];
    while (this.decoded.length > 6) URL.revokeObjectURL(this.decoded.shift());
    return { ...link, url, mime: 'audio/wav' };
  }

  /** The same for any file in Storage: one in the vault, or elsewhere on the computer. */
  async playFile(node) {
    const route = isHostId(node.id) ? `/host/play?path=${encodeURIComponent(hostPath(node.id))}` : `/play?path=${encodeURIComponent(toBoxId(node.id))}`;
    return this.heard(await (await this.call(route)).json());
  }

  /**
   * Files and folders anywhere under a computer folder whose names hold every word of `q`.
   * `ready` is false while the box reads a drive's names for the first time: ask again.
   */
  async hostSearch(folderId, q) {
    const under = hostPath(folderId);
    const found = await (await this.call(`/host/search?path=${encodeURIComponent(under)}&q=${encodeURIComponent(q)}`)).json();
    let end = under.length;
    while (end > 0 && (under[end - 1] === '/' || under[end - 1] === '\\')) end--;
    const cut = end + 1;
    // `where`: the folder a result is in, from the folder searched, shown under its name.
    return { ...found, results: found.results.map((raw) => ({ ...this.toHostNode(raw), where: raw.parentId.slice(cut) })) };
  }

  /**
   * Text files in the vault that hold every word of `q`, among those this person may open:
   * { results (nodes, `where` the line found), read, more, complete }.
   */
  async searchText(q) {
    const found = await (await this.call(`/find/text?q=${encodeURIComponent(q)}`)).json();
    const node = (hit) => ({ ...this.toNode({ id: hit.path, name: hit.name, kind: 'file', parentId: parentOf(hit.path), mime: hit.mime, size: hit.size, modified: hit.modified, starred: false, trashed: false, shared: false }), where: foundLine(hit.lines) });
    return { ...found, results: found.results.map(node) };
  }

  /** The same under a computer folder, however deep. */
  async hostSearchText(folderId, q) {
    const found = await (await this.call(`/host/find/text?path=${encodeURIComponent(hostPath(folderId))}&q=${encodeURIComponent(q)}`)).json();
    const node = (hit) => ({ ...this.toHostNode({ id: hit.path, name: hit.name, kind: 'file', parentId: parentOf(hit.path), mime: hit.mime, size: hit.size, modified: hit.modified, hidden: false, link: false, readOnly: false, rule: 'open', starred: false }), where: foundLine(hit.lines) });
    return { ...found, results: found.results.map(node) };
  }

  playLink(link) {
    return {
      ...link,
      url: this.href(link.url),
      captions: { ...link.captions, url: this.href(link.captions.url) },
      subtitles: link.subtitles.map((s) => ({ ...s, url: this.href(s.url) })),
    };
  }

  async theaterEdit(changes) {
    return (await this.post('/theater/edit', changes)).json();
  }

  async theaterScan(id = null) {
    return (await this.post('/theater/scan', id ? { id } : {})).json();
  }

  async theaterLibraryAdd(library) {
    return (await this.post('/theater/library/add', library)).json();
  }

  async theaterLibraryUpdate(changes) {
    return (await this.post('/theater/library/update', changes)).json();
  }

  async theaterLibraryRemove(id) {
    await this.post('/theater/library/remove', { id });
  }

  /** Asks OpenSubtitles (with the key in Settings) for English subtitles. { found } */
  async theaterSubtitles(id) {
    return (await this.post('/theater/subtitles', { id })).json();
  }

  /** Folders inside a folder on the computer, for choosing a library. */
  async theaterFolders(path) {
    if (!path) return (await this.hostDrives()).drives.filter((d) => d.media).map((d) => ({ path: d.path, name: d.name }));
    const items = await this.listChildren(hostId(path));
    return items.filter((n) => n.kind === 'folder' && !n.hidden).map((n) => ({ path: hostPath(n.id), name: n.name }));
  }

  // ---- Wallet: the signed-in person's own cards, keys, money and receipts (castled/src/wallet.rs) ----
  // Only ids and months go in addresses: names, numbers and search words travel in bodies.

  async walletOverview() { return (await this.call('/wallet')).json(); }
  async walletItems() { return (await this.call('/wallet/items')).json(); }
  async walletItem(id) { return (await this.call(`/wallet/item?id=${encodeURIComponent(id)}`)).json(); }
  async walletSave(item) { return (await this.post('/wallet/item/save', item)).json(); }
  async walletDelete(id) { await this.post('/wallet/item/delete', { id }); }
  /** One secret field of one item or coupon: { value }. */
  async walletReveal(id, field) { return (await this.post('/wallet/reveal', { id, field })).json(); }
  /** A login's one-time code now, worked out on the box: { code, secondsLeft, period }. */
  async walletCode(id) { return (await this.post('/wallet/code', { id })).json(); }
  async walletMoney(month = '') { return (await this.call(`/wallet/money${month ? `?month=${encodeURIComponent(month)}` : ''}`)).json(); }
  async walletTransactions(account = '', month = '') {
    return (await this.call(`/wallet/transactions?account=${encodeURIComponent(account)}&month=${encodeURIComponent(month)}`)).json();
  }
  async walletAccountSave(account) { return (await this.post('/wallet/account/save', account)).json(); }
  async walletAccountDelete(id) { await this.post('/wallet/account/delete', { id }); }
  async walletBalances(account) { return (await this.call(`/wallet/balances?account=${encodeURIComponent(account)}`)).json(); }
  async walletBalanceAdd(account, date, amount) { return (await this.post('/wallet/balance/add', { account, date, amount })).json(); }
  async walletBalanceDelete(id) { await this.post('/wallet/balance/delete', { id }); }
  /** A fund or share a brokerage or retirement account holds; answers with the account as it is now. */
  async walletHoldingSave(holding) { return (await this.post('/wallet/holding/save', holding)).json(); }
  async walletHoldingDelete(id) { return (await this.post('/wallet/holding/delete', { id })).json(); }
  /** What a bank file holds, read with `mapping` when the person corrected the columns, else with the box's guess. */
  async walletImportPreview(account, text, mapping = null) { return (await this.post('/wallet/import/preview', { account, text, ...(mapping ? { mapping } : {}) })).json(); }
  async walletImport(account, text, mapping = null) { return (await this.post('/wallet/import', { account, text, mapping })).json(); }
  async walletCategory(id, category, all = false) { return (await this.post('/wallet/txn/category', { id, category, all })).json(); }
  async walletRules() { return (await this.call('/wallet/rules')).json(); }
  async walletRulesSave(rules) { return (await this.post('/wallet/rules', { rules })).json(); }
  async walletDismiss(key, undo = false) { await this.post('/wallet/subscription/dismiss', { key, undo }); }
  async walletReceipts() { return (await this.call('/wallet/receipts')).json(); }
  async walletReceiptSave(receipt) { return (await this.post('/wallet/receipt/save', receipt)).json(); }
  async walletReceiptDelete(id) { await this.post('/wallet/receipt/delete', { id }); }
  async walletReceiptLink(id, txn) { return (await this.post('/wallet/receipt/link', { id, txn })).json(); }
  async walletCoupons() { return (await this.call('/wallet/coupons')).json(); }
  async walletCouponSave(coupon) { return (await this.post('/wallet/coupon/save', coupon)).json(); }
  async walletCouponDelete(id) { await this.post('/wallet/coupon/delete', { id }); }
  /** A receipt's or coupon's picture or PDF, kept encrypted on the box. */
  async walletFileUpload(owner, file) {
    const res = await this.call(`/wallet/file?for=${encodeURIComponent(owner)}`, { method: 'PUT', headers: { 'Content-Type': file.type || 'application/octet-stream' }, body: file });
    return res.json();
  }
  /** An address for a receipt's or coupon's file. Not kept: the caller revokes it when it is done. */
  async walletFile(owner) {
    const blob = await (await this.call(`/wallet/file?for=${encodeURIComponent(owner)}`)).blob();
    return URL.createObjectURL(blob);
  }
  async walletFileDelete(owner) { await this.post('/wallet/file/delete', { for: owner }); }

  dispose() {
    for (const url of this.thumbs.values()) URL.revokeObjectURL(url);
    for (const url of this.art.values()) if (url) URL.revokeObjectURL(url);
    this.thumbs.clear();
    this.texts.clear();
    this.art.clear();
  }
}

/**
 * Signs in to a box: with a session this device already has for it, if the box still takes
 * it; otherwise by trading the token for a new one. Remembers the box if it works.
 * @param {string | null} rawToken the box token (from a connect link, the Connect screen or
 *   the desktop app), or null to use only the session this device already has
 * @returns {Promise<HttpAdapter>}
 */
export async function connectBox(rawUrl, rawToken) {
  const url = cleanBoxUrl(rawUrl);
  const token = (rawToken || '').trim();
  let box = null;
  const held = knownBoxes().find((b) => b.url === url && secretOf(b));
  // A session this device already has is used again rather than adding another to the box.
  // A token kept by an older version of the app is traded for a session now.
  if (held?.session) {
    const again = new HttpAdapter({ url, session: held.session });
    try {
      await again.stats();
      box = { url, session: held.session };
    } catch (err) {
      if (err?.message !== SIGNED_OUT) throw err; // not answering is not signed out
      dropSession(url); // ended on the box: the token, if given, makes a new one
    }
  }
  const proof = token || (held && !held.session ? held.token : '');
  if (!box && !proof) throw new Error(held ? SIGNED_OUT : 'The box token is required');
  if (!box) box = await signIn(url, proof);
  const adapter = new HttpAdapter(box);
  await adapter.stats(); // proves the address and the session
  writeBox(box);
  learnBoxKey(url, { signedIn: true });
  adapter.guarded = true;
  // The machine's own name, for the list of boxes; a box too old to say keeps its address.
  adapter
    .system()
    .then((reading) => reading?.host && rememberBox(box, reading.host))
    .catch(() => {});
  return adapter;
}

/**
 * The adapter for a castle entered with a Castle account: a session of this device's own at
 * the castle's public door (lib/signin.js got it there). Kept like any session, with the
 * castle's name, so the app opens in the castle again next time.
 * @param {{ url: string, session: string, castle: string, title?: string }} entered
 * @returns {HttpAdapter}
 */
export function doorAdapter(entered) {
  const box = { url: entered.url, session: entered.session, door: true, castle: entered.castle, title: entered.title || '' };
  const adapter = new HttpAdapter(box);
  writeBox(box);
  adapter.guarded = true;
  return adapter;
}

/** True inside the Tauri desktop or mobile shell, false in a browser. */
export function isDesktopApp() {
  return typeof window !== 'undefined' && !!window.__TAURI_INTERNALS__;
}

/**
 * Desktop app only: asks the shell for the box it runs on this computer, starting it if needed.
 * With a tunnel named in the app's box.json it is the box at home instead, through the door
 * the tunnel opens on this computer; then there is no token (`tunnel` true) and the device
 * signs in once with the box token for a session of its own.
 * @returns {Promise<{ url: string, token: string, tunnel: boolean }>}
 */
export async function localBox() {
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke('local_box');
}

/**
 * Desktop app only: this computer reports what it installs and changes to the box at
 * `boxUrl` with a machine key from Security > Machines, every 15 minutes while Castle runs
 * (app/src-tauri/src/watch.rs). Answers the reporting's state: { on, box, lastReport,
 * lastProblem, added }.
 */
export async function reportThisComputer(boxUrl, key) {
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke('watch_enable', { boxUrl, key });
}

/** Desktop app only: whether this computer reports to a box, or null outside the desktop app. */
export async function reportingState() {
  if (!isDesktopApp()) return null;
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke('watch_status');
}

/** Desktop app only: this computer stops reporting. */
export async function stopReporting() {
  const { invoke } = await import('@tauri-apps/api/core');
  return invoke('watch_disable');
}

/**
 * Desktop app only: calls `heard({ event, url })` while the tunnel joins (`login`: the sign-in
 * page the app just opened in the browser). Returns a function that stops listening.
 */
export async function onTunnel(heard) {
  const { listen } = await import('@tauri-apps/api/event');
  return listen('castle-tunnel', (e) => heard(e.payload));
}

/** The fixed sample drive behind /demo: same files every visit, nothing saved. */
export function fixedDemoAdapter(person = null) {
  const computer = demoComputer();
  const adapter = new LocalStorageAdapter({ nodes: [...demoNodes(person), ...computer.nodes], computer });
  adapter.isDemo = true;
  demoHiding(adapter); // hide and show the eight folders at the top, as a box does
  return readOnly(adapter); // the showcase build: look, don't touch (see showcase.js)
}

/** Reads the door base path injected by castled when serving the full app at /<castle>/. */
function readCookieDoor() {
  if (typeof document === 'undefined' || typeof location === 'undefined') return null;
  const base = document.querySelector('meta[name="castle-door"]')?.getAttribute('content') || '';
  if (!/^\/[a-z0-9-]{4,30}$/.test(base)) return null;
  const title = document.querySelector('meta[name="castle-door-title"]')?.getAttribute('content') || '';
  return { base, name: base.slice(1), title };
}

/** The backend to start with: the /demo drive, the public door, the remembered box, or the local drive. */
export function startingAdapter() {
  if (isDemoRoute() || SHOWCASE) return fixedDemoAdapter(); // the showcase is always the demo
  const cookieDoor = readCookieDoor();
  if (cookieDoor) {
    return new HttpAdapter({
      url: location.origin + cookieDoor.base,
      door: true,
      cookie: true,
      castle: cookieDoor.name,
      title: cookieDoor.title,
    });
  }
  const box = readBox();
  if (box) {
    if (!box.door) learnBoxKey(box.url);
    const adapter = new HttpAdapter(box);
    adapter.guarded = true;
    return adapter;
  }
  const adapter = new LocalStorageAdapter();
  adapter.isNative = isDesktopApp();
  return adapter;
}

/** The drive kept in this browser's storage, used when no box is connected. */
export function localAdapter() {
  return new LocalStorageAdapter();
}
