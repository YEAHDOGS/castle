// castle.dogs.red/api/door/*: the JSON calls behind the pages, the Castle apps' calls,
// and the calls a castle's box makes (signed with its secret).
//
// Who may call what:
// - The site's own pages use the __Host-door cookie (verified & rotated in SessionStore),
//   and only from the site itself (Origin check).
// - The Castle apps use `Authorization: Bearer <app token>` (verified in SessionStore,
//   rotated on POST enter) with CORS for Tauri / tailnet origins, never credentials.
// - A box signs each call over its name, time, method, path and body SHA-256 (box.js).

import { allow } from './limits.js';
import { appTarget } from './apppath.js';
import { boxCaller, mintTicket } from './box.js';
import { checkPage, coverOf, readPage, readPageForBox, savePage } from './basepage.js';
import { clerkConfig, clerkPerson, inviteToClerk, verifySessionToken } from './clerk.js';
import { deleteCastle } from './db.js';
import {
  askToJoin,
  castleByName,
  castleDoorUrl,
  castlesOf,
  claimCastle,
  createInvite,
  decide,
  editInvite,
  joinTicket,
  listInvites,
  listRequests,
  liveInvite,
  membership,
  note,
  pairCastle,
  personFor,
  revokeInvite,
  setName,
  updateCastle,
  useInvite,
} from './door.js';
import {
  DEVICE_INTERVAL,
  DEVICE_SECONDS,
  LINK_SECONDS,
  PAIR_INTERVAL,
  SESSION_COOKIE,
  approveDevice,
  cancelDevice,
  endSession,
  makeLink,
  nudgeBox,
  pollDevice,
  pollPair,
  revokeAllSessions,
  revokeBrowserSession,
  revokeToken,
  sessionState,
  startDevice,
  startPair,
  startSession,
  tidyUserCode,
  tokenState,
} from './sessions.js';
import { messagePage, namePage } from './pages.js';
import { setReauthCookie } from './routes.js';
import { noteTutorial, tutorialsOf } from './tutorials.js';
import {
  bearer,
  clientIp,
  corsHeaders,
  isAppOrigin,
  isLegacyHost,
  json,
  localPath,
  now,
  readBody,
  redirect,
  sameOrigin,
  setCookie,
  siteOf,
  toCanonical,
  validCastleName,
  withCookies,
} from './util.js';

const MAX_BOX_BODY = 8192;
const MAX_PAGE_BODY = 512 * 1024;
const MAX_CODE = 128;
const TOO_MANY = 'Too many tries from here. Wait a few minutes and try again.';

const refused = () => json({ error: 'refused: this call must come from castle.dogs.red itself' }, 403);
const slow = () => json({ error: TOO_MANY }, 429);
const fromForm = (request) => (request.headers.get('Content-Type') || '').includes('application/x-www-form-urlencoded');

function hubUrlFor(person, suffix = '') {
  const base = person?.handle ? `/u/${person.handle}` : '/account';
  return suffix && person?.handle ? `${base}/${suffix}` : base;
}

/**
 * Who is calling: an app (by its bearer token) or the site's own page (by its cookie).
 * @returns {Promise<{refused: true} | {kind: 'app'|'browser', person: object|null, sessionId?: string, tokenId?: string, rotatedCookie?: string|null, rotatedToken?: string|null}>}
 */
export async function whoCalls(env, request, { rotateToken = false, forceRotateSession = false } = {}) {
  const db = env.DB;
  const origin = request.headers.get('Origin');
  if (bearer(request)) {
    if (origin && origin !== siteOf(env) && !isAppOrigin(origin)) return { refused: true };
    const found = await tokenState(env, db, request, { rotate: rotateToken });
    return {
      kind: 'app',
      person: found?.person || null,
      tokenId: found?.tokenId || '',
      rotatedToken: found?.rotatedToken || null,
    };
  }
  if (!sameOrigin(request, env)) return { refused: true };
  const found = await sessionState(env, db, request, { forceRotate: forceRotateSession });
  return {
    kind: 'browser',
    person: found?.person || null,
    sessionId: found?.sessionId || '',
    rotatedCookie: found?.rotatedCookie || null,
  };
}

// ---- Signing in (the site's pages) ----

export async function nextAfterSignIn(db, person, fields, { askName = false, env = null } = {}) {
  let next = hubUrlFor(person);
  const castle = validCastleName(fields.castle) ? await castleByName(db, fields.castle) : null;
  const device = tidyUserCode(fields.device);
  const claimCode = typeof fields.claim === 'string' && fields.claim.length <= MAX_CODE ? fields.claim : '';
  const invite = typeof fields.invite === 'string' && fields.invite.length <= MAX_CODE ? fields.invite : '';
  const to = localPath(typeof fields.to === 'string' ? fields.to : '');
  const pair = tidyUserCode(fields.pair);
  if (device) next = `/link?code=${device}`;
  else if (pair) next = `/pair?code=${pair}`;
  else if (claimCode) next = `/claim?code=${encodeURIComponent(claimCode)}`;
  else if (castle && invite) {
    if (!fields.confirm) {
      const live = await liveInvite(db, castle.name, invite, person.id);
      if (live && (await useInvite(db, live, castle.name, person.id)) === 'pending' && env) await nudgeBox(env, castle.name);
    }
    next = `/${castle.name}/invite?k=${encodeURIComponent(invite)}`;
  } else if (to && castle && isCastlePath(to, castle.name)) next = to;
  else if (castle) next = `/${castle.name}`;
  else if (fields.account === true) next = hubUrlFor(person);
  if (!person.name || askName) next = `/account?name&then=${encodeURIComponent(next)}`;
  return next;
}

function isCastlePath(path, castle) {
  if (path === `/${castle}`) return true;
  const at = path.indexOf('?');
  const target = appTarget(at < 0 ? path : path.slice(0, at), at < 0 ? '' : path.slice(at));
  return !!target && target.castle === castle;
}

async function session(env, request) {
  const db = env.DB;
  const clerk = clerkConfig(env);
  if (!clerk) return json({ error: 'Sign-in is not switched on yet.' }, 503);
  if (!env.EDGE) return json({ error: 'Session store is not connected yet.' }, 503);
  if (!sameOrigin(request, env)) return refused();
  if (!(await allow(db, 'auth', clientIp(request)))) return slow();
  const body = await readBody(request);
  if (!body?.json) return json({ error: 'bad body' }, 400);
  const checked = await verifySessionToken(env, bearer(request), { config: clerk });
  if (!checked.ok) return json({ error: `Castle could not check this sign-in: ${checked.why}. Try again.` }, 401);
  const seen = await clerkPerson(clerk, checked.subject);
  const person = await personFor(db, checked.subject, seen);
  if (!person) return json({ error: 'Castle could not reach the sign-in service. Try again in a minute.' }, 503);
  // Rotate on every sign-in: revoke any prior browser cookie and start a fresh DO session.
  await endSession(env, request);
  const started = await startSession(env, person.id, request);
  if (person.fresh) await note(db, null, person.id, 'person.made');
  const next = await nextAfterSignIn(db, person, body.fields, { askName: person.fresh && seen?.nameFrom !== 'name', env });
  return withCookies(json({ ok: true, next }), [started.cookie, setReauthCookie()]);
}

// ---- The account: who am I, sign out, session & token management ----

async function me(env, request, caller) {
  if (!(await allow(env.DB, 'app', clientIp(request)))) return slow();
  if (!caller.person) return json({ error: 'signed out' }, 401);
  const castles = await castlesOf(env.DB, caller.person.id);
  return json({
    person: { id: caller.person.id, name: caller.person.name, handle: caller.person.handle || null },
    castles: castles.map(({ name, title, status, role }) => ({ name, title, status, role })),
  });
}

/** Which of the app's tutorials this account has had; a POST notes one ({ section }) or all ({ all: true }). */
async function tutorials(env, request, caller) {
  if (!(await allow(env.DB, 'app', clientIp(request)))) return slow();
  if (!caller.person) return json({ error: 'signed out' }, 401);
  if (request.method === 'GET') return json(await tutorialsOf(env.DB, caller.person.id));
  const body = await readBody(request, 2048);
  const kept = body ? await noteTutorial(env.DB, caller.person.id, body.fields) : null;
  return kept ? json(kept) : json({ error: 'which tutorial?' }, 400);
}

async function signOut(env, request, caller) {
  if (caller.kind === 'app') {
    if (caller.person) await revokeToken(env, caller.person.id, caller.tokenId);
    return json({ ok: true });
  }
  const cleared = await endSession(env, request);
  return withCookies(fromForm(request) ? redirect('/account', {}, 303) : json({ ok: true }), [cleared, setReauthCookie()]);
}

/** An app opens a castle: mints an app ticket and returns the rotated app token. */
async function enter(env, request, caller) {
  const db = env.DB;
  if (!(await allow(db, 'app', clientIp(request)))) return slow();
  if (caller.kind !== 'app') return json({ error: 'only an app with its token can ask for this' }, 403);
  if (!caller.person) return json({ error: 'signed out' }, 401);
  const body = await readBody(request);
  const castle = body ? await castleByName(db, String(body.fields.castle || '')) : null;
  if (!castle) return json({ error: 'no such castle' }, 404);
  const row = await membership(db, castle.name, caller.person.id);
  if (row?.status !== 'approved') return json({ error: `you are not let in to ${castle.title || castle.name}` }, 403);
  const ticket = await mintTicket(env, { castle: castle.name, person: caller.person.id, name: caller.person.name || '', app: true });
  if (!ticket) return json({ error: 'this castle is not ready: its box has not been linked to Castle yet' }, 503);
  const payload = { door: castleDoorUrl(env, castle.name), ticket };
  if (caller.rotatedToken) payload.token = caller.rotatedToken;
  return json(payload);
}

async function status(env, request, caller) {
  if (!(await allow(env.DB, 'status', clientIp(request)))) return json({ error: 'slow down' }, 429);
  if (!caller.person) return json({ status: 'signed-out' });
  const castle = new URL(request.url).searchParams.get('castle') || '';
  const row = validCastleName(castle) ? await membership(env.DB, castle, caller.person.id) : null;
  return json({ status: row?.status || 'none' });
}

/**
 * Mints a fresh short-lived join-only ticket so a waiting phone can retry registering its
 * device after a transient network error or expired ticket. Only for pending non-owners.
 */
async function joinTicketCall(env, request, caller) {
  if (!(await allow(env.DB, 'status', clientIp(request)))) return json({ error: 'slow down' }, 429);
  if (!caller.person) return json({ status: 'signed-out' }, 401);
  if (caller.kind !== 'browser') return json({ error: 'browser session required' }, 403);
  const body = await readBody(request, 2048);
  const name = String(body?.fields.castle || '');
  const castle = validCastleName(name) ? await castleByName(env.DB, name) : null;
  if (!castle) return json({ error: 'no such castle' }, 404);
  const row = await membership(env.DB, castle.name, caller.person.id);
  if (!row || row.status !== 'pending' || row.role === 'owner') {
    return json({ status: row?.status || 'none' });
  }
  const ticket = await joinTicket(env, castle, caller.person);
  if (!ticket) return json({ error: 'this castle is not ready' }, 503);
  return json({ status: 'pending', ticket });
}

// ---- Apps and TVs signing in (the device flow, backed by SessionStore DO) ----

async function deviceStart(env, request) {
  if (!env.EDGE) return json({ error: 'Session store is not connected yet.' }, 503);
  if (!(await allow(env.DB, 'device', clientIp(request)))) return slow();
  const body = await readBody(request, 2048);
  if (!body) return json({ error: 'bad body' }, 400);
  const made = await startDevice(env, body.fields.name);
  if (!made) return json({ error: 'try again' }, 503);
  return json({
    device_code: made.deviceCode,
    user_code: made.userCode,
    url: `${siteOf(env)}/link?code=${made.userCode}`,
    interval: DEVICE_INTERVAL,
    expires_in: DEVICE_SECONDS,
  });
}

async function devicePoll(env, request) {
  if (!env.EDGE) return json({ error: 'Session store is not connected yet.' }, 503);
  if (!(await allow(env.DB, 'poll', clientIp(request)))) return slow();
  const body = await readBody(request, 2048);
  if (!body) return json({ error: 'bad body' }, 400);
  return json(await pollDevice(env, env.DB, body.fields.device_code));
}

async function deviceAnswer(env, request, caller, approve) {
  const db = env.DB;
  if (!(await allow(db, 'auth', clientIp(request)))) return slow();
  if (!caller.person) return json({ error: 'Sign in first.' }, 401);
  const body = await readBody(request, 2048);
  const code = body ? body.fields.user_code : '';
  if (approve) {
    const done = await approveDevice(env, code, caller.person.id);
    if (!done) return json({ error: 'This sign-in has ended. Start again on the device.' }, 410);
    await note(db, null, caller.person.id, 'device.approved', done.name);
    return json({ ok: true });
  }
  await cancelDevice(env, code);
  return json({ ok: true });
}

// ---- The site's own forms and calls ----

async function claimCall(env, request, caller) {
  const db = env.DB;
  if (!(await allow(db, 'auth', clientIp(request)))) return slow();
  if (!caller.person) return json({ error: 'Sign in first.' }, 401);
  const body = await readBody(request, 2048);
  const done = await claimCastle(env, db, String(body?.fields.code || '').slice(0, MAX_CODE + 1), caller.person.id);
  if (done.error === 'taken') return json({ error: 'This castle is already linked to another account.' }, 409);
  if (done.error) return json({ error: 'This link has ended. Make a new one in the Castle app at home.' }, 410);
  // Rotate the browser session cookie on privilege change (claiming castle ownership).
  const rotated = caller.rotatedCookie ? null : await sessionState(env, db, request, { forceRotate: true });
  await nudgeBox(env, done.castle);
  const res = json({ ok: true, castle: done.castle });
  return rotated?.rotatedCookie ? withCookies(res, [rotated.rotatedCookie]) : res;
}

async function nameCall(env, request, caller) {
  if (!caller.person) return redirect('/account', {}, 303);
  const body = await readBody(request, 2048);
  const then = localPath(String(body?.fields.then || '')) || hubUrlFor(caller.person);
  const name = await setName(env.DB, caller.person.id, body?.fields.name);
  if (!name) return namePage({ then, name: String(body?.fields.name || '').slice(0, 60), wrong: true });
  return redirect(then, {}, 303);
}

/**
 * Pulls the signed-in person's latest username (handle) and sign-in providers directly from
 * Clerk's Backend API so edits made inside Clerk's UserProfile widget take effect immediately.
 */
async function syncCall(env, request, caller) {
  if (!caller.person) return json({ error: 'signed out' }, 401);
  if (caller.kind !== 'browser') return json({ error: 'browser session required' }, 403);
  const clerk = clerkConfig(env);
  if (!clerk) return json({ error: 'Sign-in is not switched on yet.' }, 503);
  if (!(await allow(env.DB, 'auth', clientIp(request)))) return slow();
  const ident = await env.DB
    .prepare("SELECT subject FROM identities WHERE provider = 'clerk' AND person = ?")
    .bind(caller.person.id)
    .first();
  if (!ident?.subject) return json({ error: 'no linked Clerk identity' }, 404);
  const seen = await clerkPerson(clerk, ident.subject);
  if (!seen) return json({ error: 'Castle could not reach the sign-in service. Try again in a minute.' }, 503);
  const updated = await personFor(env.DB, ident.subject, seen);
  if (!updated) return json({ error: 'sync failed' }, 500);
  const changed =
    (updated.handle || null) !== (caller.person.handle || null) ||
    (seen.providers || '') !== (caller.person.providers || '');
  return json({
    ok: true,
    changed,
    person: { id: updated.id, name: updated.name, handle: updated.handle || null, providers: seen.providers || '' },
  });
}

async function joinCall(env, request, caller) {
  const db = env.DB;
  if (!(await allow(db, 'auth', clientIp(request)))) return messagePage('Slow down', TOO_MANY, 429);
  const body = await readBody(request, 2048);
  const castle = body ? await castleByName(db, String(body.fields.castle || '')) : null;
  if (!castle) return redirect('/account', {}, 303);
  const key = String(body.fields.k || '').slice(0, MAX_CODE + 1);
  const back = `/${castle.name}/invite?k=${encodeURIComponent(key)}`;
  if (!caller.person) return redirect(back, {}, 303);
  const invite = await liveInvite(db, castle.name, key, caller.person.id);
  if (invite && (await useInvite(db, invite, castle.name, caller.person.id)) === 'pending') await nudgeBox(env, castle.name);
  return redirect(back, {}, 303);
}

async function askCall(env, request, caller) {
  const db = env.DB;
  if (!(await allow(db, 'auth', clientIp(request)))) return messagePage('Slow down', TOO_MANY, 429);
  const body = await readBody(request, 2048);
  const castle = body ? await castleByName(db, String(body.fields.castle || '')) : null;
  if (!castle) return redirect('/account', {}, 303);
  const back = `/${castle.name}`;
  if (!caller.person) return redirect(back, {}, 303);
  const doc = await readPage(db, castle.name);
  if (doc.published === true && doc.showAskToJoin === true && (await askToJoin(db, castle.name, caller.person.id)) === 'pending') await nudgeBox(env, castle.name);
  return redirect(back, {}, 303);
}

async function revokeSessionCall(env, request, caller) {
  if (!caller.person) return fromForm(request) ? redirect('/account', {}, 303) : json({ error: 'signed out' }, 401);
  const body = await readBody(request, 2048);
  const id = String(body?.fields.id || '');
  const done = await revokeBrowserSession(env, caller.person.id, id);
  if (done) await note(env.DB, null, caller.person.id, 'session.revoked', id);
  const endingSelf = done && id === caller.sessionId;
  const then = localPath(String(body?.fields.then || '')) || hubUrlFor(caller.person, 'devices');
  const res = fromForm(request)
    ? redirect(endingSelf ? '/account' : then, {}, 303)
    : done
      ? json({ ok: true })
      : json({ error: 'no such session' }, 404);
  return endingSelf ? withCookies(res, [setCookie(SESSION_COOKIE, '', { maxAge: 0 })]) : res;
}

async function revokeAllSessionsCall(env, request, caller) {
  if (!caller.person) return fromForm(request) ? redirect('/account', {}, 303) : json({ error: 'signed out' }, 401);
  const body = await readBody(request, 2048);
  const includeTokens = body?.fields?.includeTokens !== false && body?.fields?.includeTokens !== '0';
  const result = await revokeAllSessions(env, caller.person.id, { includeTokens });
  await note(env.DB, null, caller.person.id, 'session.revoked_all');
  const cleared = setCookie(SESSION_COOKIE, '', { maxAge: 0 });
  const res = fromForm(request)
    ? redirect('/account', {}, 303)
    : json({ ok: true, revokedSessions: result.revokedSessions || 0, revokedTokens: result.revokedTokens || 0 });
  return withCookies(res, [cleared]);
}

async function revokeTokenCall(env, request, caller) {
  if (!caller.person) return fromForm(request) ? redirect('/account', {}, 303) : json({ error: 'signed out' }, 401);
  const body = await readBody(request, 2048);
  const id = String(body?.fields.id || '');
  const done = await revokeToken(env, caller.person.id, id);
  if (done) await note(env.DB, null, caller.person.id, 'token.revoked', id);
  const then = localPath(String(body?.fields.then || '')) || hubUrlFor(caller.person, 'devices');
  if (fromForm(request)) return redirect(then, {}, 303);
  return done ? json({ ok: true }) : json({ error: 'no such app' }, 404);
}

async function cover(env, request) {
  if (!(await allow(env.DB, 'status', clientIp(request)))) return new Response(null, { status: 429 });
  const castle = new URL(request.url).searchParams.get('castle') || '';
  const found = validCastleName(castle) ? await coverOf(env.DB, castle) : null;
  if (!found) return new Response(null, { status: 404, headers: { 'Cache-Control': 'no-store' } });
  return new Response(found.bytes, {
    headers: {
      'Content-Type': found.type,
      'Cache-Control': 'public, max-age=3600',
      'X-Content-Type-Options': 'nosniff',
      'Content-Security-Policy': "default-src 'none'; sandbox",
      'Cross-Origin-Resource-Policy': 'same-origin',
      'X-Robots-Tag': 'noindex',
    },
  });
}

// ---- The calls a castle's box makes (signed with its secret) ----

async function boxCall(env, request, rest) {
  const db = env.DB;
  const route = `${request.method} ${rest}`;
  const limit = route === 'PUT page' ? MAX_PAGE_BODY : MAX_BOX_BODY;
  if (Number(request.headers.get('Content-Length') || 0) > limit) return json({ error: 'too large' }, 413);
  const body = request.method === 'GET' ? '' : await request.text();
  if (body.length > limit) return json({ error: 'too large' }, 413);
  const castle = await boxCaller(env, request, body);
  if (!castle) return json({ error: 'not a box this site knows' }, 401);
  if (!(await allow(db, 'box', castle))) return json({ error: 'slow down' }, 429);
  let fields = {};
  try {
    fields = body ? JSON.parse(body) : {};
  } catch {
    return json({ error: 'bad body' }, 400);
  }
  if (!fields || typeof fields !== 'object' || Array.isArray(fields)) return json({ error: 'bad body' }, 400);
  if (route === 'GET ping') return json({ ok: true, castle, at: now() });
  if (route === 'POST castle') {
    const done = await updateCastle(env, db, castle, { title: fields.title ?? null, door: fields.door ?? null });
    return done.error ? json({ error: done.error }, 400) : json({ ok: true, castle: done.castle });
  }
  const row = await castleByName(db, castle);
  if (!row) return json({ error: 'this castle is not set up at castle.dogs.red yet: the box sends its shown name and door first (POST box/castle)' }, 409);
  const site = siteOf(env);
  if (route === 'GET requests') return json({ requests: await listRequests(db, castle) });
  if (route === 'POST decide') {
    const done = await decide(db, castle, fields.person, fields.approve === true);
    return done ? json({ ok: true }) : json({ error: 'no such request' }, 404);
  }
  if (route === 'GET invites') return json({ invites: await listInvites(db, castle) });
  if (route === 'POST invites') {
    const invite = await createInvite(db, castle, {
      expires: fields.expires,
      expiresIn: fields.expiresIn,
      maxUses: fields.maxUses,
      onePerson: fields.onePerson,
      label: fields.label,
      note: fields.note,
      summary: fields.summary,
    });
    if (!invite) {
      return json(
        { error: 'an invite must expire between 1 minute and 90 days from now, have maxUses 1..50, boolean onePerson, label <= 60 chars, note <= 280 chars, and summary of <= 20 strings' },
        400,
      );
    }
    const url = `${site}/${castle}/invite?k=${invite.key}`;
    // An address: Clerk emails them an invitation to make their account (sign-up is by
    // invitation only), landing on this invite. The address is passed on, never stored.
    if (typeof fields.email === 'string' && fields.email.trim()) {
      const sent = await inviteToClerk(clerkConfig(env), fields.email, url);
      if (sent.ok) return json({ invite, url, emailed: true });
      return json({
        invite,
        url,
        emailed: false,
        emailExists: !!sent.exists,
        emailError: sent.exists ? 'they already have a Castle account, so send them the link' : sent.why,
      });
    }
    return json({ invite, url });
  }
  if (route === 'POST invites/edit') {
    const done = await editInvite(db, castle, fields);
    if (done.error) return json({ error: done.error }, done.status || 400);
    return json({ ok: true, invite: done.invite });
  }
  if (route === 'POST invites/revoke') return (await revokeInvite(db, castle, fields.id)) ? json({ ok: true }) : json({ error: 'no such invite' }, 404);
  if (route === 'GET page') return json({ page: await readPageForBox(db, castle) });
  if (route === 'PUT page') {
    const checked = checkPage(fields.page && typeof fields.page === 'object' ? fields.page : fields);
    if (checked.error) return json({ error: checked.error }, 400);
    const updated = await savePage(db, castle, checked);
    await note(db, castle, null, 'page.saved');
    return json({ ok: true, updated });
  }
  if (route === 'POST link') {
    if (!env.EDGE) return json({ error: 'Session store is not connected yet.' }, 503);
    const code = await makeLink(env, castle);
    await note(db, castle, null, 'link.made');
    return json({ code, url: `${site}/claim?code=${code}`, expires_in: LINK_SECONDS });
  }
  return json({ error: 'no such call' }, 404);
}

// ---- A box that sets itself up (notes/self-host.md) ----

const PAIR_KEY = /^[0-9a-f]{64}$/;

/**
 * POST /api/door/pair/start { key, host }: a box with no castle yet (the installer, or "Use
 * this as a Castle" in the app) hands over the secret it made and gets a short code to show.
 * No sign-in: the code does nothing until a signed-in person approves it.
 */
async function pairStart(env, request) {
  if (!env.EDGE) return json({ error: 'Session store is not connected yet.' }, 503);
  if (!(await allow(env.DB, 'device', clientIp(request)))) return slow();
  const body = await readBody(request, 2048);
  const key = String(body?.fields.key || '').toLowerCase();
  if (!PAIR_KEY.test(key)) return json({ error: 'key must be 64 hex characters' }, 400);
  // Where the machine asked from, as Cloudflare saw it: shown beside its name when the code is
  // opened, so a code sent by someone else, from somewhere else, gives itself away.
  const cf = request.cf || {};
  const place = [cf.city, cf.country].filter((v) => typeof v === 'string' && v.trim()).join(', ');
  const made = await startPair(env, key, String(body.fields.host || ''), place);
  if (!made) return json({ error: 'try again' }, 503);
  return json({
    pair_code: made.pairCode,
    user_code: made.userCode,
    url: `${siteOf(env)}/pair?code=${made.userCode}`,
    interval: PAIR_INTERVAL,
    expires_in: made.expiresIn,
  });
}

/** POST /api/door/pair/poll { pair_code }: pending, expired, or approved with the castle and its owner. */
async function pairPoll(env, request) {
  if (!env.EDGE) return json({ error: 'Session store is not connected yet.' }, 503);
  if (!(await allow(env.DB, 'poll', clientIp(request)))) return slow();
  const body = await readBody(request, 2048);
  const res = await pollPair(env, String(body?.fields.pair_code || ''), body?.fields.saved === true);
  if (res?.status !== 'approved') return json({ status: res?.status || 'expired' });
  return json({ status: 'approved', castle: res.castle, title: res.title, door: castleDoorUrl(env, res.castle), owner: { id: res.person, name: res.personName || '' } });
}

/** POST /api/door/pair { code, name, title? }: the signed-in person takes the box and names its castle. */
async function pairCall(env, request, caller) {
  const db = env.DB;
  if (!(await allow(db, 'auth', clientIp(request)))) return slow();
  if (!caller.person) return json({ error: 'Sign in first.' }, 401);
  const body = await readBody(request, 2048);
  const done = await pairCastle(env, db, String(body?.fields.code || ''), caller.person, {
    name: String(body?.fields.name || '').slice(0, 64),
    title: String(body?.fields.title || '').slice(0, 200),
  });
  if (done.error === 'ended') return json({ error: 'That code has ended. Start again on the box.' }, 410);
  if (done.error) return json({ error: done.why || 'Pick another name.' }, done.error === 'taken' ? 409 : 400);
  return json({ ok: true, castle: done.castle, title: done.title, door: castleDoorUrl(env, done.castle) });
}

/**
 * POST /api/door/castle/delete { castle, confirm }: the castle's owner deletes it at
 * castle.dogs.red. `confirm` is the castle's name again, typed by the person. Only the
 * approved owner, signed in on the site's own page (never an app's token): everyone else is
 * refused (403). Its rows go from D1 in one batch (db.js) and the name is free at once. The
 * box and its files are not touched; it forgets its pairing itself (`castled unpair`).
 */
async function castleDeleteCall(env, request, caller) {
  const db = env.DB;
  if (!(await allow(db, 'auth', clientIp(request)))) return slow();
  if (!caller.person) return json({ error: 'Sign in first.' }, 401);
  if (caller.kind !== 'browser') return json({ error: 'browser session required' }, 403);
  const body = await readBody(request, 2048);
  if (!body?.json) return json({ error: 'bad body' }, 400);
  const name = typeof body.fields.castle === 'string' ? body.fields.castle : '';
  if (!validCastleName(name)) return json({ error: 'no such castle' }, 404);
  if (body.fields.confirm !== name) return json({ error: 'To delete this castle, send its name again as confirm.' }, 400);
  const done = await deleteCastle(env, db, name, caller.person.id);
  if (done.error === 'missing') return json({ error: 'no such castle' }, 404);
  if (done.error === 'forbidden') {
    await note(db, name, caller.person.id, 'castle.delete.refused');
    return json({ error: 'Only the owner of this castle can delete it.' }, 403);
  }
  if (done.error === 'fixed') return json({ error: 'This castle was linked by hand, so it cannot be deleted here.' }, 409);
  if (done.error) return json({ error: 'This castle changed while it was being deleted. Nothing was removed. Try again.' }, 409);
  // The box hears at its next call (its secret is no longer known here); a nudge makes that now.
  await nudgeBox(env, name);
  return json({ ok: true, castle: done.castle, removed: done.removed });
}

/**
 * GET /api/door/uplink (WebSocket), signed by a box like its other calls: the box's one
 * connection that castle.dogs.red/<castle>/... is carried over (accounts/edge/uplink.js).
 */
async function uplink(env, request) {
  if ((request.headers.get('Upgrade') || '').toLowerCase() !== 'websocket') return json({ error: 'a WebSocket only' }, 426);
  const castle = await boxCaller(env, request, '');
  if (!castle) return json({ error: 'not a box this site knows' }, 401);
  if (!(await allow(env.DB, 'box', castle))) return json({ error: 'slow down' }, 429);
  const row = await castleByName(env.DB, castle);
  if (!row) return json({ error: 'no such castle' }, 404);
  if (!env.EDGE) return json({ error: 'Session store is not connected yet.' }, 503);
  return env.EDGE.fetch(new Request(`https://edge.internal/_uplink/${castle}/connect`, { headers: { Upgrade: 'websocket', 'X-Edge-Internal': '1' } }));
}

// ---- The door's switchboard ----

function preflight(request) {
  const origin = request.headers.get('Origin') || '';
  if (!isAppOrigin(origin)) return new Response(null, { status: 403, headers: { 'Cache-Control': 'no-store' } });
  return new Response(null, { status: 204, headers: corsHeaders(origin) });
}

const APP_CALLS = new Set(['GET me', 'POST enter', 'POST signout', 'POST device/start', 'POST device/poll', 'GET reach', 'POST pair', 'GET tutorials', 'POST tutorials']);
/** How long the box gets to answer a reach check. */
const REACH_MS = 6000;

/**
 * GET /api/door/reach?castle=<name>: whether this site can reach that castle's box right now,
 * for an app whose box stopped answering (OutageView.svelte). That this answers at all says
 * castle.dogs.red is running; { box: false } says the box is off or cannot reach Cloudflare.
 * No sign-in: it tells no more than the castle's own address does.
 */
async function reach(env, request) {
  const name = new URL(request.url).searchParams.get('castle') || '';
  if (!(await allow(env.DB, 'page', clientIp(request)))) return json({ error: 'slow down' }, 429);
  const castle = await castleByName(env.DB, name);
  if (!castle) return json({ site: true, castle: false, box: false });
  if (!env.EDGE) return json({ site: true, castle: true, box: false, why: 'edge' });
  try {
    const res = await env.EDGE.fetch(new Request(`${siteOf(env)}/${castle.name}/api/v1/hello`), { signal: AbortSignal.timeout(REACH_MS) });
    const hello = res.ok ? await res.json().catch(() => null) : null;
    return json({ site: true, castle: true, box: hello?.name === 'castle', status: res.status });
  } catch (err) {
    return json({ site: true, castle: true, box: false, why: err?.name === 'TimeoutError' ? 'timeout' : 'unreachable' });
  }
}

export async function doorApi({ request, env, params }) {
  if (isLegacyHost(request)) return toCanonical(request, env);
  if (!env.DB) return json({ error: 'Castle accounts are not switched on here.' }, 503);
  const parts = Array.isArray(params?.path) ? params.path : [params?.path].filter(Boolean);
  const path = parts.join('/');
  const method = request.method;
  const route = `${method} ${path}`;
  const origin = request.headers.get('Origin') || '';
  const cors = APP_CALLS.has(route) ? corsHeaders(origin) : {};
  if (!['GET', 'HEAD', 'OPTIONS'].includes(method) || request.headers.has('Upgrade')) {
    // A box or a device's own protocol has no browser Origin and never a cookie. A browser's
    // write must come from castle.dogs.red's own page, or be an installed app's (no cookie).
    const native = !request.headers.has('Origin') && !request.headers.has('Cookie') && !request.headers.has('Sec-Fetch-Site') &&
      (parts[0] === 'box' || ['pair/start', 'pair/poll', 'uplink'].includes(path) || (APP_CALLS.has(route) && bearer(request)));
    if (!native && origin !== siteOf(env) && !(APP_CALLS.has(route) && isAppOrigin(origin) && !request.headers.has('Cookie'))) return refused();
  }
  const answer = (res, caller = null) => {
    for (const [k, v] of Object.entries(cors)) res.headers.set(k, v);
    if (caller?.rotatedCookie && route !== 'POST signout' && route !== 'POST sessions/revoke-all') {
      withCookies(res, [caller.rotatedCookie]);
    }
    return res;
  };
  try {
    if (method === 'OPTIONS') return preflight(request);
    if (parts[0] === 'box') return await boxCall(env, request, parts.slice(1).join('/'));
    if (route === 'POST session') return await session(env, request);
    if (route === 'POST device/start') return answer(await deviceStart(env, request));
    if (route === 'POST device/poll') return answer(await devicePoll(env, request));
    if (route === 'GET cover') return await cover(env, request);
    if (route === 'GET reach') return answer(await reach(env, request));
    if (route === 'POST pair/start') return await pairStart(env, request);
    if (route === 'POST pair/poll') return await pairPoll(env, request);
    if (route === 'GET uplink') return await uplink(env, request);
    const known = [
      'GET me',
      'GET tutorials',
      'POST tutorials',
      'POST enter',
      'POST signout',
      'GET status',
      'POST device/approve',
      'POST device/cancel',
      'POST claim',
      'POST pair',
      'POST castle/delete',
      'POST name',
      'POST sync',
      'POST join',
      'POST join-ticket',
      'POST ask',
      'POST sessions/revoke',
      'POST sessions/revoke-all',
      'POST tokens/revoke',
    ];
    if (!known.includes(route)) return json({ error: 'not found' }, 404);
    if (!env.EDGE) return answer(json({ error: 'Session store is not connected yet.' }, 503));
    const caller = await whoCalls(env, request, {
      rotateToken: route === 'POST enter',
    });
    if (caller.refused) return answer(refused());
    if (caller.kind === 'app' && !APP_CALLS.has(route)) return answer(json({ error: 'not with an app token' }, 403));
    if (route === 'GET me') return answer(await me(env, request, caller), caller);
    if (path === 'tutorials') return answer(await tutorials(env, request, caller), caller);
    if (route === 'POST enter') return answer(await enter(env, request, caller), caller);
    if (route === 'POST signout') return answer(await signOut(env, request, caller));
    if (route === 'GET status') return answer(await status(env, request, caller), caller);
    if (route === 'POST device/approve') return answer(await deviceAnswer(env, request, caller, true), caller);
    if (route === 'POST device/cancel') return answer(await deviceAnswer(env, request, caller, false), caller);
    if (route === 'POST claim') return answer(await claimCall(env, request, caller), caller);
    if (route === 'POST pair') return answer(await pairCall(env, request, caller), caller);
    if (route === 'POST castle/delete') return answer(await castleDeleteCall(env, request, caller), caller);
    if (route === 'POST name') return answer(await nameCall(env, request, caller), caller);
    if (route === 'POST sync') return answer(await syncCall(env, request, caller), caller);
    if (route === 'POST join') return answer(await joinCall(env, request, caller), caller);
    if (route === 'POST join-ticket') return answer(await joinTicketCall(env, request, caller), caller);
    if (route === 'POST ask') return answer(await askCall(env, request, caller), caller);
    if (route === 'POST sessions/revoke') return answer(await revokeSessionCall(env, request, caller), caller);
    if (route === 'POST sessions/revoke-all') return answer(await revokeAllSessionsCall(env, request, caller));
    if (route === 'POST tokens/revoke') return answer(await revokeTokenCall(env, request, caller), caller);
  } catch (err) {
    console.error('door', route, err?.message);
    await note(env.DB, null, null, 'error', `${route}: ${String(err?.message || err).slice(0, 200)}`).catch(() => {});
    return answer(json({ error: 'Castle could not finish that. Try again in a minute.' }, 500));
  }
  return json({ error: 'not found' }, 404);
}
