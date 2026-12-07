// c.dogs.red/<castle> (and castle.dogs.red/<castle>): a castle's address.
//
// - With ?join=<key>: the invite page ("You've been invited to <castle> on Castle").
// - Signed in and approved: straight to the castle's box with a fresh ticket.
// - Signed in and waiting: the wait for the owner's approval.
// - Anything that is not a castle falls through to the static site (the landing page, its
//   files, the 404 page), so this route takes no address the site already uses.

import { allow } from '../accounts/lib/limits.js';
import { enabledProviders } from '../accounts/lib/providers.js';
import { deniedPage, invitePage, messagePage, pendingPage, signInPage } from '../accounts/lib/pages.js';
import { castleByName, enterCastle, liveInvite, membership, sessionPerson } from '../accounts/lib/door.js';
import { SITE, clientIp, redirect, validName } from '../accounts/lib/util.js';

const CANONICAL_HOST = 'c.dogs.red';
const STEPS = ['create', 'signin'];

export async function onRequestGet(context) {
  const { request, env, params, next } = context;
  const name = String(params.name || '');
  if (!env.DB || !validName(name)) return next();
  const castle = await castleByName(env.DB, name);
  if (!castle) return next();
  const url = new URL(request.url);
  // One host for every sign-in, so its cookies and provider addresses are always the same.
  if (url.hostname !== CANONICAL_HOST) return redirect(`${SITE}${url.pathname}${url.search}`, {}, 301);
  if (!(await allow(env.DB, 'page', clientIp(request)))) return messagePage('Slow down', 'Too many tries from here. Wait a few minutes and try again.', 429);

  const title = castle.title || castle.name;
  const providers = enabledProviders(env);
  const turnstileKey = env.TURNSTILE_SITE_KEY || '';
  const person = await sessionPerson(env.DB, request);
  const status = person ? (await membership(env.DB, castle.name, person.id))?.status : '';
  const join = url.searchParams.get('join') || '';

  if (status === 'approved') {
    return (await enterCastle(env, castle, person)) || messagePage('This castle is not ready', 'Its box has not been linked to Castle yet.', 503);
  }
  if (status === 'pending') return pendingPage({ title, castle: castle.name });
  if (status === 'denied') return deniedPage({ title });
  if (join) {
    if (!(await liveInvite(env.DB, castle.name, join))) return messagePage('This invite has ended', 'It expired, was used up or was taken back. Ask for a new one.', 410);
    const step = STEPS.includes(url.searchParams.get('step')) ? url.searchParams.get('step') : '';
    return invitePage({ title, castle: castle.name, join, step, providers, turnstileKey, signedInAs: person ? person.name || 'you' : '' });
  }
  if (person) return messagePage(`You are not in ${title} yet`, `You are signed in, but ${title} has not invited you. Ask its owner for an invite link.`, 403);
  return signInPage({ title, castle: castle.name, providers, turnstileKey });
}
