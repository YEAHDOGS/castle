// Sign in with Google, Apple and Facebook, checked here: no outside auth service holds anyone's
// identity. Each provider turns on when its secrets are set on the Pages project (see
// accounts/README.md). Codes are traded for tokens straight with the provider's token
// endpoint over TLS, so the ID token's issuer is the provider (OpenID Connect Core 3.1.3.7);
// its audience, expiry and nonce are still checked.

import { b64url, fromB64url, hmac, hex, now, SITE } from './util.js';

const GOOGLE_AUTH = 'https://accounts.google.com/o/oauth2/v2/auth';
const GOOGLE_TOKEN = 'https://oauth2.googleapis.com/token';
const GOOGLE_ISSUERS = ['https://accounts.google.com', 'accounts.google.com'];
const APPLE_AUTH = 'https://appleid.apple.com/auth/authorize';
const APPLE_TOKEN = 'https://appleid.apple.com/auth/token';
const APPLE_ISSUER = 'https://appleid.apple.com';
const APPLE_SECRET_SECONDS = 300;
const FACEBOOK_VERSION = 'v21.0';
const FACEBOOK_AUTH = `https://www.facebook.com/${FACEBOOK_VERSION}/dialog/oauth`;
const FACEBOOK_GRAPH = `https://graph.facebook.com/${FACEBOOK_VERSION}`;
const CLOCK_SKEW = 120;
const MAX_NAME = 60;
const encoder = new TextEncoder();

export const callbackUrl = (provider) => `${SITE}/api/door/auth/${provider}/callback`;

/** The providers whose secrets are set, in the order they are offered. */
export function enabledProviders(env) {
  const list = [];
  if (env.GOOGLE_CLIENT_ID && env.GOOGLE_CLIENT_SECRET) list.push('google');
  if (env.APPLE_CLIENT_ID && env.APPLE_TEAM_ID && env.APPLE_KEY_ID && env.APPLE_PRIVATE_KEY) list.push('apple');
  if (env.FACEBOOK_APP_ID && env.FACEBOOK_APP_SECRET) list.push('facebook');
  return list;
}

export const PROVIDER_LABELS = { google: 'Continue with Google', apple: 'Continue with Apple', facebook: 'Continue with Facebook' };

/** The PKCE challenge for a verifier (S256). */
async function challenge(verifier) {
  return b64url(await crypto.subtle.digest('SHA-256', encoder.encode(verifier)));
}

/** Where to send the browser to sign in. */
export async function authorizeUrl(env, provider, { state, nonce, verifier }) {
  if (provider === 'google') {
    const q = new URLSearchParams({
      client_id: env.GOOGLE_CLIENT_ID,
      redirect_uri: callbackUrl('google'),
      response_type: 'code',
      scope: 'openid profile',
      state,
      nonce,
      code_challenge: await challenge(verifier),
      code_challenge_method: 'S256',
      prompt: 'select_account',
    });
    return `${GOOGLE_AUTH}?${q}`;
  }
  if (provider === 'apple') {
    // Asking for the name needs form_post: Apple POSTs the answer back.
    const q = new URLSearchParams({ client_id: env.APPLE_CLIENT_ID, redirect_uri: callbackUrl('apple'), response_type: 'code', response_mode: 'form_post', scope: 'name', state, nonce });
    return `${APPLE_AUTH}?${q}`;
  }
  const q = new URLSearchParams({ client_id: env.FACEBOOK_APP_ID, redirect_uri: callbackUrl('facebook'), response_type: 'code', scope: 'public_profile', state });
  return `${FACEBOOK_AUTH}?${q}`;
}

/** The claims of a JWT, unchecked: only for a token that came straight from the token endpoint. */
function claimsOf(token) {
  const part = typeof token === 'string' ? token.split('.')[1] : null;
  const bytes = part ? fromB64url(part) : null;
  if (!bytes) return null;
  try {
    return JSON.parse(new TextDecoder().decode(bytes));
  } catch {
    return null;
  }
}

function checkClaims(claims, { issuers, audience, nonce }) {
  if (!claims || typeof claims.sub !== 'string' || !claims.sub) return 'the sign-in answer had no account';
  if (!issuers.includes(claims.iss)) return 'the sign-in answer came from the wrong issuer';
  const audiences = Array.isArray(claims.aud) ? claims.aud : [claims.aud];
  if (!audiences.includes(audience)) return 'the sign-in answer was meant for another site';
  if (typeof claims.exp !== 'number' || claims.exp + CLOCK_SKEW < now()) return 'the sign-in answer has expired';
  if (nonce && claims.nonce !== nonce) return 'the sign-in answer does not match this sign-in';
  return '';
}

const cleanName = (name) => String(name || '').replace(/[\u0000-\u001f\u007f]/g, '').trim().slice(0, MAX_NAME);

async function postForm(url, fields) {
  const res = await fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/x-www-form-urlencoded', Accept: 'application/json' }, body: new URLSearchParams(fields) });
  const body = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(`the provider refused the sign-in (${res.status})`);
  return body;
}

/** PEM (PKCS#8) to the bytes inside it. */
function pemBytes(pem) {
  const body = String(pem).replace(/\\n/g, '\n').replace(/-----[^-]+-----/g, '').replace(/\s+/g, '');
  return Uint8Array.from(atob(body), (c) => c.charCodeAt(0));
}

/** Apple's client secret: a short ES256 JWT signed with the key from the developer account. */
async function appleClientSecret(env) {
  const key = await crypto.subtle.importKey('pkcs8', pemBytes(env.APPLE_PRIVATE_KEY), { name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign']);
  const at = now();
  const head = b64url(encoder.encode(JSON.stringify({ alg: 'ES256', kid: env.APPLE_KEY_ID })));
  const body = b64url(encoder.encode(JSON.stringify({ iss: env.APPLE_TEAM_ID, iat: at, exp: at + APPLE_SECRET_SECONDS, aud: APPLE_ISSUER, sub: env.APPLE_CLIENT_ID })));
  // Web Crypto signs ECDSA as r||s, which is what JWS wants.
  const signature = await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, key, encoder.encode(`${head}.${body}`));
  return `${head}.${body}.${b64url(signature)}`;
}

/**
 * Trades the provider's answer for who signed in.
 * @returns {Promise<{subject: string, name: string}>}
 */
export async function finish(env, provider, { code, verifier, nonce, appleUser }) {
  if (!code || typeof code !== 'string' || code.length > 2048) throw new Error('the sign-in answer had no code');
  if (provider === 'google') {
    const token = await postForm(GOOGLE_TOKEN, { code, client_id: env.GOOGLE_CLIENT_ID, client_secret: env.GOOGLE_CLIENT_SECRET, redirect_uri: callbackUrl('google'), grant_type: 'authorization_code', code_verifier: verifier });
    const claims = claimsOf(token.id_token);
    const wrong = checkClaims(claims, { issuers: GOOGLE_ISSUERS, audience: env.GOOGLE_CLIENT_ID, nonce });
    if (wrong) throw new Error(wrong);
    return { subject: claims.sub, name: cleanName(claims.name || claims.given_name) };
  }
  if (provider === 'apple') {
    const token = await postForm(APPLE_TOKEN, { code, client_id: env.APPLE_CLIENT_ID, client_secret: await appleClientSecret(env), redirect_uri: callbackUrl('apple'), grant_type: 'authorization_code' });
    const claims = claimsOf(token.id_token);
    const wrong = checkClaims(claims, { issuers: [APPLE_ISSUER], audience: env.APPLE_CLIENT_ID, nonce });
    if (wrong) throw new Error(wrong);
    // Apple sends the name once, the first time, beside the code (not inside the token).
    let name = '';
    try {
      const user = JSON.parse(appleUser || '{}');
      name = [user?.name?.firstName, user?.name?.lastName].filter(Boolean).join(' ');
    } catch {
      /* no name this time */
    }
    return { subject: claims.sub, name: cleanName(name) };
  }
  const tokenUrl = `${FACEBOOK_GRAPH}/oauth/access_token?${new URLSearchParams({ client_id: env.FACEBOOK_APP_ID, client_secret: env.FACEBOOK_APP_SECRET, redirect_uri: callbackUrl('facebook'), code })}`;
  const tokenRes = await fetch(tokenUrl, { headers: { Accept: 'application/json' } });
  const token = await tokenRes.json().catch(() => ({}));
  if (!tokenRes.ok || typeof token.access_token !== 'string') throw new Error('Facebook refused the sign-in');
  // appsecret_proof ties the call to this app, so a token stolen elsewhere is no use here.
  const proof = hex(await hmac(encoder.encode(env.FACEBOOK_APP_SECRET), token.access_token));
  const meRes = await fetch(`${FACEBOOK_GRAPH}/me?${new URLSearchParams({ fields: 'id,name', access_token: token.access_token, appsecret_proof: proof })}`);
  const me = await meRes.json().catch(() => ({}));
  if (!meRes.ok || typeof me.id !== 'string' || !me.id) throw new Error('Facebook did not say who signed in');
  return { subject: me.id, name: cleanName(me.name) };
}
