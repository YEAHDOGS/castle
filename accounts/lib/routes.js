// The pages of c.dogs.red, one function per address. functions/ holds only the thin files
// Cloudflare Pages routes by name; everything they do is here, so tests can run it.
//
//   /                          Welcome to Castle, or your castles and account
//   /sso-callback              Clerk is done: trade its session for Castle's own, go on
//   /link?code=                an app or TV asks to sign in: Approve / Cancel
//   /claim?code=               the Owner links a castle to their account
//   /<castle>                  straight in when approved, else the castle's base page
//   /<castle>/invite?k=        an invite
//   /<castle>/apps/<app>/...   a program on the box, through its door
//
// castle.dogs.red/<castle>... moves to c.dogs.red with the same path and query (301). The
// landing page (castle.dogs.red/), its files and /demo/ are never touched: an address that is
// not one of these falls through to the static site.

import { allow } from './limits.js';
import { appTarget } from './apppath.js';
import { readPage } from './basepage.js';
import { clerkConfig } from './clerk.js';
import { ROUTE_NAMES, castleByName, castlesOf, deviceByCode, enterCastle, inviteByKey, linkedCastle, listTokens, membership, sessionPerson, tidyUserCode } from './door.js';
import { approvePage, castlePage, claimPage, finishPage, homePage, messagePage, namePage, signInBlock, welcomePage } from './pages.js';
import { clientIp, localPath, onSite, redirect, siteOf, validName } from './util.js';

const TOO_MANY = 'Too many tries from here. Wait a few minutes and try again.';
const NOT_SET_UP = ['Not set up yet', 'Castle accounts are not switched on here.'];
const MAX_CODE = 128;

/** The same address on the sign-in site, for any other host (castle.dogs.red, a preview). */
const toSite = (request, env) => {
  const url = new URL(request.url);
  return redirect(`${siteOf(env)}${url.pathname}${url.search}`, {}, 301);
};

const slowDown = () => messagePage('Slow down', TOO_MANY, 429);

/** The castle an address names, or null for anything that is not one (the static site's). */
async function castleOf(env, name) {
  if (!env.DB || !validName(name) || ROUTE_NAMES.includes(name)) return null;
  return castleByName(env.DB, name);
}

/** Everything a castle's address needs once it is known to be one. */
async function castleContext(env, request, castle) {
  const db = env.DB;
  const person = await sessionPerson(db, request);
  const member = person ? await membership(db, castle.name, person.id) : null;
  return { person, member, doc: await readPage(db, castle.name), clerk: clerkConfig(env) };
}

/** What a castle that cannot be entered right now says (no door address or no secret yet). */
const notReady = () => messagePage('This castle is not ready', 'Its box has not been linked to Castle yet.', 503);

/** The castle's own colour, when its page is published with one. */
const accentOf = (doc) => (doc.published === true && doc.accent) || '';

/** The base page for someone signed in who is not let in (or not yet). */
function stateFor(member) {
  if (member?.status === 'pending') return 'pending';
  if (member?.status === 'denied') return 'denied';
  return 'none';
}

// ---- / ----

export async function home({ request, env, next }) {
  // castle.dogs.red/ (and any host but the sign-in site) stays the static landing page.
  if (!onSite(request, env)) return next();
  if (!env.DB) return messagePage(...NOT_SET_UP, 503);
  const db = env.DB;
  if (!(await allow(db, 'page', clientIp(request)))) return slowDown();
  const q = new URL(request.url).searchParams;
  const clerk = clerkConfig(env);
  const person = await sessionPerson(db, request);
  if (!person || q.has('again')) {
    return welcomePage({ clerk, ctx: person ? { account: true } : {}, here: person ? '/?again' : '/', provider: q.get('provider') || '' });
  }
  const then = localPath(q.get('then') || '') || '/';
  if (q.has('name') || !person.name) return namePage({ then, name: person.name || '' });
  const castles = await castlesOf(db, person.id);
  // Straight into the only castle; a list when there are several (or someone asks for it).
  if (!q.has('account') && castles.length === 1 && castles[0].status === 'approved') {
    const castle = await castleByName(db, castles[0].name);
    const entered = castle ? await enterCastle(env, castle, person) : null;
    if (entered) return entered;
  }
  return homePage({ person, castles, tokens: await listTokens(db, person.id), clerk });
}

// ---- /sso-callback ----

/** Where a sign-in is headed, from the query /sso-callback was given; every part checked. */
export function signInContext(q) {
  const ctx = {};
  const castle = q.get('castle') || '';
  if (validName(castle)) ctx.castle = castle;
  const invite = q.get('k') || '';
  if (ctx.castle && invite && invite.length <= MAX_CODE) ctx.invite = invite;
  const device = tidyUserCode(q.get('d'));
  if (device) ctx.device = device;
  const claim = q.get('claim') || '';
  if (claim && claim.length <= MAX_CODE) ctx.claim = claim;
  const to = localPath(q.get('to') || '');
  if (to) ctx.to = to;
  if (q.get('account') === '1') ctx.account = true;
  return ctx;
}

/** The page a sign-in started from, to go back to when it did not finish. */
export function startedFrom(ctx) {
  if (ctx.device) return `/link?code=${ctx.device}`;
  if (ctx.claim) return `/claim?code=${encodeURIComponent(ctx.claim)}`;
  if (ctx.castle && ctx.invite) return `/${ctx.castle}/invite?k=${encodeURIComponent(ctx.invite)}`;
  if (ctx.to) return ctx.to;
  if (ctx.castle) return `/${ctx.castle}`;
  return ctx.account ? '/?again' : '/';
}

export async function ssoCallback({ request, env }) {
  if (!onSite(request, env)) return toSite(request, env);
  const ctx = signInContext(new URL(request.url).searchParams);
  return finishPage({ clerk: clerkConfig(env), ctx, back: startedFrom(ctx) });
}

// ---- /link?code= : an app or TV asks to sign in ----

export async function link({ request, env }) {
  if (!onSite(request, env)) return toSite(request, env);
  if (!env.DB) return messagePage(...NOT_SET_UP, 503);
  const db = env.DB;
  if (!(await allow(db, 'page', clientIp(request)))) return slowDown();
  const q = new URL(request.url).searchParams;
  const device = await deviceByCode(db, q.get('code'));
  if (!device) return messagePage('This sign-in has ended', 'It was used, cancelled, or waited more than ten minutes. Start again on the device.', 410);
  if (device.approved) return messagePage('Already signed in', `Castle on ${device.name} is signed in. You can close this page.`, 200);
  const person = await sessionPerson(db, request);
  if (person) return approvePage({ person, device });
  return welcomePage({ clerk: clerkConfig(env), ctx: { device: device.code }, here: `/link?code=${device.code}`, provider: q.get('provider') || '', subtitle: `to sign in on ${device.name}` });
}

// ---- /claim?code= : the Owner links a castle to their account ----

export async function claim({ request, env }) {
  if (!onSite(request, env)) return toSite(request, env);
  if (!env.DB) return messagePage(...NOT_SET_UP, 503);
  const db = env.DB;
  if (!(await allow(db, 'page', clientIp(request)))) return slowDown();
  const code = new URL(request.url).searchParams.get('code') || '';
  const castle = code.length <= MAX_CODE ? await linkedCastle(db, code) : null;
  if (!castle) return messagePage('This link has ended', 'It was used, or waited more than ten minutes. Make a new one in the Castle app at home.', 410);
  const person = await sessionPerson(db, request);
  if (person) return claimPage({ person, castle, code });
  return welcomePage({ clerk: clerkConfig(env), ctx: { claim: code }, here: `/claim?code=${encodeURIComponent(code)}`, subtitle: `to link ${castle.title || castle.name} to your account` });
}

// ---- /<castle> ----

export async function castleHome({ request, env, params, next }) {
  const castle = await castleOf(env, String(params.name || ''));
  if (!castle) return next();
  if (!onSite(request, env)) return toSite(request, env);
  const db = env.DB;
  if (!(await allow(db, 'page', clientIp(request)))) return slowDown();
  const url = new URL(request.url);
  // The first invite links were /<castle>?join=<key>.
  const join = url.searchParams.get('join');
  if (join) return redirect(`/${castle.name}/invite?k=${encodeURIComponent(join)}`, {}, 301);
  const { person, member, doc, clerk } = await castleContext(env, request, castle);
  if (!person) {
    const signIn = signInBlock({ clerk, ctx: { castle: castle.name }, here: `/${castle.name}`, title: 'Welcome to Castle', subtitle: `to open ${castle.title || castle.name}`, accent: accentOf(doc) });
    return castlePage({ castle, page: doc, state: 'signin', signIn });
  }
  if (member?.status === 'approved') return (await enterCastle(env, castle, person)) || notReady();
  return castlePage({ castle, page: doc, state: stateFor(member), person, role: member?.role });
}

// ---- /<castle>/invite?k= ----

export async function castleInvite({ request, env, params, next }) {
  const castle = await castleOf(env, String(params.name || ''));
  if (!castle) return next();
  if (!onSite(request, env)) return toSite(request, env);
  const db = env.DB;
  if (!(await allow(db, 'page', clientIp(request)))) return slowDown();
  const key = new URL(request.url).searchParams.get('k') || '';
  const invite = await inviteByKey(db, castle.name, key);
  const { person, member, doc, clerk } = await castleContext(env, request, castle);
  if (person) {
    // What the person already has comes first: someone who used this invite (perhaps its one
    // use) and comes back sees where their request stands, not "this invite has ended".
    if (member?.status === 'approved') return (await enterCastle(env, castle, person)) || notReady();
    if (member?.status === 'pending') return castlePage({ castle, page: doc, state: 'pending', person, role: member.role });
    const again = member?.status === 'denied' && invite && invite.created > (member.decided || 0);
    if (invite?.live && (!member || again)) return castlePage({ castle, page: doc, state: 'join', person, invite: key });
    if (member?.status === 'denied') return castlePage({ castle, page: doc, state: 'denied', person });
    return castlePage({ castle, page: doc, state: 'ended', person });
  }
  if (!invite?.live) return castlePage({ castle, page: doc, state: 'ended' });
  const signIn = signInBlock({ clerk, ctx: { castle: castle.name, invite: key }, here: `/${castle.name}/invite?k=${encodeURIComponent(key)}`, title: 'Welcome to Castle', subtitle: 'Create your account or sign in to join', accent: accentOf(doc) });
  return castlePage({ castle, page: doc, state: 'invite', signIn });
}

// ---- /<castle>/apps/<app>/... ----

export async function castleApp({ request, env, params, next }) {
  const castle = await castleOf(env, String(params.name || ''));
  if (!castle) return next();
  if (!onSite(request, env)) return toSite(request, env);
  const db = env.DB;
  if (!(await allow(db, 'page', clientIp(request)))) return slowDown();
  const url = new URL(request.url);
  const target = appTarget(url.pathname, url.search);
  // Not a well-formed app address: the castle's own address says what this person can do.
  if (!target || target.castle !== castle.name) return redirect(`/${castle.name}`, {}, 302);
  const { person, member, doc, clerk } = await castleContext(env, request, castle);
  if (!person) {
    const here = `${url.pathname}${url.search}`;
    const signIn = signInBlock({ clerk, ctx: { castle: castle.name, to: here }, here, title: 'Welcome to Castle', subtitle: `to open ${castle.title || castle.name}`, accent: accentOf(doc) });
    return castlePage({ castle, page: doc, state: 'signin', signIn, forceSignIn: true });
  }
  if (member?.status === 'approved') return (await enterCastle(env, castle, person, target.next)) || notReady();
  return castlePage({ castle, page: doc, state: stateFor(member), person, role: member?.role });
}
