// Small helpers for castle.dogs.red's Pages Functions: encoding, hashing, signing, cookies,
// origins, canonical host redirects, and castle/handle name validation. Web Crypto only.

export const DAY_SECONDS = 86400;
export const SITE = 'https://castle.dogs.red';
export const LEGACY_SITE = 'https://c.dogs.red';
export const LEGACY_HOST = 'c.dogs.red';

const encoder = new TextEncoder();

/**
 * The canonical origin for Castle accounts. Always https://castle.dogs.red,
 * unless DOOR_SITE names another (a local run: DOOR_SITE=http://localhost:8799 in .dev.vars;
 * never set in production).
 */
export function siteOf(env) {
  const given = String(env?.DOOR_SITE || '').trim().replace(/\/+$/, '');
  return /^https?:\/\/[a-z0-9.-]+(:\d{1,5})?$/.test(given) ? given : SITE;
}

/** Whether this request came to the canonical origin itself. */
export const onSite = (request, env) => new URL(request.url).origin === siteOf(env);

/** Whether this request arrived on the legacy c.dogs.red host. */
export const isLegacyHost = (request) => new URL(request.url).hostname.toLowerCase() === LEGACY_HOST;

/** 301 redirect keeping the exact path and query onto the canonical host. */
export function toCanonical(request, env) {
  const url = new URL(request.url);
  return redirect(`${siteOf(env)}${url.pathname}${url.search}`, {}, 301);
}

/** Origins accepted in Clerk's `azp` claim: canonical site, plus c.dogs.red during transition. */
export function allowedClerkOrigins(env) {
  const canonical = siteOf(env);
  return canonical === SITE ? [SITE, LEGACY_SITE] : [canonical];
}

export const now = () => Math.floor(Date.now() / 1000);

/** Bytes to base64url without padding. */
export function b64url(bytes) {
  const view = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  let text = '';
  for (const b of view) text += String.fromCharCode(b);
  return btoa(text).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

/** base64url (padding optional) to bytes; null when it is not base64url. */
export function fromB64url(text) {
  if (typeof text !== 'string' || !/^[A-Za-z0-9_-]*$/.test(text)) return null;
  const padded = text.replace(/-/g, '+').replace(/_/g, '/') + '==='.slice((text.length + 3) % 4);
  try {
    return Uint8Array.from(atob(padded), (c) => c.charCodeAt(0));
  } catch {
    return null;
  }
}

export const hex = (buffer) => [...new Uint8Array(buffer)].map((b) => b.toString(16).padStart(2, '0')).join('');

export function fromHex(text) {
  if (typeof text !== 'string' || !/^([0-9a-f]{2})+$/i.test(text)) return null;
  return Uint8Array.from(text.match(/../g), (pair) => parseInt(pair, 16));
}

/** A fresh random secret, base64url, `bytes` long before encoding. */
export function randomKey(bytes = 32) {
  return b64url(crypto.getRandomValues(new Uint8Array(bytes)));
}

export async function sha256(text) {
  return hex(await crypto.subtle.digest('SHA-256', typeof text === 'string' ? encoder.encode(text) : text));
}

async function hmacKey(keyBytes) {
  return crypto.subtle.importKey('raw', keyBytes, { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
}

/** HMAC-SHA256 of `text` under raw key bytes. */
export async function hmac(keyBytes, text) {
  return new Uint8Array(await crypto.subtle.sign('HMAC', await hmacKey(keyBytes), encoder.encode(text)));
}

/** Compares two byte arrays in time that does not depend on where they differ. */
export function sameBytes(a, b) {
  if (!a || !b || a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) diff |= a[i] ^ b[i];
  return diff === 0;
}

export function cookie(request, name) {
  const found = (request.headers.get('Cookie') || '').split(';').map((part) => part.trim()).find((part) => part.startsWith(`${name}=`));
  if (!found) return '';
  try {
    return decodeURIComponent(found.slice(name.length + 1));
  } catch {
    return '';
  }
}

/** A Set-Cookie value. `__Host-` names are always Secure, Path=/ and have no Domain. */
export function setCookie(name, value, { maxAge, sameSite = 'Strict' }) {
  return `${name}=${encodeURIComponent(value)}; Path=/; Max-Age=${maxAge}; HttpOnly; Secure; SameSite=${sameSite}`;
}

export const escapeHtml = (text) => String(text ?? '').replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

/** A value as a JavaScript literal that is safe inside an inline <script>. */
export const scriptValue = (value) =>
  JSON.stringify(value)
    .replace(/</g, '\\u003c')
    .replace(/>/g, '\\u003e')
    .replace(/&/g, '\\u0026')
    .replace(/[\u2027-\u202e]/g, (c) => `\\u${c.charCodeAt(0).toString(16)}`);

/** Characters that never belong in shown text: control, zero-width, line/paragraph separators, bidi. */
export const INVISIBLE = /[\u0000-\u001f\u007f-\u009f\u200b-\u200f\u2027-\u202e\u2060-\u2069\ufeff]/g;

/** One line of plain text: control characters out, spaces tidied, cut to `max` characters. */
export function cleanText(text, max) {
  return [...String(text ?? '').replace(INVISIBLE, ' ').replace(/\s+/g, ' ').trim()].slice(0, max).join('').trim();
}

/** The caller's address, as Cloudflare saw it. */
export const clientIp = (request) => request?.headers?.get('CF-Connecting-IP') || 'unknown';

export function json(body, status = 200, headers = {}) {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json; charset=utf-8', 'Cache-Control': 'no-store', 'X-Content-Type-Options': 'nosniff', ...headers } });
}

export function redirect(location, headers = {}, status = 302) {
  return new Response(null, { status, headers: { Location: location, 'Cache-Control': 'no-store', 'Referrer-Policy': 'no-referrer', ...headers } });
}

/** Adds several Set-Cookie headers to a response (Headers.append keeps each one). */
export function withCookies(response, cookies) {
  for (const value of cookies) {
    if (value) response.headers.append('Set-Cookie', value);
  }
  return response;
}

// ---- Castle names and user handles ----

/** Reserved first path segments that may never be claimed as a castle name. */
export const RESERVED_CASTLE_NAMES = new Set([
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
  'admin',
  'login',
  'signin',
  'signup',
  'join',
  'auth',
  'settings',
  'health',
  'status',
  'privacy',
  'docs',
  'thanks',
  'derp',
  'cdn-cgi',
  // Self-hosting (notes/self-host.md)
  'new',
  'pair',
  'install',
  // Existing landing / route segments
  'd',
  'index',
  'shots',
  'robots',
  'sitemap',
  'favicon',
  '404',
]);

const CASTLE_NAME_RE = /^[a-z0-9](?:[a-z0-9]|-(?=[a-z0-9]))*[a-z0-9]$/;

/** Normalizes a candidate castle name: trims, lowercases, and converts spaces to hyphens. */
export function normalizeCastleName(input) {
  if (typeof input !== 'string') return '';
  return input.trim().toLowerCase().replace(/\s+/g, '-');
}

/**
 * Valid castle name: 4..=30 chars, lowercase ASCII [a-z0-9-], no leading/trailing/consecutive
 * hyphens. Does not check reserved list (use isAllowedCastleName for full eligibility).
 */
export function validCastleName(name) {
  return typeof name === 'string' && name.length >= 4 && name.length <= 30 && CASTLE_NAME_RE.test(name);
}

/** Alias kept for existing callers. */
export const validName = validCastleName;

/** Whether a first path segment is blocked from being a castle name. */
export const isReservedCastleName = (name) => typeof name === 'string' && RESERVED_CASTLE_NAMES.has(name.toLowerCase());

/** Valid castle name AND not in the reserved first-path-segment list. */
export const isAllowedCastleName = (name) => validCastleName(name) && !RESERVED_CASTLE_NAMES.has(name);

/** The public hostname selects the castle. The existing path prefix stays on the wire. */
export const BOX_SUFFIX = '.box.dogs.red';
export const castleOrigin = (name) => 'https://' + name + BOX_SUFFIX;

export function castleFromOrigin(origin) {
  if (!origin?.startsWith('https://') || !origin.endsWith(BOX_SUFFIX)) return '';
  const name = origin.slice(8, -BOX_SUFFIX.length);
  return isAllowedCastleName(name) ? name : '';
}

const HANDLE_RE = /^[a-z0-9](?:[a-z0-9_-]{0,38}[a-z0-9])?$/;

/** Normalizes a Clerk username to a lowercase handle, or '' when invalid / looks like an email. */
export function normalizeHandle(input) {
  if (typeof input !== 'string' || input.includes('@')) return '';
  const cleaned = input.trim().toLowerCase();
  return validHandle(cleaned) ? cleaned : '';
}

/** Valid user handle for /u/<username>: lowercase ASCII letters, digits, underscores, hyphens. */
export function validHandle(handle) {
  return typeof handle === 'string' && handle.length >= 2 && handle.length <= 40 && HANDLE_RE.test(handle);
}

/** The bearer secret a call carries, or ''. */
export function bearer(request) {
  const given = request.headers.get('Authorization') || '';
  return /^Bearer [A-Za-z0-9._~+/=-]{1,8192}$/.test(given) ? given.slice(7) : '';
}

/** Reads a small request body as form fields or JSON, refusing anything over `limit` bytes. */
export async function readBody(request, limit = 8192) {
  const length = Number(request.headers.get('Content-Length') || 0);
  if (length > limit) return null;
  const text = await request.text();
  if (text.length > limit) return null;
  const type = request.headers.get('Content-Type') || '';
  if (type.includes('application/json')) {
    try {
      const fields = JSON.parse(text || '{}');
      return fields && typeof fields === 'object' && !Array.isArray(fields) ? { text, fields, json: true } : null;
    } catch {
      return null;
    }
  }
  return { text, fields: Object.fromEntries(new URLSearchParams(text)), json: false };
}

// ---- Origins: the site itself, and the Castle apps ----

/** The Castle apps' own origins (Tauri on each system) and any box on a tailnet. */
const APP_ORIGINS = ['tauri://localhost', 'http://tauri.localhost', 'https://tauri.localhost'];
const TAILNET_ORIGIN = /^https:\/\/(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.){2,}ts\.net(?::\d{1,5})?$/;

/** Whether an Origin is one of the Castle apps' (they call with a bearer token, never a cookie). */
export const isAppOrigin = (origin) => typeof origin === 'string' && (APP_ORIGINS.includes(origin) || TAILNET_ORIGIN.test(origin));

/** CORS headers for an app's origin: that origin alone, bearer only, never credentials. */
export function corsHeaders(origin) {
  if (!isAppOrigin(origin)) return {};
  return {
    'Access-Control-Allow-Origin': origin,
    'Access-Control-Allow-Methods': 'GET, POST',
    'Access-Control-Allow-Headers': 'Authorization, Content-Type',
    'Access-Control-Max-Age': '600',
    Vary: 'Origin',
  };
}

/**
 * Whether a cookie call is the site's own page calling itself. A POST must say where it
 * comes from (every browser sends Origin on one); a GET may leave it out but must not come
 * from another site.
 */
export function sameOrigin(request, env) {
  const origin = request.headers.get('Origin');
  const site = siteOf(env);
  if (origin !== null) return origin === site;
  const fetchSite = request.headers.get('Sec-Fetch-Site');
  if (request.method !== 'GET' && request.method !== 'HEAD') {
    return false;
  }
  return !fetchSite || fetchSite === 'same-origin' || fetchSite === 'none';
}

/**
 * A path on this site to go on to after signing in: one leading slash, nothing that could
 * leave the site or the path (no `//`, backslash, control character or scheme), bounded.
 * Answers the path, or '' when it is not one.
 */
export function localPath(given, max = 2200) {
  if (typeof given !== 'string' || !given.startsWith('/') || given.length > max) return '';
  if (given.startsWith('//') || given.includes('\\') || /[\u0000-\u001f\u007f-\u009f\s]/.test(given)) return '';
  let decoded;
  try {
    decoded = decodeURIComponent(given);
  } catch {
    return '';
  }
  if (decoded.startsWith('//') || decoded.includes('\\') || /[\u0000-\u001f\u007f-\u009f]/.test(decoded) || /^\/[a-z][a-z0-9+.-]*:/i.test(decoded)) return '';
  return given;
}
