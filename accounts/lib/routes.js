// The pages of castle.dogs.red, one function per address. functions/ holds only the thin
// files Cloudflare Pages routes by name; everything they do is here so tests can run it.
//
//   c.dogs.red/<anything>       301 redirect to https://castle.dogs.red/<same path & query>
//   /                           static landing page (next() on castle.dogs.red)
//   /account                    Welcome to Castle (signed out) or 302 to /u/<handle>
//   /u/<username>[/<section>]   private user hub (exact same plain 404 for everyone else)
//   /sso-callback               trade Clerk session for Castle's own DO session
//   /link?code=                 an app or TV asks to sign in: Approve / Cancel
//   /claim?code=                the Owner links a castle to their account
//   /new                        create a castle: hardware (soon), host your own, use this machine
//   /pair?code=                 a box that set itself up becomes the signed-in person's castle
//   /<castle>                   approved member -> ticket redirect; else castle base page
//   /<castle>/invite?k=         invite page (only ?k= read; note + grant summary escaped)
//   /<castle>/<rest>            proxied through env.EDGE (VPC door) to the castle's box

import { allow } from './limits.js';
import { appTarget } from './apppath.js';
import { readPage } from './basepage.js';
import { serveShellFile, shellFile, uplinkShell } from './shell.js';
import { clerkConfig } from './clerk.js';
import {
  castleByName,
  castlesOf,
  enterCastle,
  joinTicket,
  inviteByKey,
  linkedCastle,
  membership,
  ownerHandleRedirect,
} from './door.js';
import {
  deviceByCode,
  hasDoorCookie,
  pairByCode,
  listPersonSessions,
  sessionState,
  tidyUserCode,
} from './sessions.js';
import {
  approvePage,
  castlePage,
  claimPage,
  entryPage,
  finishPage,
  hubPage,
  messagePage,
  namePage,
  newCastlePage,
  notFoundPage,
  pairPage,
  signInBlock,
  welcomePage,
} from './pages.js';
import {
  bearer,
  clientIp,
  isAllowedCastleName,
  isLegacyHost,
  localPath,
  onSite,
  redirect,
  toCanonical,
  validCastleName,
  validHandle,
  withCookies,
} from './util.js';

const TOO_MANY = 'Too many tries from here. Wait a few minutes and try again.';
const NOT_SET_UP = ['Not set up yet', 'Castle accounts are not switched on here.'];
const MAX_CODE = 128;
const HUB_SECTIONS = new Set(['', 'castles', 'devices', 'security']);

const slowDown = () => messagePage('Slow down', TOO_MANY, 429);
const notReady = () => messagePage('This castle is not ready', 'Its box has not been linked to Castle yet.', 503);
const accentOf = (doc) => (doc.published === true && doc.accent) || '';

function withSessionCookie(response, session) {
  return session?.rotatedCookie ? withCookies(response, [session.rotatedCookie]) : response;
}

function stateFor(member) {
  if (member?.status === 'pending') return 'pending';
  if (member?.status === 'denied') return 'denied';
  return 'none';
}

/**
 * For the page of someone waiting to be let in: a ticket their device shows itself to the
 * castle's box with, so the owner sees the device (and its code) beside the request. Null
 * for anyone else, and for the owner's own link.
 */
async function waitingDevice(env, request, castle, person, member) {
  if (!person || member?.status !== 'pending' || member.role === 'owner') return null;
  const ticket = await joinTicket(env, castle, person);
  return ticket ? { ticket, origin: new URL(request.url).origin } : null;
}

/** /<castle>/device-worker.js: signs an app page's calls. Never for a self-hosted castle. */
async function deviceWorker(env, request, castle) {
  const none = () => new Response('Not found', { status: 404, headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
  if (castle.reach === 'uplink' || !env?.ASSETS) return none();
  const built = await env.ASSETS.fetch(new Request(`${new URL(request.url).origin}/static/device-worker.js`));
  if (!built.ok) return none();
  return new Response(built.body, {
    headers: {
      'Content-Type': 'text/javascript; charset=utf-8',
      'Cache-Control': 'no-cache',
      'Service-Worker-Allowed': `/${castle.name}/`,
      'X-Content-Type-Options': 'nosniff',
    },
  });
}

async function castleOf(env, name) {
  if (!env?.DB || !isAllowedCastleName(name)) return null;
  return castleByName(env.DB, name);
}

/** If a visitor typed uppercase letters for a real castle (e.g. /DOGS), 301 to the lowercase path. */
async function lowercaseCastleRedirect(env, request, rawName) {
  const lower = String(rawName || '').toLowerCase();
  if (!rawName || rawName === lower) return null;
  const castle = await castleOf(env, lower);
  if (!castle) return null;
  const url = new URL(request.url);
  const rest = url.pathname.slice(1 + rawName.length);
  return redirect(`${url.origin}/${castle.name}${rest}${url.search}`, {}, 301);
}

async function castleContext(env, request, castle) {
  const db = env.DB;
  const session = env.EDGE ? await sessionState(env, db, request) : null;
  const person = session?.person || null;
  const member = person ? await membership(db, castle.name, person.id) : null;
  return { session, person, member, doc: await readPage(db, castle.name), clerk: clerkConfig(env) };
}

// ---- Middleware: canonical host redirect for c.dogs.red ----

export async function canonicalMiddleware({ request, env, next }) {
  if (isLegacyHost(request)) return toCanonical(request, env);
  return next();
}

// ---- / (static landing on castle.dogs.red; 301 on c.dogs.red) ----

export async function home({ request, env, next }) {
  if (isLegacyHost(request)) return toCanonical(request, env);
  return next();
}

// ---- /account ----

export async function account({ request, env }) {
  if (isLegacyHost(request) || !onSite(request, env)) return toCanonical(request, env);
  if (!env.DB || !env.EDGE) return messagePage(...NOT_SET_UP, 503);
  const db = env.DB;
  if (!(await allow(db, 'page', clientIp(request)))) return slowDown();
  const q = new URL(request.url).searchParams;
  const clerk = clerkConfig(env);
  const session = await sessionState(env, db, request);
  const person = session?.person || null;

  // ?out: the app's Sign out. The session here is already ended; Clerk's is ended on the page
  // too (the sign-in script signs out before it shows sign-in), so nothing signs back in.
  const out = q.has('out');
  if (!person || q.has('again') || out) {
    const here = person ? '/account?again' : '/account';
    return withSessionCookie(
      welcomePage({
        clerk,
        ctx: person || out ? { account: true } : {},
        here,
        provider: q.get('provider') || '',
      }),
      session,
    );
  }

  const defaultDest = person.handle ? `/u/${person.handle}` : '/account';
  const then = localPath(q.get('then') || '') || defaultDest;
  if (q.has('name') || !person.name) {
    return withSessionCookie(namePage({ then, name: person.name || '' }), session);
  }

  if (person.handle) {
    return withSessionCookie(redirect(`/u/${person.handle}`, {}, 302), session);
  }

  // Fallback for an account without a Clerk username handle yet.
  const castles = await castlesOf(db, person.id);
  const { sessions, tokens } = await listPersonSessions(env, person.id);
  return withSessionCookie(
    hubPage({ person, castles, sessions, tokens, currentSessionId: session.sessionId, clerk }),
    session,
  );
}

// ---- /u/<username> and /u/<username>/<section> (strictly private, zero enumeration) ----

export async function userHub({ request, env, params }) {
  if (isLegacyHost(request) || !onSite(request, env)) return toCanonical(request, env);
  if (!env.DB || !env.EDGE) return messagePage(...NOT_SET_UP, 503);
  const db = env.DB;
  if (!(await allow(db, 'page', clientIp(request)))) return slowDown();

  const rawHandle = String(params?.handle || '');
  if (!validHandle(rawHandle) || rawHandle !== rawHandle.toLowerCase()) return notFoundPage();

  const rawSection = params?.section;
  let section = '';
  if (Array.isArray(rawSection)) {
    if (rawSection.length > 1) return notFoundPage();
    section = String(rawSection[0] || '');
  } else if (typeof rawSection === 'string') {
    section = rawSection;
  }
  if (!HUB_SECTIONS.has(section)) return notFoundPage();

  const session = await sessionState(env, db, request);
  if (!session?.person) return notFoundPage();

  const person = session.person;
  if (person.handle !== rawHandle) {
    // Only the signed-in owner of a 30-day old handle gets the 301 redirect.
    if (person.handle && (await ownerHandleRedirect(db, rawHandle, person.id))) {
      const dest = `/u/${person.handle}${section ? `/${section}` : ''}`;
      return withSessionCookie(redirect(dest, {}, 301), session);
    }
    return notFoundPage();
  }

  const castles = await castlesOf(db, person.id);
  const { sessions, tokens } = await listPersonSessions(env, person.id);
  return withSessionCookie(
    hubPage({
      person,
      castles,
      sessions,
      tokens,
      currentSessionId: session.sessionId,
      clerk: clerkConfig(env),
      section,
    }),
    session,
  );
}

// ---- /sso-callback ----

export function signInContext(q) {
  const ctx = {};
  const castle = q.get('castle') || '';
  if (validCastleName(castle)) ctx.castle = castle;
  const invite = q.get('k') || '';
  if (ctx.castle && invite && invite.length <= MAX_CODE) ctx.invite = invite;
  const device = tidyUserCode(q.get('d'));
  if (device) ctx.device = device;
  const pair = tidyUserCode(q.get('p'));
  if (pair) ctx.pair = pair;
  const claim = q.get('claim') || '';
  if (claim && claim.length <= MAX_CODE) ctx.claim = claim;
  const to = localPath(q.get('to') || '');
  if (to) ctx.to = to;
  if (q.get('account') === '1') ctx.account = true;
  return ctx;
}

export function startedFrom(ctx) {
  if (ctx.device) return `/link?code=${ctx.device}`;
  if (ctx.pair) return `/pair?code=${ctx.pair}`;
  if (ctx.claim) return `/claim?code=${encodeURIComponent(ctx.claim)}`;
  if (ctx.castle && ctx.invite) return `/${ctx.castle}/invite?k=${encodeURIComponent(ctx.invite)}`;
  if (ctx.to) return ctx.to;
  if (ctx.castle) return `/${ctx.castle}`;
  return ctx.account ? '/account?again' : '/account';
}

export async function ssoCallback({ request, env }) {
  if (isLegacyHost(request) || !onSite(request, env)) return toCanonical(request, env);
  const ctx = signInContext(new URL(request.url).searchParams);
  return finishPage({ clerk: clerkConfig(env), ctx, back: startedFrom(ctx) });
}

// ---- /link?code= : an app or TV asks to sign in ----

export async function link({ request, env }) {
  if (isLegacyHost(request) || !onSite(request, env)) return toCanonical(request, env);
  if (!env.DB || !env.EDGE) return messagePage(...NOT_SET_UP, 503);
  const db = env.DB;
  if (!(await allow(db, 'page', clientIp(request)))) return slowDown();
  const q = new URL(request.url).searchParams;
  const device = await deviceByCode(env, q.get('code'));
  if (!device) return messagePage('This sign-in has ended', 'It was used, cancelled, or waited more than ten minutes. Start again on the device.', 410);
  if (device.approved) return messagePage('Already signed in', `Castle on ${device.name} is signed in. You can close this page.`, 200);
  const session = await sessionState(env, db, request);
  if (session?.person) return withSessionCookie(approvePage({ person: session.person, device }), session);
  const here = `/link?code=${device.code}`;
  return welcomePage({
    clerk: clerkConfig(env),
    ctx: { device: device.code },
    here,
    provider: q.get('provider') || '',
    subtitle: `to sign in on ${device.name}`,
  });
}

// ---- /claim?code= : the Owner links a castle to their account ----

export async function claim({ request, env }) {
  if (isLegacyHost(request) || !onSite(request, env)) return toCanonical(request, env);
  if (!env.DB || !env.EDGE) return messagePage(...NOT_SET_UP, 503);
  const db = env.DB;
  if (!(await allow(db, 'page', clientIp(request)))) return slowDown();
  const code = new URL(request.url).searchParams.get('code') || '';
  const castle = code.length <= MAX_CODE ? await linkedCastle(env, db, code) : null;
  if (!castle) return messagePage('This link has ended', 'It was used, or waited more than ten minutes. Make a new one in the Castle app at home.', 410);
  const session = await sessionState(env, db, request);
  if (session?.person) return withSessionCookie(claimPage({ person: session.person, castle, code }), session);
  const here = `/claim?code=${encodeURIComponent(code)}`;
  return welcomePage({
    clerk: clerkConfig(env),
    ctx: { claim: code },
    here,
    subtitle: `to link ${castle.title || castle.name} to your account`,
  });
}

// ---- /new : the ways to a castle of one's own ----

export async function newCastle({ request, env }) {
  if (isLegacyHost(request) || !onSite(request, env)) return toCanonical(request, env);
  if (!env.DB || !env.EDGE) return messagePage(...NOT_SET_UP, 503);
  if (!(await allow(env.DB, 'page', clientIp(request)))) return slowDown();
  const session = await sessionState(env, env.DB, request);
  if (!session?.person) return redirect('/account', {}, 302);
  return withSessionCookie(newCastlePage({ person: session.person }), session);
}

// ---- /pair?code= : a box that set itself up, named by the person who approves it ----

export async function pair({ request, env }) {
  if (isLegacyHost(request) || !onSite(request, env)) return toCanonical(request, env);
  if (!env.DB || !env.EDGE) return messagePage(...NOT_SET_UP, 503);
  const db = env.DB;
  if (!(await allow(db, 'page', clientIp(request)))) return slowDown();
  const waiting = await pairByCode(env, new URL(request.url).searchParams.get('code'));
  if (!waiting) return messagePage('This code has ended', 'It was used, or waited more than half an hour. Start again on the machine.', 410);
  if (waiting.approved) return messagePage('Already done', 'That machine is a castle now. You can close this page.', 200);
  const session = await sessionState(env, db, request);
  if (session?.person) return withSessionCookie(pairPage({ person: session.person, waiting }), session);
  return welcomePage({
    clerk: clerkConfig(env),
    ctx: { pair: waiting.code },
    here: `/pair?code=${waiting.code}`,
    subtitle: 'to make your castle',
  });
}

// ---- /<castle> (and /<castle>/ when carrying __Secure-castle) ----

export async function castleHome({ request, env, params, next }) {
  if (isLegacyHost(request)) return toCanonical(request, env);
  const rawName = String(params?.name || '');
  const lowerRedir = await lowercaseCastleRedirect(env, request, rawName);
  if (lowerRedir) return lowerRedir;
  const castle = await castleOf(env, rawName);
  if (!castle) return next();
  if (!onSite(request, env)) return toCanonical(request, env);
  const url = new URL(request.url);
  // Legacy /<castle>?join=<key> redirects to /<castle>/invite?k=<key>, ignoring other params.
  const join = url.searchParams.get('join');
  if (join) return redirect(`/${castle.name}/invite?k=${encodeURIComponent(join)}`, {}, 301);
  // An already-entered browser hitting /<castle>/ with its door cookie goes straight to the box.
  if (url.pathname === `/${castle.name}/` && hasDoorCookie(request) && env.EDGE) {
    // A self-hosted box never sends the page itself: castle.dogs.red's own build does (shell.js).
    if (castle.reach === 'uplink') return uplinkShell(env, request, castle);
    return env.EDGE.fetch(request);
  }
  const db = env.DB;
  if (!(await allow(db, 'page', clientIp(request)))) return slowDown();
  const { session, person, member, doc, clerk } = await castleContext(env, request, castle);
  if (!person) {
    const signIn = signInBlock({
      clerk,
      ctx: { castle: castle.name },
      here: `/${castle.name}`,
      title: 'Welcome to Castle',
      subtitle: `to open ${castle.title || castle.name}`,
      accent: accentOf(doc),
    });
    return castlePage({ castle, page: doc, state: 'signin', signIn });
  }
  if (member?.status === 'approved') {
    const entered = await enterCastle(env, castle, person, '', member.role);
    return withSessionCookie(entered || notReady(), session);
  }
  return withSessionCookie(
    castlePage({
      castle,
      page: doc,
      state: stateFor(member),
      person,
      role: member?.role,
      join: await waitingDevice(env, request, castle, person, member),
    }),
    session,
  );
}

// ---- /<castle>/invite?k= ----

export async function castleInvite({ request, env, params, next }) {
  if (isLegacyHost(request)) return toCanonical(request, env);
  const rawName = String(params?.name || '');
  const lowerRedir = await lowercaseCastleRedirect(env, request, rawName);
  if (lowerRedir) return lowerRedir;
  const castle = await castleOf(env, rawName);
  if (!castle) return next();
  if (!onSite(request, env)) return toCanonical(request, env);
  const db = env.DB;
  if (!(await allow(db, 'page', clientIp(request)))) return slowDown();
  // Only ?k=<key> is ever read; all other query parameters are ignored.
  const key = new URL(request.url).searchParams.get('k') || '';
  const { session, person, member, doc, clerk } = await castleContext(env, request, castle);
  const invite = await inviteByKey(db, castle.name, key, person?.id || null);
  const inviteInfo = invite ? { note: invite.note, summary: invite.summary } : null;

  if (person) {
    if (member?.status === 'approved') {
      const entered = await enterCastle(env, castle, person, '', member.role);
      return withSessionCookie(entered || notReady(), session);
    }
    if (member?.status === 'pending') {
      const join = await waitingDevice(env, request, castle, person, member);
      return withSessionCookie(castlePage({ castle, page: doc, state: 'pending', person, role: member.role, join }), session);
    }
    const again = member?.status === 'denied' && invite && invite.created > (member.decided || 0);
    if (invite?.live && (!member || again)) {
      return withSessionCookie(
        castlePage({ castle, page: doc, state: 'join', person, invite: key, inviteInfo }),
        session,
      );
    }
    if (member?.status === 'denied') {
      return withSessionCookie(castlePage({ castle, page: doc, state: 'denied', person }), session);
    }
    return withSessionCookie(castlePage({ castle, page: doc, state: 'ended', person }), session);
  }

  const here = `/${castle.name}/invite?k=${encodeURIComponent(key)}`;
  if (!invite?.live) {
    // A used invite: the person it let in may be the one opening it, on another device or
    // from the email they kept. Signing in brings them back here, and so into the castle.
    const back = signInBlock({
      clerk,
      ctx: { castle: castle.name, invite: key },
      here,
      title: 'Welcome back',
      subtitle: `to open ${castle.title || castle.name}`,
      accent: accentOf(doc),
    });
    return castlePage({ castle, page: doc, state: 'ended', signIn: clerk ? back : null });
  }
  const signIn = signInBlock({
    clerk,
    ctx: { castle: castle.name, invite: key },
    here,
    title: 'Welcome to Castle',
    subtitle: 'Create your account or sign in to join',
    accent: accentOf(doc),
  });
  return castlePage({ castle, page: doc, state: 'invite', signIn, inviteInfo });
}

// ---- /<castle>/apps/<app>/... (direct link entry without door cookie) ----

export async function castleApp({ request, env, params, next }) {
  if (isLegacyHost(request)) return toCanonical(request, env);
  const rawName = String(params?.name || '');
  const lowerRedir = await lowercaseCastleRedirect(env, request, rawName);
  if (lowerRedir) return lowerRedir;
  const castle = await castleOf(env, rawName);
  if (!castle) return next();
  if (!onSite(request, env)) return toCanonical(request, env);
  // A self-hosted box's apps would run on castle.dogs.red: not until each box has its own address.
  if (castle.reach === 'uplink') return messagePage('Not here yet', 'Apps open on castles Castle hosts, for now.', 404);
  // The Castle app's calls, non-GETs, WebSockets, and a signed-in browser's calls pass straight
  // to the door. A browser's are signed by the castle's worker (device-worker.js): one that
  // carries the door cookie but no signature would only be refused there (the worker is not
  // in this browser yet, or was cleared), so it goes through /enter again, which starts it.
  const isWs = (request.headers.get('Upgrade') || '').toLowerCase() === 'websocket';
  const signedBrowser = hasDoorCookie(request) && request.headers.has('Castle-Proof');
  if (signedBrowser || bearer(request) || isWs || (request.method !== 'GET' && request.method !== 'HEAD')) {
    if (!env.EDGE) return notReady();
    return env.EDGE.fetch(request);
  }
  const db = env.DB;
  if (!(await allow(db, 'page', clientIp(request)))) return slowDown();
  const url = new URL(request.url);
  const target = appTarget(url.pathname, url.search);
  if (!target || target.castle !== castle.name) return redirect(`/${castle.name}`, {}, 302);
  const { session, person, member, doc, clerk } = await castleContext(env, request, castle);
  if (!person) {
    const here = `${url.pathname}${url.search}`;
    const signIn = signInBlock({
      clerk,
      ctx: { castle: castle.name, to: here },
      here,
      title: 'Welcome to Castle',
      subtitle: `to open ${castle.title || castle.name}`,
      accent: accentOf(doc),
    });
    return castlePage({ castle, page: doc, state: 'signin', signIn, forceSignIn: true });
  }
  if (member?.status === 'approved') {
    const entered = await enterCastle(env, castle, person, target.next, member.role);
    return withSessionCookie(entered || notReady(), session);
  }
  const join = await waitingDevice(env, request, castle, person, member);
  return withSessionCookie(castlePage({ castle, page: doc, state: stateFor(member), person, role: member?.role, join }), session);
}

// ---- /<castle>/<rest> : catch-all door proxy via env.EDGE ----

export async function castleDoorProxy({ request, env, params, next }) {
  if (isLegacyHost(request)) return toCanonical(request, env);
  const rawName = String(params?.name || '');
  const lowerRedir = await lowercaseCastleRedirect(env, request, rawName);
  if (lowerRedir) return lowerRedir;
  const castle = await castleOf(env, rawName);
  if (!castle) return next();
  if (!onSite(request, env)) return toCanonical(request, env);

  const parts = params?.segment !== undefined
    ? [String(params.segment), ...(Array.isArray(params?.rest) ? params.rest : [params?.rest].filter(Boolean))]
    : (Array.isArray(params?.path) ? params.path : [params?.path].filter(Boolean));
  if (parts.length === 0) return castleHome({ request, env, params, next });
  if (parts.length === 1 && parts[0] === 'invite' && request.method === 'GET') {
    return castleInvite({ request, env, params, next });
  }
  if (parts[0] === 'apps') {
    return castleApp({ request, env, params, next });
  }
  // The page where this device signs in at the castle's own door, and the worker that signs
  // an app page's calls: castle.dogs.red's own, for every castle, never a box's.
  if (parts.length === 1 && request.method === 'GET') {
    const url = new URL(request.url);
    // `legacy=1`: the entry page found a box from before device approval, and hands the
    // browser to that box's own /enter (a box that approves devices refuses it there).
    if (parts[0] === 'enter' && !url.searchParams.has('legacy')) return entryPage({ castle, origin: url.origin, owner: url.searchParams.get('o') === '1', worker: castle.reach !== 'uplink', migrate: hasDoorCookie(request) });
    if (parts[0] === 'device-worker.js') return deviceWorker(env, request, castle);
  }
  if (castle.reach === 'uplink' && (request.method === 'GET' || request.method === 'HEAD')) {
    const file = shellFile(parts);
    if (file) return serveShellFile(env, request, file);
  }
  if (!env.EDGE) return notReady();
  return env.EDGE.fetch(request);
}
