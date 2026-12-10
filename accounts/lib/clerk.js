// Clerk is the one outside service Castle signs people in with. It holds email addresses,
// usernames, passwords and the links to Google, Apple and Facebook; castle.dogs.red keeps
// none of that contact data — only a chosen handle (username) and a display name.
//
// This file is everything the server does with Clerk:
// - reads the instance's Frontend API host out of the publishable key,
// - checks a session token (an RS256 JWT) against the instance's public keys with Web Crypto,
// - asks the Backend API once per sign-in for the person's name, handle, and sign-in methods,
// - asks Clerk to email an invitation when an owner invites someone by address (sign-up is by
//   invitation only); the address goes straight on to Clerk and is not kept here.
//
// No Clerk package: two fetches and one signature check.

import { allowedClerkOrigins, cleanText, fromB64url, normalizeHandle, now } from './util.js';

const BACKEND_API = 'https://api.clerk.com';
const JWKS_FRESH_SECONDS = 3600;
const JWKS_RETRY_SECONDS = 60;
const FETCH_TIMEOUT_MS = 6000;
const CLOCK_SKEW = 10;
const MAX_TOKEN_CHARS = 8192;
export const MAX_NAME = 60;
const HOST = /^(?=.{4,253}$)[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?)+$/;
const SUBJECT = /^[A-Za-z0-9_]{1,64}$/;
const decoder = new TextDecoder();

/**
 * The Clerk instance this site signs people in with, or null when its keys are not set (every
 * page then says sign-in is not switched on). The Frontend API host is base64 inside the
 * publishable key: pk_test_<b64(host + "$")> for a development instance, pk_live_ for production.
 */
export function clerkConfig(env) {
  const publishableKey = String(env?.CLERK_PUBLISHABLE_KEY || '').trim();
  const secretKey = String(env?.CLERK_SECRET_KEY || '').trim();
  const parts = /^pk_(test|live)_([A-Za-z0-9+/_=-]+)$/.exec(publishableKey);
  if (!parts || !secretKey) return null;
  const bytes = fromB64url(parts[2].replace(/=+$/, '').replace(/\+/g, '-').replace(/\//g, '_'));
  const text = bytes ? decoder.decode(bytes) : '';
  if (!text.endsWith('$')) return null;
  const host = text.slice(0, -1).toLowerCase();
  if (!HOST.test(host)) return null;
  return {
    publishableKey,
    secretKey,
    host,
    issuer: `https://${host}`,
    development: parts[1] === 'test',
    // Only a local run names another Backend API (a stand-in, since it has no secret key).
    api: String(env?.CLERK_API_URL || '').trim().replace(/\/+$/, '') || BACKEND_API,
  };
}

/** The instance's public keys, kept while this isolate lives: host -> { keys, at }. */
const jwksCache = new Map();

/** Forgets every cached key (tests). */
export const forgetKeys = () => jwksCache.clear();

async function fetchKeys(config, fetcher) {
  const keys = new Map();
  const res = await fetcher(`${config.issuer}/.well-known/jwks.json`, { headers: { Accept: 'application/json' }, signal: AbortSignal.timeout(FETCH_TIMEOUT_MS) });
  if (!res.ok) throw new Error(`the sign-in keys could not be read (${res.status})`);
  const body = await res.json();
  for (const jwk of Array.isArray(body?.keys) ? body.keys.slice(0, 10) : []) {
    if (jwk?.kty !== 'RSA' || typeof jwk.kid !== 'string' || (jwk.use && jwk.use !== 'sig')) continue;
    try {
      // Imported for RS256 and nothing else, whatever a token's header claims.
      keys.set(jwk.kid, await crypto.subtle.importKey('jwk', { kty: 'RSA', n: jwk.n, e: jwk.e, alg: 'RS256', ext: true }, { name: 'RSASSA-PKCS1-v1_5', hash: 'SHA-256' }, false, ['verify']));
    } catch {
      /* a key this runtime cannot read is no key */
    }
  }
  return keys;
}

/** The public key with this id. Unknown ids ask again, at most once a minute. */
async function keyFor(config, kid, fetcher) {
  const at = now();
  let cached = jwksCache.get(config.host);
  const stale = !cached || at - cached.at > JWKS_FRESH_SECONDS;
  const missing = cached && !cached.keys.has(kid) && at - cached.at > JWKS_RETRY_SECONDS;
  if (stale || missing) {
    try {
      cached = { keys: await fetchKeys(config, fetcher), at };
      jwksCache.set(config.host, cached);
    } catch (err) {
      if (!cached) throw err;
    }
  }
  return cached.keys.get(kid) || null;
}

function part(text) {
  const bytes = fromB64url(text);
  if (!bytes) return null;
  try {
    const value = JSON.parse(decoder.decode(bytes));
    return value && typeof value === 'object' && !Array.isArray(value) ? value : null;
  } catch {
    return null;
  }
}

/**
 * Checks a Clerk session token: RS256 under one of the instance's keys, issued by this
 * instance, for this site (`azp` accepts https://castle.dogs.red and https://c.dogs.red during
 * transition), inside its time window, and for a finished session.
 * @returns {Promise<{ok: true, subject: string, session: string} | {ok: false, why: string}>}
 */
export async function verifySessionToken(env, token, { fetcher = fetch, config = clerkConfig(env) } = {}) {
  const no = (why) => ({ ok: false, why });
  if (!config) return no('sign-in is not switched on');
  if (typeof token !== 'string' || !token || token.length > MAX_TOKEN_CHARS) return no('no sign-in token');
  const pieces = token.split('.');
  if (pieces.length !== 3 || !pieces[2]) return no('not a sign-in token');
  const head = part(pieces[0]);
  const claims = part(pieces[1]);
  const signature = fromB64url(pieces[2]);
  if (!head || !claims || !signature) return no('not a sign-in token');
  // Only RS256: "none" and the shared-secret algorithms never reach a key.
  if (head.alg !== 'RS256' || typeof head.kid !== 'string' || !head.kid || head.kid.length > 128) return no('the token is not signed the way this site expects');
  let key;
  try {
    key = await keyFor(config, head.kid, fetcher);
  } catch {
    return no('the sign-in keys could not be read');
  }
  if (!key) return no('the token is signed with a key this site does not know');
  const good = await crypto.subtle.verify('RSASSA-PKCS1-v1_5', key, signature, new TextEncoder().encode(`${pieces[0]}.${pieces[1]}`));
  if (!good) return no('the token has a bad signature');
  const at = now();
  if (claims.iss !== config.issuer) return no('the token came from another issuer');
  if (typeof claims.exp !== 'number' || claims.exp + CLOCK_SKEW < at) return no('the token has expired');
  if (claims.nbf != null && (typeof claims.nbf !== 'number' || claims.nbf - CLOCK_SKEW > at)) return no('the token is not valid yet');
  if (claims.iat != null && (typeof claims.iat !== 'number' || claims.iat - CLOCK_SKEW > at)) return no('the token is from the future');
  if (!allowedClerkOrigins(env).includes(claims.azp)) return no('the token was made for another site');
  if (typeof claims.sub !== 'string' || !SUBJECT.test(claims.sub)) return no('the token names no one');
  if (claims.sts != null && claims.sts !== 'active') return no('this sign-in is not finished');
  return { ok: true, subject: claims.sub, session: typeof claims.sid === 'string' ? claims.sid.slice(0, 64) : '' };
}

const WAYS = /^[a-z]{2,20}$/;
/**
 * Providers whose account ids are the same whichever app asks (Google's subject is one per
 * Google account; Apple's is one per developer team), so an id the old sign-in kept matches
 * the one Clerk reports. Facebook's ids differ per app, so they never match and are not tried.
 */
const EARLIER = ['google', 'apple'];

/**
 * What castle.dogs.red keeps of a Clerk user: a name to show, their lowercase handle (from
 * Clerk's username), and which ways in they have, by kind ("google,apple,password").
 *
 * The shown name is the first and last name when there is one (the user's own, else a social
 * account's), otherwise the username: a handle the person chose, not a way to reach them.
 * `nameFrom` says which ('name', 'username' or ''), so a username-only person is offered
 * "What should we call you?" once. An email address is never used as a name or handle.
 * Null when the Backend API cannot be asked.
 */
/** something@somewhere.tld with no spaces, checked without a backtracking pattern. */
export function inviteEmailOk(address) {
  if (address.length > 254 || /\s/.test(address)) return false;
  const at = address.indexOf('@');
  const domain = address.slice(at + 1);
  const dot = domain.lastIndexOf('.');
  return at > 0 && at <= 64 && !domain.includes('@') && dot > 0 && dot < domain.length - 1;
}

/**
 * Has Clerk email `email` an invitation to make a Castle account, landing on `redirectUrl` (the
 * castle's invite link) with Clerk's ticket. Someone who already has an account needs no
 * invitation: they are told to send the link. Returns { ok: true } or { ok: false, why }.
 */
export async function inviteToClerk(config, email, redirectUrl, { fetcher = fetch } = {}) {
  const address = String(email || '').trim();
  if (!config) return { ok: false, why: 'sign-in is not switched on' };
  if (!inviteEmailOk(address)) return { ok: false, why: 'that email address does not look right' };
  let res;
  try {
    res = await fetcher(`${config.api}/v1/invitations`, {
      method: 'POST',
      headers: { Authorization: `Bearer ${config.secretKey}`, Accept: 'application/json', 'Content-Type': 'application/json' },
      body: JSON.stringify({ email_address: address, redirect_url: redirectUrl, notify: true, ignore_existing: true }),
      signal: AbortSignal.timeout(FETCH_TIMEOUT_MS),
    });
  } catch {
    return { ok: false, why: 'the sign-in service did not answer' };
  }
  if (res.ok) return { ok: true };
  let codes = [];
  try {
    const body = await res.json();
    codes = Array.isArray(body?.errors) ? body.errors.map((error) => String(error?.code || '')) : [];
  } catch {
    /* no body */
  }
  if (codes.some((code) => code === 'form_identifier_exists' || code === 'duplicate_record')) return { ok: false, why: 'they already have a Castle account', exists: true };
  return { ok: false, why: `the sign-in service said no (${res.status})` };
}

export async function clerkPerson(config, subject, { fetcher = fetch } = {}) {
  if (!config || !SUBJECT.test(String(subject))) return null;
  let user;
  try {
    const res = await fetcher(`${config.api}/v1/users/${encodeURIComponent(subject)}`, {
      headers: { Authorization: `Bearer ${config.secretKey}`, Accept: 'application/json' },
      signal: AbortSignal.timeout(FETCH_TIMEOUT_MS),
    });
    if (!res.ok) return null;
    user = await res.json();
  } catch {
    return null;
  }
  if (!user || user.id !== subject) return null;
  const accounts = Array.isArray(user.external_accounts) ? user.external_accounts : [];
  const fullName = (source) => {
    const joined = cleanText([source?.first_name, source?.last_name].filter((word) => typeof word === 'string').join(' '), MAX_NAME);
    return joined.includes('@') ? '' : joined;
  };
  const realName = fullName(user) || accounts.map(fullName).find(Boolean) || '';
  const rawUsername = typeof user.username === 'string' && !user.username.includes('@') ? cleanText(user.username, MAX_NAME) : '';
  const handle = normalizeHandle(user.username);
  const name = realName || rawUsername;
  const nameFrom = realName ? 'name' : rawUsername ? 'username' : '';
  const ways = [];
  const earlier = [];
  for (const account of accounts.slice(0, 10)) {
    const kind = String(account?.provider || '').replace(/^oauth_/, '');
    if (!WAYS.test(kind)) continue;
    if (!ways.includes(kind)) ways.push(kind);
    const id = account?.provider_user_id;
    if (EARLIER.includes(kind) && account?.verification?.status === 'verified' && typeof id === 'string' && /^[A-Za-z0-9._-]{1,255}$/.test(id)) earlier.push({ provider: kind, subject: id });
  }
  if (user.password_enabled === true) ways.push('password');
  return { name, nameFrom, handle, providers: ways.slice(0, 6).join(','), earlier };
}
