// Server-side beta password gate for Castle account creations and castle joins.
//
// Controlled purely by the Cloudflare Pages secret CASTLE_BETA_PASSWORD:
// - Unset/empty: gate is off.
// - Set: checked strictly on the server with constant-time HMAC-SHA256, never sent to client JS.
//   A verified visitor receives an HttpOnly, Secure, SameSite=Lax `__Host-castle_beta` cookie
//   signed with CASTLE_BETA_PASSWORD (so rotating or removing the secret invalidates old passes).

import { DAY_SECONDS, cookie, hmac, now, sameBytes, setCookie } from './util.js';

export const BETA_COOKIE = '__Host-castle_beta';
const BETA_DAYS = 30;
const BETA_LABEL = 'castle-beta\n';
const CHECK_LABEL = 'castle-beta-check\n';
const encoder = new TextEncoder();

/** Returns the configured beta password, or '' when the beta gate is switched off. */
export function betaSecret(env) {
  return String(env?.CASTLE_BETA_PASSWORD || '').trim();
}

export const betaEnabled = (env) => betaSecret(env).length > 0;

/** Constant-time password check using HMAC-SHA256 keyed by the secret itself. */
export async function checkBetaPassword(env, given) {
  const secret = betaSecret(env);
  if (!secret) return true;
  const candidate = String(given || '').trim();
  if (!candidate || candidate.length > 256) return false;
  const key = encoder.encode(secret);
  const [a, b] = await Promise.all([
    hmac(key, `${CHECK_LABEL}${candidate}`),
    hmac(key, `${CHECK_LABEL}${secret}`),
  ]);
  return sameBytes(a, b);
}

/** Mints a signed `__Host-castle_beta` Set-Cookie value valid for BETA_DAYS. */
export async function betaCookie(env, at = now()) {
  const secret = betaSecret(env);
  if (!secret) return '';
  const exp = at + BETA_DAYS * DAY_SECONDS;
  const sig = await hmac(encoder.encode(secret), `${BETA_LABEL}${exp}`);
  const hexSig = [...sig].map((b) => b.toString(16).padStart(2, '0')).join('');
  return setCookie(BETA_COOKIE, `${exp}.${hexSig}`, { maxAge: BETA_DAYS * DAY_SECONDS, sameSite: 'Lax' });
}

/** True when the beta gate is off OR the request carries a valid, unexpired `__Host-castle_beta` cookie. */
export async function hasBetaPass(env, request, at = now()) {
  const secret = betaSecret(env);
  if (!secret) return true;
  const raw = cookie(request, BETA_COOKIE);
  if (!raw) return false;
  const dot = raw.indexOf('.');
  if (dot <= 0) return false;
  const exp = Number(raw.slice(0, dot));
  const givenHex = raw.slice(dot + 1);
  if (!Number.isFinite(exp) || exp <= at || !/^[0-9a-f]{64}$/.test(givenHex)) return false;
  const expected = await hmac(encoder.encode(secret), `${BETA_LABEL}${exp}`);
  const given = new Uint8Array(givenHex.match(/../g).map((h) => parseInt(h, 16)));
  return sameBytes(expected, given);
}
