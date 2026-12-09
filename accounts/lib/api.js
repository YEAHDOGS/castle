// c.dogs.red/api/door/*: the JSON calls behind the pages, the Castle apps' calls, and the calls
// a castle's box makes (signed with its secret).
//
// Who may call what:
// - The site's own pages use the __Host-door cookie, and only from the site itself: a cookie
//   call must carry the site's Origin (a GET may leave it out, but not come from another site).
// - The Castle apps use `Authorization: Bearer <app token>` with CORS for their own origins
//   (Tauri, a box on a tailnet), never with credentials: a cookie is never read on such a call.
// - A box signs each call over its name, the time, the method, the path and the body (box.js).

import { allow } from './limits.js';
import { appTarget } from './apppath.js';
import { boxCaller, mintTicket } from './box.js';
import { checkPage, coverOf, readPage, readPageForBox, savePage } from './basepage.js';
import { clerkConfig, clerkPerson, verifySessionToken } from './clerk.js';
import {
  DEVICE_INTERVAL,
  DEVICE_SECONDS,
  LINK_SECONDS,
  approveDevice,
  askToJoin,
  cancelDevice,
  castleByName,
  castlesOf,
  claimCastle,
  createInvite,
  decide,
  endSession,
  listInvites,
  listRequests,
  liveInvite,
  makeLink,
  membership,
  note,
  personFor,
  pollDevice,
  revokeInvite,
  revokeToken,
  sessionPerson,
  setName,
  startDevice,
  startSession,
  tidyUserCode,
  tokenPerson,
  updateCastle,
  useInvite,
} from './door.js';
import { messagePage, namePage } from './pages.js';
import { bearer, clientIp, corsHeaders, isAppOrigin, json, localPath, now, readBody, redirect, sameOrigin, siteOf, validName, withCookies } from './util.js';

const MAX_BOX_BODY = 4096;
/** A base page with its picture: 300 KB as base64, the text, and room for the JSON around it. */
const MAX_PAGE_BODY = 512 * 1024;
const MAX_CODE = 128;
const TOO_MANY = 'Too many tries from here. Wait a few minutes and try again.';

const refused = () => json({ error: 'refused: this call must come from c.dogs.red itself' }, 403);
const slow = () => json({ error: TOO_MANY }, 429);

/** Whether a body came from a form (the pages' own buttons) rather than a script. */
const fromForm = (request) => (request.headers.get('Content-Type') || '').includes('application/x-www-form-urlencoded');

/**
 * Who is calling: an app (by its token) or the site's own page (by its cookie).
 * @returns {Promise<{refused: true} | {kind: 'app' | 'browser', person: object | null}>}
 */
export async function whoCalls(env, request) {
  const db = env.DB;
  const origin = request.headers.get('Origin');
  if (bearer(request)) {
    if (origin && origin !== siteOf(env) && !isAppOrigin(origin)) return { refused: true };
    return { kind: 'app', person: await tokenPerson(db, request) };
  }
  // A call from an app's origin without a token is nobody: its cookies are never read.
  if (!sameOrigin(request, env)) return { refused: true };
  return { kind: 'browser', person: await sessionPerson(db, request) };
}

// ---- Signing in (the site's pages) ----

/**
 * Where a person goes once signed in, from what the sign-in page was doing. Anything that is
 * not a well-formed address on this site is dropped.
 */
export async function nextAfterSignIn(db, person, fields, { askName = false } = {}) {
  let next = '/';
  const castle = validName(fields.castle) ? await castleByName(db, fields.castle) : null;
  const device = tidyUserCode(fields.device);
  const claimCode = typeof fields.claim === 'string' && fields.claim.length <= MAX_CODE ? fields.claim : '';
  const invite = typeof fields.invite === 'string' && fields.invite.length <= MAX_CODE ? fields.invite : '';
  const to = localPath(typeof fields.to === 'string' ? fields.to : '');
  if (device) next = `/link?code=${device}`;
  else if (claimCode) next = `/claim?code=${encodeURIComponent(claimCode)}`;
  else if (castle && invite) {
    const live = await liveInvite(db, castle.name, invite);
    if (live) await useInvite(db, live, castle.name, person.id);
    // The invite's own address shows how it went: waiting, in, or ended.
    next = `/${castle.name}/invite?k=${encodeURIComponent(invite)}`;
  } else if (to && castle && isCastlePath(to, castle.name)) next = to;
  else if (castle) next = `/${castle.name}`;
  else if (fields.account === true) next = '/?account';
  if (!person.name || askName) next = `/?name&then=${encodeURIComponent(next)}`;
  return next;
}

/** `/<castle>` or one of its app addresses. */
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
  if (!sameOrigin(request, env)) return refused();
  if (!(await allow(db, 'auth', clientIp(request)))) return slow();
  const body = await readBody(request);
  if (!body?.json) return json({ error: 'bad body' }, 400);
  const checked = await verifySessionToken(env, bearer(request), { config: clerk });
  if (!checked.ok) return json({ error: `Castle could not check this sign-in: ${checked.why}. Try again.` }, 401);
  const seen = await clerkPerson(clerk, checked.subject);
  const person = await personFor(db, checked.subject, seen);
  if (!person) return json({ error: 'Castle could not reach the sign-in service. Try again in a minute.' }, 503);
  // One session per browser: the one it had (if any) ends, and the new cookie replaces it.
  await endSession(db, request);
  const started = await startSession(db, person.id);
  if (person.fresh) await note(db, null, person.id, 'person.made');
  // Someone new who is known only by a username is asked once what to call them (prefilled).
  const next = await nextAfterSignIn(db, person, body.fields, { askName: person.fresh && seen?.nameFrom !== 'name' });
  return withCookies(json({ ok: true, next }), [started]);
}

// ---- The account: who am I, sign out ----

async function me(env, request, caller) {
  if (!(await allow(env.DB, 'app', clientIp(request)))) return slow();
  if (!caller.person) return json({ error: 'signed out' }, 401);
  const castles = await castlesOf(env.DB, caller.person.id);
  return json({ person: { id: caller.person.id, name: caller.person.name }, castles: castles.map(({ name, title, status, role }) => ({ name, title, status, role })) });
}

async function signOut(env, request, caller) {
  const db = env.DB;
  if (caller.kind === 'app') {
    if (caller.person) await revokeToken(db, caller.person.id, caller.person.token);
    return json({ ok: true });
  }
  const cleared = await endSession(db, request);
  return withCookies(fromForm(request) ? redirect('/', {}, 303) : json({ ok: true }), [cleared]);
}

/** An app opens a castle: an app ticket for the door's POST /api/v1/enter. */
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
  const ticket = castle.door ? await mintTicket(env, { castle: castle.name, person: caller.person.id, name: caller.person.name || '', app: true }) : null;
  if (!ticket) return json({ error: 'this castle is not ready: its box has not been linked to Castle yet' }, 503);
  return json({ door: castle.door, ticket });
}

async function status(env, request, caller) {
  if (!(await allow(env.DB, 'status', clientIp(request)))) return json({ error: 'slow down' }, 429);
  if (!caller.person) return json({ status: 'signed-out' });
  const castle = new URL(request.url).searchParams.get('castle') || '';
  const row = validName(castle) ? await membership(env.DB, castle, caller.person.id) : null;
  return json({ status: row?.status || 'none' });
}

// ---- Apps and TVs signing in (the device flow) ----

async function deviceStart(env, request) {
  const db = env.DB;
  if (!(await allow(db, 'device', clientIp(request)))) return slow();
  const body = await readBody(request, 2048);
  if (!body) return json({ error: 'bad body' }, 400);
  const made = await startDevice(db, body.fields.name);
  if (!made) return json({ error: 'try again' }, 503);
  return json({ device_code: made.deviceCode, user_code: made.userCode, url: `${siteOf(env)}/link?code=${made.userCode}`, interval: DEVICE_INTERVAL, expires_in: DEVICE_SECONDS });
}

async function devicePoll(env, request) {
  const db = env.DB;
  if (!(await allow(db, 'poll', clientIp(request)))) return slow();
  const body = await readBody(request, 2048);
  if (!body) return json({ error: 'bad body' }, 400);
  return json(await pollDevice(db, body.fields.device_code));
}

async function deviceAnswer(env, request, caller, approve) {
  const db = env.DB;
  if (!(await allow(db, 'auth', clientIp(request)))) return slow();
  if (!caller.person) return json({ error: 'Sign in first.' }, 401);
  const body = await readBody(request, 2048);
  const code = body ? body.fields.user_code : '';
  if (approve) {
    return (await approveDevice(db, code, caller.person.id)) ? json({ ok: true }) : json({ error: 'This sign-in has ended. Start again on the device.' }, 410);
  }
  await cancelDevice(db, code);
  return json({ ok: true });
}

// ---- The site's own forms and calls ----

async function claimCall(env, request, caller) {
  const db = env.DB;
  if (!(await allow(db, 'auth', clientIp(request)))) return slow();
  if (!caller.person) return json({ error: 'Sign in first.' }, 401);
  const body = await readBody(request, 2048);
  const done = await claimCastle(db, String(body?.fields.code || '').slice(0, MAX_CODE + 1), caller.person.id);
  if (done.error === 'taken') return json({ error: 'This castle is already linked to another account.' }, 409);
  if (done.error) return json({ error: 'This link has ended. Make a new one in the Castle app at home.' }, 410);
  return json({ ok: true, castle: done.castle });
}

async function nameCall(env, request, caller) {
  if (!caller.person) return redirect('/', {}, 303);
  const body = await readBody(request, 2048);
  const then = localPath(String(body?.fields.then || '')) || '/';
  const name = await setName(env.DB, caller.person.id, body?.fields.name);
  if (!name) return namePage({ then, name: String(body?.fields.name || '').slice(0, 60), wrong: true });
  return redirect(then, {}, 303);
}

/** Someone signed in takes an invite with one tap. */
async function joinCall(env, request, caller) {
  const db = env.DB;
  if (!(await allow(db, 'auth', clientIp(request)))) return messagePage('Slow down', TOO_MANY, 429);
  const body = await readBody(request, 2048);
  const castle = body ? await castleByName(db, String(body.fields.castle || '')) : null;
  if (!castle) return redirect('/', {}, 303);
  const key = String(body.fields.k || '').slice(0, MAX_CODE + 1);
  const back = `/${castle.name}/invite?k=${encodeURIComponent(key)}`;
  if (!caller.person) return redirect(back, {}, 303);
  const invite = await liveInvite(db, castle.name, key);
  if (invite) await useInvite(db, invite, castle.name, caller.person.id);
  return redirect(back, {}, 303);
}

/** Asks to join a castle whose own page offers it. */
async function askCall(env, request, caller) {
  const db = env.DB;
  if (!(await allow(db, 'auth', clientIp(request)))) return messagePage('Slow down', TOO_MANY, 429);
  const body = await readBody(request, 2048);
  const castle = body ? await castleByName(db, String(body.fields.castle || '')) : null;
  if (!castle) return redirect('/', {}, 303);
  if (caller.person) {
    const doc = await readPage(db, castle.name);
    if (doc.published === true && doc.showAskToJoin === true) await askToJoin(db, castle.name, caller.person.id);
  }
  return redirect(`/${castle.name}`, {}, 303);
}

async function revokeTokenCall(env, request, caller) {
  if (!caller.person) return fromForm(request) ? redirect('/', {}, 303) : json({ error: 'signed out' }, 401);
  const body = await readBody(request, 2048);
  const done = await revokeToken(env.DB, caller.person.id, String(body?.fields.id || ''));
  if (fromForm(request)) return redirect('/?account', {}, 303);
  return done ? json({ ok: true }) : json({ error: 'no such app' }, 404);
}

/** A published base page's picture. */
async function cover(env, request) {
  if (!(await allow(env.DB, 'status', clientIp(request)))) return new Response(null, { status: 429 });
  const castle = new URL(request.url).searchParams.get('castle') || '';
  const found = validName(castle) ? await coverOf(env.DB, castle) : null;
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

// ---- The calls a castle's box makes ----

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
    const done = await updateCastle(db, castle, { title: fields.title ?? null, door: fields.door ?? null });
    return done.error ? json({ error: done.error }, 400) : json({ ok: true, castle: done.castle });
  }
  const row = await castleByName(db, castle);
  if (!row) return json({ error: 'this castle is not set up at c.dogs.red yet: the box sends its shown name and door first (POST box/castle)' }, 409);
  const site = siteOf(env);
  if (route === 'GET requests') return json({ requests: await listRequests(db, castle) });
  if (route === 'POST decide') {
    const done = await decide(db, castle, fields.person, fields.approve === true);
    return done ? json({ ok: true }) : json({ error: 'no such request' }, 404);
  }
  if (route === 'GET invites') return json({ invites: await listInvites(db, castle) });
  if (route === 'POST invites') {
    const invite = await createInvite(db, castle, { expiresIn: fields.expiresIn ?? null, maxUses: fields.maxUses ?? null, label: fields.label ?? null });
    if (!invite) return json({ error: 'an invite lasts 1 minute to 31 days, or forever, is used 1 to 1000 times, or without a cap, and its label is at most 60 characters' }, 400);
    return json({ invite, url: `${site}/${castle}/invite?k=${invite.key}` });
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
    const code = await makeLink(db, castle);
    return json({ code, url: `${site}/claim?code=${code}`, expires_in: LINK_SECONDS });
  }
  return json({ error: 'no such call' }, 404);
}

// ---- The door's switchboard ----

/** Answers an app's preflight: its own origin, bearer only, no credentials. */
function preflight(request) {
  const origin = request.headers.get('Origin') || '';
  if (!isAppOrigin(origin)) return new Response(null, { status: 403, headers: { 'Cache-Control': 'no-store' } });
  return new Response(null, { status: 204, headers: corsHeaders(origin) });
}

/** The calls an app (or anyone, for the device flow) may make from another origin. */
const APP_CALLS = new Set(['GET me', 'POST enter', 'POST signout', 'POST device/start', 'POST device/poll']);

export async function doorApi({ request, env, params }) {
  if (!env.DB) return json({ error: 'Castle accounts are not switched on here.' }, 503);
  const parts = Array.isArray(params?.path) ? params.path : [params?.path].filter(Boolean);
  const path = parts.join('/');
  const method = request.method;
  const route = `${method} ${path}`;
  const origin = request.headers.get('Origin') || '';
  const cors = APP_CALLS.has(route) ? corsHeaders(origin) : {};
  const answer = (res) => {
    for (const [k, v] of Object.entries(cors)) res.headers.set(k, v);
    return res;
  };
  try {
    if (method === 'OPTIONS') return preflight(request);
    if (parts[0] === 'box') return await boxCall(env, request, parts.slice(1).join('/'));
    if (route === 'POST session') return await session(env, request);
    if (route === 'POST device/start') return answer(await deviceStart(env, request));
    if (route === 'POST device/poll') return answer(await devicePoll(env, request));
    if (route === 'GET cover') return await cover(env, request);
    const known = ['GET me', 'POST enter', 'POST signout', 'GET status', 'POST device/approve', 'POST device/cancel', 'POST claim', 'POST name', 'POST join', 'POST ask', 'POST tokens/revoke'];
    if (!known.includes(route)) return json({ error: 'not found' }, 404);
    const caller = await whoCalls(env, request);
    if (caller.refused) return answer(refused());
    // Only the app calls take a token; the rest are the site's own pages.
    if (caller.kind === 'app' && !APP_CALLS.has(route)) return answer(json({ error: 'not with an app token' }, 403));
    if (route === 'GET me') return answer(await me(env, request, caller));
    if (route === 'POST enter') return answer(await enter(env, request, caller));
    if (route === 'POST signout') return answer(await signOut(env, request, caller));
    if (route === 'GET status') return await status(env, request, caller);
    if (route === 'POST device/approve') return await deviceAnswer(env, request, caller, true);
    if (route === 'POST device/cancel') return await deviceAnswer(env, request, caller, false);
    if (route === 'POST claim') return await claimCall(env, request, caller);
    if (route === 'POST name') return await nameCall(env, request, caller);
    if (route === 'POST join') return await joinCall(env, request, caller);
    if (route === 'POST ask') return await askCall(env, request, caller);
    if (route === 'POST tokens/revoke') return await revokeTokenCall(env, request, caller);
  } catch (err) {
    console.error('door', route, err?.message);
    await note(env.DB, null, null, 'error', `${route}: ${String(err?.message || err).slice(0, 200)}`).catch(() => {});
    return answer(json({ error: 'Castle could not finish that. Try again in a minute.' }, 500));
  }
  return json({ error: 'not found' }, 404);
}

