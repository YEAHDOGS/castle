// A new member's whole way in, at castle.dogs.red, with nothing installed: the Owner's
// invite is emailed, they make an account from that email, give a name, wait for the Owner,
// and are handed to the castle's box with a one-use ticket. Then they come back another day
// by the same emailed link, on another device, and are let in again.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { DAY_SECONDS } from '../lib/util.js';
import { doorApi } from '../lib/api.js';
import { castleHome, castleInvite, ssoCallback } from '../lib/routes.js';
import { forgetKeys } from '../lib/clerk.js';
import { addCastle, boxReq, extractCookie, fakeClerkFetch, makeD1, makeEnv, makeKeys, makeToken, nextFn, req, ticketClaims } from './helpers.js';

const SITE = 'https://castle.dogs.red';
const fromSite = { Origin: SITE };

test('a new member goes from an emailed invite to inside the castle, and gets back in by the same link', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  await addCastle(db, 'home', 'Home');
  const keys = await makeKeys();
  // Clerk, as this instance is set: sign-up by invitation, a username and no name asked.
  const clerk = fakeClerkFetch(keys, { user_alex: { id: 'user_alex', username: 'alex', first_name: null, last_name: null, password_enabled: true, external_accounts: [] } });
  const invitations = [];
  const realFetch = globalThis.fetch;
  globalThis.fetch = async (url, init = {}) => {
    if (String(url) === 'https://api.clerk.com/v1/invitations') {
      invitations.push(JSON.parse(init.body));
      return Response.json({ id: 'inv_1', status: 'pending' });
    }
    return clerk(url, init);
  };
  forgetKeys();
  const box = async (rest, body, method = 'POST') => {
    const res = await doorApi({ request: await boxReq(`${SITE}/api/door/box/${rest}`, { method, body }), env, params: { path: ['box', ...rest.split('/')] } });
    return { status: res.status, body: await res.json() };
  };
  const invitePage = (url, cookie = '') => castleInvite({ request: req(url, { headers: cookie ? { Cookie: cookie } : {} }), env, params: { name: 'home' }, next: nextFn });

  try {
    // 1. The Owner makes the invite with their address: Clerk emails the link.
    const made = await box('invites', { expiresIn: 7 * DAY_SECONDS, label: 'Alex', note: 'Welcome home', summary: ['Shared folder: add files', 'Your own folder: add files'], email: 'alex@example.com' });
    assert.equal(made.status, 200);
    assert.equal(made.body.emailed, true);
    const link = made.body.url;
    assert.equal(invitations[0].redirect_url, link, 'the email lands on the castle invite itself');

    // 2. The email's link, as Clerk sends them on: the invite, with what it opens, and sign-up.
    const landed = await invitePage(`${link}&__clerk_ticket=tkt_1&__clerk_status=sign_up`);
    assert.equal(landed.status, 200);
    const first = await landed.text();
    assert.match(first, /You&#39;ve been invited to Home on Castle|You've been invited to Home on Castle/);
    assert.match(first, /Welcome home/);
    assert.match(first, /Your own folder: add files/);
    assert.match(first, /id="clerk-box"/);
    assert.match(first, /Create your Castle account/);
    assert.match(first, /mountSignUp/);
    assert.ok(first.includes('/sso-callback?castle=home') && first.includes(made.body.invite.key), 'sign-up comes back to finish at this invite');

    // 3. Their account is made; /sso-callback trades Clerk's session for Castle's own.
    const callback = await ssoCallback({ request: req(`${SITE}/sso-callback?castle=home&k=${made.body.invite.key}`), env });
    assert.equal(callback.status, 200);
    assert.match(await callback.text(), /api\/door\/session/);
    const token = await makeToken(keys, { sub: 'user_alex' });
    const signed = await doorApi({
      request: req(`${SITE}/api/door/session`, { method: 'POST', headers: { ...fromSite, Authorization: `Bearer ${token}` }, body: { castle: 'home', invite: made.body.invite.key } }),
      env,
      params: { path: ['session'] },
    });
    assert.equal(signed.status, 200, await signed.clone().text());
    const cookie = extractCookie(signed);
    assert.ok(cookie, 'a Castle session of their own');
    const { next } = await signed.json();
    // A username is not a name: they are asked once what to be called, then go on to the invite.
    assert.equal(next, `/account?name&then=${encodeURIComponent(`/home/invite?k=${made.body.invite.key}`)}`);
    const named = await doorApi({
      request: new Request(`${SITE}/api/door/name`, {
        method: 'POST',
        headers: { ...fromSite, Cookie: cookie, 'CF-Connecting-IP': '203.0.113.9', 'Content-Type': 'application/x-www-form-urlencoded' },
        body: new URLSearchParams({ name: 'Alex', then: `/home/invite?k=${made.body.invite.key}` }).toString(),
      }),
      env,
      params: { path: ['name'] },
    });
    assert.equal(named.status, 303);
    assert.equal(named.headers.get('Location'), `/home/invite?k=${made.body.invite.key}`);

    // 4. Signing in already asked to join: the page waits, and asks nothing more of them.
    const waiting = await invitePage(link, cookie);
    assert.equal(waiting.status, 200);
    const wait = await waiting.text();
    assert.match(wait, /Waiting for approval/);
    assert.doesNotMatch(wait, /Download the Castle app/, 'a member installs nothing');
    assert.match(wait, /document\.hidden/, 'a page left open does not keep asking');
    const status = async () => (await (await doorApi({ request: req(`${SITE}/api/door/status?castle=home`, { headers: { ...fromSite, Cookie: cookie } }), env, params: { path: ['status'] } })).json()).status;
    assert.equal(await status(), 'pending');

    // 5. The box hears of it, by name, with the invite it came by; the Owner approves.
    const asked = await box('requests', '', 'GET');
    const request = asked.body.requests.find((r) => r.status === 'pending');
    assert.equal(request.name, 'Alex');
    assert.equal(request.handle, 'alex');
    assert.equal(request.invite, made.body.invite.id);
    assert.equal(request.label, 'Alex');
    assert.equal((await box('decide', { person: request.person, approve: true })).status, 200);
    assert.equal(await status(), 'approved');

    // 6. The waiting page reloads into the castle: a one-use ticket for this person, this castle.
    const entered = await invitePage(link, cookie);
    assert.equal(entered.status, 302);
    const to = new URL(entered.headers.get('Location'));
    assert.equal(`${to.origin}${to.pathname}`, 'https://home.box.dogs.red/home/enter');
    const claims = ticketClaims(to.searchParams.get('t'));
    assert.equal(claims.c, 'home');
    assert.equal(claims.p, request.person);
    assert.equal(claims.n, 'Alex');
    assert.equal(claims.a, undefined, 'a browser ticket');

    // 7. Another day, another device, the same emailed link: the invite is used up, and it
    //    still lets its own person in rather than telling them it has ended.
    const again = await invitePage(`${link}&__clerk_ticket=tkt_1&__clerk_status=complete`);
    const used = await again.text();
    assert.match(used, /This invite was used/);
    assert.match(used, /Already joined\? Sign in\./);
    assert.match(used, /id="clerk-box"/);
    assert.doesNotMatch(used, /Ask for a new one/);
    const back = await doorApi({
      request: req(`${SITE}/api/door/session`, { method: 'POST', headers: { ...fromSite, Authorization: `Bearer ${await makeToken(keys, { sub: 'user_alex', sid: 'sess_2' })}` }, body: { castle: 'home', invite: made.body.invite.key } }),
      env,
      params: { path: ['session'] },
    });
    assert.equal(back.status, 200);
    assert.equal((await back.json()).next, `/home/invite?k=${made.body.invite.key}`, 'no name asked twice');
    const laptop = extractCookie(back);
    assert.equal((await invitePage(link, laptop)).status, 302, 'the link opens the castle for them');
    const home = await castleHome({ request: req(`${SITE}/home`, { headers: { Cookie: laptop } }), env, params: { name: 'home' }, next: nextFn });
    assert.equal(home.status, 302, 'and so does the castle\'s own address');
    assert.match(home.headers.get('Location'), /^https:\/\/home\.box\.dogs\.red\/home\/enter\?t=/);

    // 8. Nobody else gets in by that link: a stranger who signs in is told it has ended.
    await db.prepare("INSERT INTO people (id, name, handle, providers, created) VALUES ('p_other', 'Other', 'other', 'password', unixepoch())").run();
    const { startSession } = await import('../lib/sessions.js');
    const stranger = (await startSession(env, 'p_other')).cookie.split(';')[0];
    const refused = await invitePage(link, stranger);
    assert.equal(refused.status, 410);
    const told = await refused.text();
    assert.match(told, /This invite has ended/);
    assert.doesNotMatch(told, /id="clerk-box"/);
  } finally {
    globalThis.fetch = realFetch;
    forgetKeys();
  }
});
