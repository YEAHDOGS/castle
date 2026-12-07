// c.dogs.red/api/door/*: sign-in with Google, Apple and Facebook, joining a castle by invite,
// the wait for approval, and the calls a castle's box makes (signed with its secret).
// See accounts/README.md for the whole flow and its setup.

import { allow } from '../../../accounts/lib/limits.js';
import { boxCaller } from '../../../accounts/lib/box.js';
import { authorizeUrl, enabledProviders, finish } from '../../../accounts/lib/providers.js';
import { messagePage } from '../../../accounts/lib/pages.js';
import { castleByName, createInvite, decide, endSession, listInvites, listRequests, liveInvite, membership, note, personFor, revokeInvite, sessionPerson, startSession, useInvite } from '../../../accounts/lib/door.js';
import { SITE, clientIp, cookie, json, now, randomKey, readBody, redirect, setCookie, sha256, withCookies } from '../../../accounts/lib/util.js';

const STATE_COOKIE = '__Host-door_state';
const STATE_SECONDS = 600;
const TURNSTILE_VERIFY = 'https://challenges.cloudflare.com/turnstile/v0/siteverify';
const MAX_BOX_BODY = 4096;
const TOO_MANY = 'Too many tries from here. Wait a few minutes and try again.';

/** Whether a form post came from c.dogs.red itself (or from a provider for its callback). */
function sameSite(request) {
  const origin = request.headers.get('Origin');
  return !origin || origin === SITE || origin === new URL(request.url).origin;
}

async function human(env, token, ip) {
  if (!env.TURNSTILE_SECRET) return true;
  if (!token) return false;
  const res = await fetch(TURNSTILE_VERIFY, { method: 'POST', body: new URLSearchParams({ secret: env.TURNSTILE_SECRET, response: token, remoteip: ip }) });
  const said = await res.json().catch(() => ({}));
  return said.success === true;
}

async function authStart(env, request, provider) {
  const db = env.DB;
  if (!sameSite(request)) return messagePage('That did not come from Castle', 'Open the invite link again.', 403);
  if (!enabledProviders(env).includes(provider)) return messagePage('Not switched on', 'That way of signing in is not available yet.', 404);
  if (!(await allow(db, 'auth', clientIp(request)))) return messagePage('Slow down', TOO_MANY, 429);
  const body = await readBody(request);
  if (!body) return messagePage('Something went wrong', 'Open the invite link again.', 400);
  const { castle: castleName = '', join = '', cf = '' } = body.fields;
  if (!(await human(env, cf, clientIp(request)))) return messagePage('One more moment', 'Castle could not tell this browser is a person. Go back and try again.', 403);
  const castle = castleName ? await castleByName(db, castleName) : null;
  let invite = null;
  if (join) {
    invite = castle ? await liveInvite(db, castle.name, join) : null;
    if (!invite) return messagePage('This invite has ended', 'It expired, was used up or was taken back. Ask for a new one.', 410);
  }
  const state = randomKey(24);
  const nonce = randomKey(16);
  const verifier = randomKey(32);
  await db
    .prepare('INSERT INTO auth_states (hash, provider, verifier, nonce, castle, invite, expires) VALUES (?, ?, ?, ?, ?, ?, ?)')
    .bind(await sha256(state), provider, verifier, nonce, castle?.name || null, invite?.id || null, now() + STATE_SECONDS)
    .run();
  // SameSite=None: Apple answers with a POST from its own site, which a Lax cookie would miss.
  return redirect(await authorizeUrl(env, provider, { state, nonce, verifier }), { 'Set-Cookie': setCookie(STATE_COOKIE, state, { maxAge: STATE_SECONDS, sameSite: 'None' }) }, 303);
}

async function authCallback(env, request, provider) {
  const db = env.DB;
  if (!enabledProviders(env).includes(provider)) return messagePage('Not switched on', 'That way of signing in is not available yet.', 404);
  if (!(await allow(db, 'auth', clientIp(request)))) return messagePage('Slow down', TOO_MANY, 429);
  let fields;
  if (request.method === 'POST') {
    const body = await readBody(request, 16384);
    fields = body?.fields || {};
  } else {
    fields = Object.fromEntries(new URL(request.url).searchParams);
  }
  const clear = setCookie(STATE_COOKIE, '', { maxAge: 0, sameSite: 'None' });
  if (fields.error) return withCookies(messagePage('Sign-in was cancelled', 'Nothing was changed. Open the invite link again to try once more.'), [clear]);
  const state = String(fields.state || '');
  if (!state || state !== cookie(request, STATE_COOKIE)) return withCookies(messagePage('Sign-in timed out', 'Open the invite link again, in this same browser.', 400), [clear]);
  const saved = await db.prepare('DELETE FROM auth_states WHERE hash = ? RETURNING provider, verifier, nonce, castle, invite, expires').bind(await sha256(state)).first();
  if (!saved || saved.provider !== provider || saved.expires < now()) return withCookies(messagePage('Sign-in timed out', 'Open the invite link again.', 400), [clear]);
  let who;
  try {
    who = await finish(env, provider, { code: fields.code, verifier: saved.verifier, nonce: saved.nonce, appleUser: fields.user });
  } catch (err) {
    return withCookies(messagePage('Sign-in did not work', `${err.message}. Try again.`, 400), [clear]);
  }
  const person = await personFor(db, provider, who.subject, who.name);
  const session = await startSession(db, person.id);
  const cookies = [clear, session];
  if (saved.castle && saved.invite) {
    const status = await useInvite(db, saved.invite, saved.castle, person.id);
    if (!status) return withCookies(messagePage('This invite has ended', 'You are signed in, but the invite expired or was used up while you signed in. Ask for a new one.', 410), cookies);
  }
  if (Math.random() < 0.05) await db.prepare('DELETE FROM auth_states WHERE expires < ?').bind(now()).run();
  return withCookies(redirect(saved.castle ? `/${saved.castle}` : '/', {}, 303), cookies);
}

/** Someone already signed in at c.dogs.red takes an invite with one tap. */
async function joinSignedIn(env, request) {
  const db = env.DB;
  if (!sameSite(request)) return messagePage('That did not come from Castle', 'Open the invite link again.', 403);
  if (!(await allow(db, 'auth', clientIp(request)))) return messagePage('Slow down', TOO_MANY, 429);
  const person = await sessionPerson(db, request);
  const body = await readBody(request);
  const castle = body ? await castleByName(db, body.fields.castle || '') : null;
  if (!person || !castle) return redirect('/', {}, 303);
  const invite = await liveInvite(db, castle.name, body.fields.join || '');
  const had = await membership(db, castle.name, person.id);
  if (!invite && !had) return messagePage('This invite has ended', 'It expired, was used up or was taken back. Ask for a new one.', 410);
  if (invite && !had) await useInvite(db, invite.id, castle.name, person.id);
  return redirect(`/${castle.name}`, {}, 303);
}

async function status(env, request) {
  const db = env.DB;
  if (!(await allow(db, 'status', clientIp(request)))) return json({ error: 'slow down' }, 429);
  const person = await sessionPerson(db, request);
  const castle = new URL(request.url).searchParams.get('castle') || '';
  if (!person) return json({ status: 'signed-out' });
  const row = await membership(db, castle, person.id);
  return json({ status: row?.status || 'none' });
}

async function signOut(env, request) {
  if (!sameSite(request)) return json({ error: 'refused' }, 403);
  return redirect('/', { 'Set-Cookie': await endSession(env.DB, request) }, 303);
}

/** The calls a castle's box makes, each signed with its secret (accounts/lib/box.js). */
async function boxCall(env, request, rest) {
  const db = env.DB;
  const body = request.method === 'GET' ? '' : await request.text();
  if (body.length > MAX_BOX_BODY) return json({ error: 'too large' }, 413);
  const castle = await boxCaller(env, request, body);
  if (!castle) return json({ error: 'not a box this site knows' }, 401);
  if (!(await allow(db, 'box', castle))) return json({ error: 'slow down' }, 429);
  let fields = {};
  try {
    fields = body ? JSON.parse(body) : {};
  } catch {
    return json({ error: 'bad body' }, 400);
  }
  const route = `${request.method} ${rest}`;
  if (route === 'GET ping') return json({ ok: true, castle, at: now() });
  if (route === 'GET requests') return json({ requests: await listRequests(db, castle) });
  if (route === 'POST decide') {
    const done = await decide(db, castle, fields.person, fields.approve === true);
    return done ? json({ ok: true }) : json({ error: 'no such request' }, 404);
  }
  if (route === 'GET invites') return json({ invites: await listInvites(db, castle) });
  if (route === 'POST invites') {
    const invite = await createInvite(db, castle, { expiresIn: fields.expiresIn ?? null, maxUses: fields.maxUses ?? null });
    if (!invite) return json({ error: 'an invite lasts 1 minute to 31 days, or forever, and is used 1 to 1000 times, or without a cap' }, 400);
    return json({ invite, url: `${SITE}/${castle}?join=${invite.key}` });
  }
  if (route === 'POST invites/revoke') return (await revokeInvite(db, castle, fields.id)) ? json({ ok: true }) : json({ error: 'no such invite' }, 404);
  return json({ error: 'no such call' }, 404);
}

export async function onRequest(context) {
  const { request, env, params } = context;
  if (!env.DB) return messagePage('Not set up yet', 'Castle accounts are not switched on here.', 503);
  const parts = Array.isArray(params.path) ? params.path : [params.path].filter(Boolean);
  const [first, second, third] = parts;
  const method = request.method;
  try {
    if (first === 'auth' && third === 'start' && method === 'POST') return await authStart(env, request, second);
    if (first === 'auth' && third === 'callback' && (method === 'GET' || method === 'POST')) return await authCallback(env, request, second);
    if (first === 'join' && method === 'POST') return await joinSignedIn(env, request);
    if (first === 'status' && method === 'GET') return await status(env, request);
    if (first === 'signout' && method === 'POST') return await signOut(env, request);
    if (first === 'box') return await boxCall(env, request, parts.slice(1).join('/'));
  } catch (err) {
    console.error('door', first, err?.message);
    await note(env.DB, null, null, 'error', `${first}: ${String(err?.message || err).slice(0, 200)}`).catch(() => {});
    return messagePage('Something went wrong', 'Castle could not finish that. Try again in a minute.', 500);
  }
  return json({ error: 'not found' }, 404);
}
