// Cloud session client: talks to the SessionStore SQLite Durable Object hosted by
// castle-edge via the Pages Service Binding `env.EDGE`.
//
// All live secrets (browser sessions, app tokens, device codes, claim codes, nonces) live
// hashed (SHA-256) inside SessionStore — never in D1. Fails closed when env.EDGE is absent.

import { bearer, cleanText, clientIp, cookie, setCookie } from './util.js';

export const SESSION_COOKIE = '__Host-door';
export const DOOR_COOKIE = '__Secure-castle';
export const DEVICE_SECONDS = 600;
export const DEVICE_INTERVAL = 3;
export const LINK_SECONDS = 600;
export const CODE_ALPHABET = 'ABCDEFGHJKMNPQRSTVWXYZ23456789';
export const USER_CODE_CHARS = 8;
const MAX_KEY_CHARS = 128;

/** Whether the request already carries the box's door session cookie for a castle. */
export const hasDoorCookie = (request) => !!cookie(request, DOOR_COOKIE);

/** A typed or linked user code, tidied (case, dashes, spaces); '' when it cannot be one. */
export function tidyUserCode(given) {
  const code = String(given ?? '').toUpperCase().replace(/[\s-]/g, '');
  return code.length === USER_CODE_CHARS && [...code].every((c) => CODE_ALPHABET.includes(c)) ? code : '';
}

/** A short, plain browser/device label derived from User-Agent (no raw UA stored). */
export function browserLabel(request) {
  const ua = request?.headers?.get('User-Agent') || '';
  let browser = 'Browser';
  if (/Edg\//i.test(ua)) browser = 'Edge';
  else if (/Firefox\//i.test(ua)) browser = 'Firefox';
  else if (/Chrome\//i.test(ua) && !/Chromium/i.test(ua)) browser = 'Chrome';
  else if (/Safari\//i.test(ua) && !/Chrome|Chromium/i.test(ua)) browser = 'Safari';

  let os = '';
  if (/iPhone/i.test(ua)) os = 'iPhone';
  else if (/iPad/i.test(ua)) os = 'iPad';
  else if (/Android/i.test(ua)) os = 'Android';
  else if (/Macintosh|Mac OS X/i.test(ua)) os = 'Mac';
  else if (/Windows/i.test(ua)) os = 'Windows';
  else if (/Linux/i.test(ua)) os = 'Linux';

  return cleanText(os ? `${browser} on ${os}` : browser, 60) || 'Browser';
}

/** Coarse network prefix for session lists (never stores a full raw visitor IP). */
export function ipHint(request) {
  const ip = clientIp(request);
  if (!ip || ip === 'unknown') return '';
  if (ip.includes('.')) {
    const parts = ip.split('.');
    return parts.length === 4 ? `${parts[0]}.${parts[1]}.*` : '';
  }
  if (ip.includes(':')) {
    const parts = ip.split(':').filter(Boolean);
    return parts.length >= 2 ? `${parts[0]}:${parts[1]}:*` : '';
  }
  return '';
}

async function rpc(env, action, payload = {}) {
  if (!env?.EDGE || typeof env.EDGE.fetch !== 'function') {
    throw new Error('EDGE service binding is not configured');
  }
  const body = env.ALLOW_TEST_CLOCK === '1' && Number.isInteger(env.__TEST_NOW) && payload.now === undefined
    ? { ...payload, now: env.__TEST_NOW }
    : payload;
  const res = await env.EDGE.fetch(`https://edge.internal/_sessions/${action}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'X-Edge-Internal': '1' },
    body: JSON.stringify(body),
  });
  return res.json();
}

async function readPerson(db, id) {
  if (!db || !id) return null;
  return db.prepare('SELECT id, name, handle, providers FROM people WHERE id = ?').bind(id).first();
}

// ---- Browser sessions (__Host-door) ----

/** Starts a new browser session in SessionStore; returns { id, cookie }. */
export async function startSession(env, personId, request = null) {
  const res = await rpc(env, 'browser/create', {
    person: personId,
    label: browserLabel(request),
    ipHint: ipHint(request),
  });
  if (!res?.ok || !res.secret) throw new Error('could not create browser session');
  return {
    id: res.id,
    cookie: setCookie(SESSION_COOKIE, res.secret, { maxAge: res.maxAge }),
  };
}

/**
 * Checks the browser's __Host-door cookie against SessionStore. Automatically rotates the
 * secret after 1 hour of use (or immediately when forceRotate is true).
 * @returns {Promise<{person: object, sessionId: string, rotatedCookie: string | null} | null>}
 */
export async function sessionState(env, db, request, { forceRotate = false } = {}) {
  const secret = cookie(request, SESSION_COOKIE);
  if (!secret || secret.length > MAX_KEY_CHARS) return null;
  const res = await rpc(env, 'browser/check', { secret, forceRotate });
  if (!res?.ok || !res.person) return null;
  const person = await readPerson(db, res.person);
  if (!person) return null;
  const rotatedCookie = res.rotatedSecret ? setCookie(SESSION_COOKIE, res.rotatedSecret, { maxAge: res.maxAge }) : null;
  return { person, sessionId: res.id, rotatedCookie };
}

/** Revokes the current browser session (if any) and returns the clearing Set-Cookie header. */
export async function endSession(env, request) {
  const secret = cookie(request, SESSION_COOKIE);
  if (secret && secret.length <= MAX_KEY_CHARS && env?.EDGE) {
    await rpc(env, 'browser/revoke', { secret }).catch(() => {});
  }
  return setCookie(SESSION_COOKIE, '', { maxAge: 0 });
}

/** Revokes one browser session owned by `personId` by its session id. */
export async function revokeBrowserSession(env, personId, sessionId) {
  if (typeof sessionId !== 'string' || !sessionId || sessionId.length > MAX_KEY_CHARS) return false;
  const res = await rpc(env, 'browser/revoke', { person: personId, id: sessionId });
  return !!res?.revoked;
}

// ---- App tokens (Authorization: Bearer <token>) ----

/** Creates a new app token in SessionStore. Returns { id, token }. */
export async function makeToken(env, personId, name) {
  const res = await rpc(env, 'token/create', { person: personId, name });
  if (!res?.ok || !res.token) throw new Error('could not create app token');
  return { id: res.id, token: res.token };
}

/**
 * Checks an app's bearer token against SessionStore. When `rotate` is true (POST /api/door/enter),
 * immediately revokes the old hash and returns `rotatedToken`.
 * @returns {Promise<{person: object, tokenId: string, rotatedToken: string | null} | null>}
 */
export async function tokenState(env, db, request, { rotate = false } = {}) {
  const token = bearer(request);
  if (!token || token.length > MAX_KEY_CHARS) return null;
  const res = await rpc(env, 'token/check', { token, rotate });
  if (!res?.ok || !res.person) return null;
  const person = await readPerson(db, res.person);
  if (!person) return null;
  return { person, tokenId: res.id, rotatedToken: res.rotatedToken || null };
}

/** Revokes one app token owned by `personId`. */
export async function revokeToken(env, personId, tokenId) {
  if (typeof tokenId !== 'string' || !tokenId || tokenId.length > MAX_KEY_CHARS) return false;
  const res = await rpc(env, 'token/revoke', { person: personId, id: tokenId });
  return !!res?.revoked;
}

// ---- Per-person listing & "end all sessions" ----

/** Lists active browser sessions and app tokens for a person's /u/<username> hub. */
export async function listPersonSessions(env, personId) {
  const res = await rpc(env, 'person/list', { person: personId });
  return {
    sessions: Array.isArray(res?.sessions) ? res.sessions : [],
    tokens: Array.isArray(res?.tokens) ? res.tokens : [],
  };
}

/** Instantly ends all browser sessions and (by default) app tokens for a person. */
export async function revokeAllSessions(env, personId, { exceptSessionId = '', includeTokens = true } = {}) {
  return rpc(env, 'person/revoke-all', { person: personId, exceptSessionId, includeTokens });
}

// ---- Device flow (10 min, one use) ----

export async function startDevice(env, name) {
  const res = await rpc(env, 'device/start', { name });
  return res?.ok ? { deviceCode: res.deviceCode, userCode: res.userCode, name: res.name } : null;
}

export async function deviceByCode(env, given) {
  const code = tidyUserCode(given);
  if (!code) return null;
  const res = await rpc(env, 'device/lookup', { code });
  return res?.found ? { code: res.code, name: res.name, approved: !!res.approved } : null;
}

export async function approveDevice(env, given, personId) {
  const code = tidyUserCode(given);
  if (!code) return null;
  const res = await rpc(env, 'device/approve', { code, person: personId });
  return res?.ok ? { name: res.name } : null;
}

export async function cancelDevice(env, given) {
  const code = tidyUserCode(given);
  if (!code) return false;
  const res = await rpc(env, 'device/cancel', { code });
  return !!res?.ok;
}

export async function pollDevice(env, db, deviceCode) {
  if (typeof deviceCode !== 'string' || !deviceCode || deviceCode.length > MAX_KEY_CHARS) return { status: 'expired' };
  const res = await rpc(env, 'device/poll', { deviceCode });
  if (res?.status !== 'approved') return { status: res?.status || 'expired' };
  const person = await readPerson(db, res.personId);
  if (!person) {
    await revokeToken(env, res.personId, res.tokenId).catch(() => {});
    return { status: 'expired' };
  }
  return {
    status: 'approved',
    token: res.token,
    person: { id: person.id, name: person.name, handle: person.handle || null },
  };
}

// ---- Owner claim codes (10 min, one use) & ticket nonces ----

export async function makeLink(env, castle) {
  const res = await rpc(env, 'claim/create', { castle });
  if (!res?.ok || !res.code) throw new Error('could not create claim code');
  return res.code;
}

export async function lookupClaim(env, code) {
  if (typeof code !== 'string' || !code || code.length > MAX_KEY_CHARS) return null;
  const res = await rpc(env, 'claim/lookup', { code });
  return res?.found ? res.castle : null;
}

export async function consumeClaim(env, code) {
  if (typeof code !== 'string' || !code || code.length > MAX_KEY_CHARS) return null;
  const res = await rpc(env, 'claim/consume', { code });
  return res?.found ? res.castle : null;
}

export async function consumeNonce(env, kind, nonce, exp) {
  const res = await rpc(env, 'nonce/consume', { kind, nonce, exp });
  return !!res?.ok;
}

// ---- A box pairing itself (30 min, one use; notes/self-host.md) ----

export const PAIR_INTERVAL = 3;

/** A box asks to be paired, giving its secret: { pairCode (the box keeps it), userCode (shown to a person) }. */
export async function startPair(env, key, host, place = '') {
  const res = await rpc(env, 'pair/start', { key, host, place });
  return res?.ok ? { pairCode: res.pairCode, userCode: res.userCode, expiresIn: res.expiresIn } : null;
}

/** The box waiting under a short code, without its secret: { code, host, approved }, or null. */
export async function pairByCode(env, given) {
  const code = tidyUserCode(given);
  if (!code) return null;
  const res = await rpc(env, 'pair/lookup', { code });
  return res?.found ? { code: res.code, host: res.host, place: res.place || '', approved: !!res.approved } : null;
}

/** Reserves the code for `castle` and hands back the box's secret (hex), or null. */
export async function reservePair(env, given, { castle, title, person, personName }) {
  const code = tidyUserCode(given);
  if (!code) return null;
  const res = await rpc(env, 'pair/approve', { code, castle, title, person, personName });
  return res?.ok && typeof res.key === 'string' ? res.key : null;
}

/** Puts an approval back (the castle could not be made after all). */
export async function undoPair(env, given) {
  const code = tidyUserCode(given);
  if (code) await rpc(env, 'pair/undo', { code }).catch(() => {});
}

/** The box asks how its pairing went: pending, expired, or approved with its castle and owner. */
export async function pollPair(env, pairCode, saved = false) {
  if (typeof pairCode !== 'string' || !pairCode || pairCode.length > MAX_KEY_CHARS) return { status: 'expired' };
  return rpc(env, 'pair/poll', { pairCode, saved });
}

/** Tells a castle's box, over its uplink, to look for join requests now. Never throws. */
export async function nudgeBox(env, castle) {
  if (!env?.EDGE || typeof castle !== 'string' || !castle) return false;
  try {
    const res = await env.EDGE.fetch(`https://edge.internal/_uplink/${castle}/nudge`, { headers: { 'X-Edge-Internal': '1' } });
    return res.ok;
  } catch {
    return false;
  }
}
