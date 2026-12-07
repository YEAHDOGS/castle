// Small helpers for c.dogs.red's Pages Functions: encoding, hashing, signing, cookies.
// Web Crypto only; no packages.

export const DAY_SECONDS = 86400;
export const SITE = 'https://c.dogs.red';

const encoder = new TextEncoder();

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

export async function sha256Bytes(text) {
  return new Uint8Array(await crypto.subtle.digest('SHA-256', encoder.encode(text)));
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
  return found ? decodeURIComponent(found.slice(name.length + 1)) : '';
}

/** A Set-Cookie value. `__Host-` names are always Secure, Path=/ and have no Domain. */
export function setCookie(name, value, { maxAge, sameSite = 'Lax' }) {
  return `${name}=${encodeURIComponent(value)}; Path=/; Max-Age=${maxAge}; HttpOnly; Secure; SameSite=${sameSite}`;
}

export const escapeHtml = (text) => String(text ?? '').replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

/** The caller's address, as Cloudflare saw it. */
export const clientIp = (request) => request.headers.get('CF-Connecting-IP') || 'unknown';

export function json(body, status = 200, headers = {}) {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json; charset=utf-8', 'Cache-Control': 'no-store', ...headers } });
}

export function redirect(location, headers = {}, status = 302) {
  return new Response(null, { status, headers: { Location: location, 'Cache-Control': 'no-store', ...headers } });
}

/** Adds several Set-Cookie headers to a response (Headers.append keeps each one). */
export function withCookies(response, cookies) {
  for (const value of cookies) response.headers.append('Set-Cookie', value);
  return response;
}

/** A castle or person name: lower-case letters, digits and dashes, 2 to 40 long. */
export const validName = (name) => typeof name === 'string' && /^[a-z0-9](?:[a-z0-9-]{0,38}[a-z0-9])?$/.test(name) && name.length >= 2;

/** Reads a small request body as form fields or JSON, refusing anything over `limit` bytes. */
export async function readBody(request, limit = 8192) {
  const length = Number(request.headers.get('Content-Length') || 0);
  if (length > limit) return null;
  const text = await request.text();
  if (text.length > limit) return null;
  const type = request.headers.get('Content-Type') || '';
  if (type.includes('application/json')) {
    try {
      return { text, fields: JSON.parse(text || '{}') };
    } catch {
      return null;
    }
  }
  return { text, fields: Object.fromEntries(new URLSearchParams(text)) };
}
