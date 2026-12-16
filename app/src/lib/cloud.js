// Castle accounts: the calls the app makes to castle.dogs.red, and the one it makes to a castle's
// public door. castle.dogs.red only says who someone is and which castles they are in; the
// castle's own box decides whether they come in (accounts/README.md).
//
// Every call here has the wire shape of the accounts contract, and nothing else in the app
// talks to castle.dogs.red. The app never sees an email address, a username or a password:
// signing in happens in the browser, at castle.dogs.red, and the app is handed a token of its own
// (the device flow, lib/signin.js).
//
//   POST /api/door/device/start { name }         -> { device_code, user_code, url, interval, expires_in }
//   POST /api/door/device/poll  { device_code }  -> { status: 'pending' | 'expired' } | { status: 'approved', token, person }
//   GET  /api/door/me                            -> { person: { id, name, handle }, castles: [{ name, title, status, role }] }
//   POST /api/door/enter        { castle }       -> { door, ticket, token? }
//   GET  /api/door/tutorials                     -> { all, seen: [section] }
//   POST /api/door/tutorials    { section } | { all: true } -> the same
//   POST /api/door/signout                       -> { ok }
//   POST <door>/api/v1/enter    { mode: 'app', t, publicKey, device } -> { nonce }
//   POST <door>/api/v1/prove    { nonce, signature } -> { session, sessionId, person, castle, grants }
//                                                     | 202 { pending } (the device waits to be allowed)
//   (both sealed end to end: seal.js)
//
// The ticket only says who signed in at castle.dogs.red. The castle's box lets a device in
// when it was allowed there, and the device proves itself with its own key (lib/device-key.js).

import { trimEndOf } from './text.js';
import { proveDevice, rememberDevice } from './device-key.js';
import { SealError } from './seal.js';

export const CLOUD_URL = 'https://castle.dogs.red';
/** Welcome to Castle when signed out; the person's own page (/u/<username>) when signed in. */
export const ACCOUNT_URL = `${CLOUD_URL}/account`;
const HANDLE = /^[a-z0-9][a-z0-9_-]{0,63}$/;
const PAGE_PART = /^[a-z0-9-]{1,32}$/;

/** Castle address names: castle.dogs.red/<castle> (4 to 30 chars, lowercase, spaces -> hyphens). */
export const CASTLE_NAME_MIN = 4;
export const CASTLE_NAME_MAX = 30;
export const RESERVED_CASTLE_NAMES = Object.freeze([
  'u',
  'account',
  'link',
  'claim',
  'sso-callback',
  'demo',
  'api',
  'assets',
  'invite',
  'apps',
  'static',
  '_',
  'new',
  'pair',
  'install',
]);
const CASTLE_CHARS = /^[a-z0-9-]+$/;

/** Formats user input into a valid castle name slug: lowercase, spaces to hyphens, no outer/double hyphens, 30 chars max. */
export function formatCastleName(raw) {
  const folded = String(raw || '')
    .toLowerCase()
    .replace(/[ \t\r\n]+/g, '-')
    .replace(/[^a-z0-9-]+/g, '')
    .replace(/-{2,}/g, '-');
  let start = 0;
  let end = folded.length;
  while (start < end && folded[start] === '-') start++;
  while (end > start && folded[end - 1] === '-') end--;
  const sliced = folded.slice(start, end).slice(0, CASTLE_NAME_MAX);
  let trimEnd = sliced.length;
  while (trimEnd > 0 && sliced[trimEnd - 1] === '-') trimEnd--;
  return sliced.slice(0, trimEnd);
}

/** What is wrong with a castle name, or '' when it fits the rules (4..=30 chars, [a-z0-9-], no leading/trailing/double hyphens, not reserved). */
export function castleNameProblem(raw) {
  const name = String(raw || '');
  if (name.length < CASTLE_NAME_MIN) return `Use at least ${CASTLE_NAME_MIN} characters.`;
  if (name.length > CASTLE_NAME_MAX) return `Use at most ${CASTLE_NAME_MAX} characters.`;
  if (!CASTLE_CHARS.test(name)) return 'Use only lowercase letters, numbers and hyphens.';
  if (name.startsWith('-') || name.endsWith('-')) return 'Do not start or end with a hyphen.';
  if (name.includes('--')) return 'Do not use two hyphens in a row.';
  if (RESERVED_CASTLE_NAMES.includes(name)) return 'That name is reserved by Castle.';
  return '';
}

export const isValidCastleName = (raw) => !castleNameProblem(raw);

/** A person's own page at castle.dogs.red/u/<username>, private to them; the account page when the handle is not known. */
export function personPage(handle, part = '') {
  const h = String(handle || '').toLowerCase();
  if (!HANDLE.test(h)) return ACCOUNT_URL;
  return `${CLOUD_URL}/u/${h}${PAGE_PART.test(part) ? `/${part}` : ''}`;
}
export const DEMO_URL = 'https://castle.dogs.red/demo/';
const API = '/api/door';
const CALL_MS = 15_000;

/** The ways to sign in the Welcome screen offers, in order. No provider is Clerk's own email or username form, in the browser. */
export const PROVIDERS = [
  { id: 'google', label: 'Google' },
  { id: 'apple', label: 'Apple' },
  { id: 'facebook', label: 'Facebook' },
];

/** How someone signed in, in words. Never an address or a number: only which kind. */
const PROVIDER_WORDS = { google: 'Google', apple: 'Apple', facebook: 'Facebook', email: 'Email', username: 'Username', password: 'Password' };

/**
 * "google,email" or ['google', 'email'] -> ['Google', 'Email']. Anything unknown is left out,
 * so an address or a number that ever arrived here by mistake is never shown.
 */
export function providerWords(providers) {
  const list = Array.isArray(providers) ? providers : String(providers || '').split(',');
  const words = [];
  for (const raw of list) {
    const key = String(raw || '').trim().toLowerCase().replace(/^oauth_/, '').replace(/_(address|number|code)$/, '');
    const word = PROVIDER_WORDS[key];
    if (word && !words.includes(word)) words.push(word);
  }
  return words;
}

/**
 * A call that did not work, with words fit to show.
 * kind: 'offline' (no answer), 'signed-out' (the token is no longer good), 'refused' (not
 * allowed), 'missing' (no such castle or code), 'busy' (too many tries), 'failed' (anything else).
 */
export class CloudError extends Error {
  constructor(message, kind, status = 0) {
    super(message);
    this.name = 'CloudError';
    this.kind = kind;
    this.status = status;
  }
}

export const WORDS = {
  offline: "Can't reach castle.dogs.red. Check this device's connection and try again.",
  busy: 'Too many tries. Wait a minute and try again.',
  signedOut: 'You were signed out. Sign in again.',
  failed: 'Castle accounts are not answering properly right now. Try again in a minute.',
};

const KIND_BY_STATUS = { 401: 'signed-out', 403: 'refused', 404: 'missing', 410: 'missing', 429: 'busy' };

/** One request; resolves to the JSON answer or throws a CloudError. */
async function ask(fetcher, url, { method = 'GET', token = '', body } = {}) {
  const stop = new AbortController();
  const timer = setTimeout(() => stop.abort(), CALL_MS);
  let res;
  try {
    res = await fetcher(url, {
      method,
      headers: { ...(token ? { Authorization: `Bearer ${token}` } : {}), ...(body === undefined ? {} : { 'Content-Type': 'application/json' }) },
      body: body === undefined ? undefined : JSON.stringify(body),
      cache: 'no-store',
      redirect: 'error', // a door or castle.dogs.red that sends the app elsewhere is refused
      credentials: 'omit', // the app is never signed in by a cookie
      signal: stop.signal,
    });
  } catch (err) {
    // The sealed channel's own words: a castle whose key changed, an answer altered on the way.
    if (err instanceof SealError && err.kind !== 'old') throw Object.assign(new CloudError(err.message, 'refused'), { sealed: err.kind });
    throw new CloudError(WORDS.offline, 'offline');
  } finally {
    clearTimeout(timer);
  }
  let answer = null;
  try {
    answer = await res.json();
  } catch {
    /* no JSON body */
  }
  if (res.ok && answer && typeof answer === 'object') return answer;
  const kind = KIND_BY_STATUS[res.status] || 'failed';
  const said = typeof answer?.error === 'string' ? answer.error : '';
  const words = kind === 'busy' ? WORDS.busy : kind === 'signed-out' ? WORDS.signedOut : said || WORDS.failed;
  throw new CloudError(words, kind, res.status);
}

/**
 * The app's side of castle.dogs.red.
 * @param {{ base?: string, fetch?: typeof fetch }} [options] `fetch` is replaced in tests
 */
export function createCloud({ base = CLOUD_URL, fetch: fetcher = (...a) => globalThis.fetch(...a) } = {}) {
  const at = (path) => base + API + path;
  return {
    base,
    /** Starts a sign-in for this device: a code for the browser page and one to ask with. */
    deviceStart: (name) => ask(fetcher, at('/device/start'), { method: 'POST', body: { name } }),
    /** Asks whether the person has finished in the browser. */
    devicePoll: (deviceCode) => ask(fetcher, at('/device/poll'), { method: 'POST', body: { device_code: deviceCode } }),
    /** Who this token is, and the castles they are in. */
    me: (token) => ask(fetcher, at('/me'), { token }),
    /** A one-minute ticket for one castle's door: { door, ticket }, and the app token's replacement (`token`) when castle.dogs.red rotates it. */
    enter: (token, castle) => ask(fetcher, at('/enter'), { method: 'POST', token, body: { castle } }),
    /** Approves a box's pairing code (`castled pair`, or Use this as a Castle) as a new castle this person owns: { castle, title }. */
    pair: (token, { code, name, title }) => ask(fetcher, at('/pair'), { method: 'POST', token, body: { code, name, title } }),
    /** Which tutorials this account has had, and noting one (`{ section }`) or all of them (`{ all: true }`). */
    tutorials: (token) => ask(fetcher, at('/tutorials'), { token }),
    noteTutorial: (token, body) => ask(fetcher, at('/tutorials'), { method: 'POST', token, body }),
    /** Ends this token at castle.dogs.red. */
    signOut: (token) => ask(fetcher, at('/signout'), { method: 'POST', token, body: {} }),
  };
}

/** The address the browser opens for a device sign-in: straight to one provider, or to the whole sign-in page. */
export function linkAddress(url, provider = '') {
  if (!provider) return url;
  return `${url}${url.includes('?') ? '&' : '?'}provider=${encodeURIComponent(provider)}`;
}

const DOOR_PATH = /^(\/[A-Za-z0-9._~-]{1,64}){0,4}$/;

/**
 * A door address from castle.dogs.red, checked before the app follows it: https only, no
 * credentials, and its path kept (a castle's door lives at castle.dogs.red/<castle>), with
 * no query, fragment or trailing slash. Every call then goes to <door>/api/v1/…. Throws on
 * anything else.
 */
export function cleanDoor(raw, castle = '') {
  const refuse = () => new CloudError('That castle has no door to come in by yet.', 'failed');
  let parsed;
  try {
    parsed = new URL(String(raw || ''));
  } catch {
    throw refuse();
  }
  if (parsed.protocol !== 'https:' || parsed.username || parsed.password) throw refuse();
  const path = trimEndOf(parsed.pathname, '/');
  if (!DOOR_PATH.test(path) || path.split('/').some((part) => part === '.' || part === '..')) throw refuse();
  // A castle's door is castle.dogs.red/<castle>: the one this sign-in is for, no other.
  if (castle && path !== `/${castle}`) throw refuse();
  return parsed.origin + path;
}

/** What a device waiting to be allowed is told: who allows it, and the code they compare. */
export function waitingWords(code, owner) {
  return owner
    ? `New device · ${code}. Open Castle on the castle computer, or over Tailscale, and allow it. Then try again.`
    : `New device · ${code}. Ask the owner to allow it. Then try again.`;
}

/**
 * Hands a ticket to a castle's door for a session of this device's own: the device signs
 * the door's challenge with its key. A device the castle has not allowed gets no session
 * (CloudError 'pending', saying what to do). `owner`: the person owns this castle.
 * @returns {Promise<{ url: string, session: string, person: { id: string, name: string } | null, castle: string, grants: object | null }>}
 */
export async function enterDoor(door, ticket, { fetch: fetcher = (...a) => globalThis.fetch(...a), title = 'That castle', device = 'Castle app', owner = false, getKey, remember = rememberDevice, castle = '' } = {}) {
  const url = cleanDoor(door, castle);
  let answer;
  try {
    const post = (path, body) => ask(fetcher, url + '/api/v1' + path, { method: 'POST', body });
    answer = await proveDevice(url, { mode: 'app', t: ticket, device }, post, getKey);
    if (answer.pending) throw new CloudError(waitingWords(answer.code, owner), 'pending');
    await remember(url, answer);
  } catch (err) {
    if (err.kind === 'offline') throw new CloudError(`${title}'s box is not answering. It may be off, or not online right now.`, 'offline');
    if (err.kind === 'busy' || err.kind === 'pending' || err.sealed) throw err;
    throw new CloudError(`${title} did not let this device in. Try again, or ask its owner to check your access.`, 'refused', err.status);
  }
  if (!answer.session || typeof answer.session !== 'string') throw new CloudError(`${title} did not let this device in. Try again.`, 'refused');
  return { url, session: answer.session, person: answer.person || null, castle: answer.castle || '', grants: answer.grants || null };
}
