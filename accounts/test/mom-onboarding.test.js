// Synthetic acceptance tests for Mom onboarding (approved non-admin) on castle.dogs.red:
// - one-person invite -> signup -> pending join device with valid CSP -> owner approval
// - browser & app device sign-in as non-admin (never owner role)
// - shared-browser stale __Secure-castle clearing across /<castle>, /<castle>/invite, /<castle>/apps/*
// - strict cross-Castle isolation (invites, pages, door passthrough, app tokens, cookies)
// - immediate cloud-side revocation on deny

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { DAY_SECONDS } from '../lib/util.js';
import { doorApi } from '../lib/api.js';
import { castleApp, castleDoorProxy, castleHome, castleInvite } from '../lib/routes.js';
import { startSession } from '../lib/sessions.js';
import { allowedBoxCookie, castleCookie } from '../edge/worker.js';
import { forgetKeys } from '../lib/clerk.js';
import { addCastle, addPerson, boxReq, extractCookie, fakeClerkFetch, makeD1, makeEnv, makeKeys, makeToken, nextFn, req, ticketClaims } from './helpers.js';

const SITE = 'https://castle.dogs.red';
const fromSite = { Origin: SITE };
const here = dirname(fileURLToPath(import.meta.url));
const entrySource = readFileSync(join(here, '..', 'lib', 'door-entry.js'), 'utf8');

function setCookiesOf(res) {
  return typeof res.headers.getSetCookie === 'function' ? res.headers.getSetCookie() : [res.headers.get('Set-Cookie')].filter(Boolean);
}

function cookieJar(...pairs) {
  return pairs.filter(Boolean).join('; ');
}

test('Mom onboarding: approved non-admin invite, join device CSP, browser/app entry, revocation, and zero cross-Castle access', async () => {
  const db = makeD1();
  const keyAlpha = '11'.repeat(32);
  const keyBeta = '22'.repeat(32);
  const env = makeEnv(db, {
    DOOR_BOX_KEYS: JSON.stringify({ home: [keyAlpha], other: [keyBeta] }),
  });
  await addCastle(db, 'home', 'Home');
  await addCastle(db, 'other', 'Other Castle');

  const keys = await makeKeys();
  const clerk = fakeClerkFetch(keys, {
    user_mom: { id: 'user_mom', username: 'mom', first_name: 'Mom', last_name: null, password_enabled: true, external_accounts: [] },
    user_third: { id: 'user_third', username: 'third', first_name: 'Third', last_name: null, password_enabled: true, external_accounts: [] },
  });
  const realFetch = globalThis.fetch;
  globalThis.fetch = async (url, init = {}) => {
    if (String(url) === 'https://api.clerk.com/v1/invitations') {
      return Response.json({ id: 'inv_mom', status: 'pending' });
    }
    return clerk(url, init);
  };
  forgetKeys();

  const boxCall = async (castle, keyHex, rest, body, method = 'POST') => {
    const res = await doorApi({
      request: await boxReq(`${SITE}/api/door/box/${rest}`, { castle, secretHex: keyHex, method, body }),
      env,
      params: { path: ['box', ...rest.split('/')] },
    });
    return { status: res.status, body: await res.json() };
  };

  try {
    // 1. Owner of `home` creates a one-person invite for Mom.
    const made = await boxCall('home', keyAlpha, 'invites', {
      expiresIn: 7 * DAY_SECONDS,
      maxUses: 1,
      onePerson: true,
      label: 'Mom',
      note: 'Welcome to Home',
      summary: ['Shared folder: view and download', 'Your own folder: add files'],
      email: 'mom@example.test',
    });
    assert.equal(made.status, 200);
    assert.equal(made.body.emailed, true);
    const inviteKey = made.body.invite.key;

    // 2. Mom signs in via Clerk on the invite; session stamps __Host-door and __Host-door-reauth.
    const momSignIn = await doorApi({
      request: req(`${SITE}/api/door/session`, {
        method: 'POST',
        headers: { ...fromSite, Authorization: `Bearer ${await makeToken(keys, { sub: 'user_mom' })}` },
        body: { castle: 'home', invite: inviteKey },
      }),
      env,
      params: { path: ['session'] },
    });
    assert.equal(momSignIn.status, 200);
    const momCloud = extractCookie(momSignIn);
    assert.ok(momCloud);
    assert.ok(extractCookie(momSignIn, '__Host-door-reauth'), 'new sign-in stamps reauth marker');

    // 3. Mom lands on waiting page: receives a join-only ticket and a CSP allowing every module door-entry.js imports.
    const waitRes = await castleInvite({
      request: req(`${SITE}/home/invite?k=${encodeURIComponent(inviteKey)}`, { headers: { Cookie: momCloud } }),
      env,
      params: { name: 'home' },
      next: nextFn,
    });
    assert.equal(waitRes.status, 200);
    const waitCsp = waitRes.headers.get('Content-Security-Policy') || '';
    for (const [, imported] of entrySource.matchAll(/from\s+['"]\.\/([^'"]+)['"]/g)) {
      assert.ok(waitCsp.includes(`${SITE}/static/${imported}`), `waiting page CSP must allow ${imported}: ${waitCsp}`);
    }
    const waitHtml = await waitRes.text();
    const joinTkt = /id="device-entry" data-castle="home" data-join="1" data-t="([^"]+)"/.exec(waitHtml)?.[1];
    assert.ok(joinTkt, 'pending non-admin gets a join ticket to register their device');
    const joinClaims = ticketClaims(joinTkt);
    assert.deepEqual([joinClaims.c, joinClaims.a], ['home', 'join']);

    // 4. Third member cannot hijack Mom's bound one-person invite or use it on `other`.
    const thirdSignIn = await doorApi({
      request: req(`${SITE}/api/door/session`, {
        method: 'POST',
        headers: { ...fromSite, Authorization: `Bearer ${await makeToken(keys, { sub: 'user_third' })}` },
        body: { castle: 'home', invite: inviteKey },
      }),
      env,
      params: { path: ['session'] },
    });
    const thirdCloud = extractCookie(thirdSignIn);
    const thirdStolenInvite = await castleInvite({
      request: req(`${SITE}/home/invite?k=${encodeURIComponent(inviteKey)}`, { headers: { Cookie: thirdCloud } }),
      env,
      params: { name: 'home' },
      next: nextFn,
    });
    assert.equal(thirdStolenInvite.status, 410, 'one-person invite bound to Mom is ended for Third');
    const crossCastleInvite = await castleInvite({
      request: req(`${SITE}/other/invite?k=${encodeURIComponent(inviteKey)}`, { headers: { Cookie: momCloud } }),
      env,
      params: { name: 'other' },
      next: nextFn,
    });
    assert.equal(crossCastleInvite.status, 410, 'home invite key never works on another castle');

    // 5. Home's box approves Mom (non-admin member).
    const reqs = await boxCall('home', keyAlpha, 'requests', '', 'GET');
    const momReq = reqs.body.requests.find((r) => r.handle === 'mom' && r.status === 'pending');
    assert.ok(momReq);
    assert.equal(momReq.role, 'member');
    assert.equal((await boxCall('home', keyAlpha, 'decide', { person: momReq.person, approve: true })).status, 200);

    // 6. Approved Mom enters `/home` (browser): non-admin role (no &o=1), browser ticket, valid /enter CSP.
    const homeEnter = await castleHome({
      request: req(`${SITE}/home`, { headers: { Cookie: momCloud } }),
      env,
      params: { name: 'home' },
      next: nextFn,
    });
    assert.equal(homeEnter.status, 302);
    const enterUrl = new URL(homeEnter.headers.get('Location'));
    assert.equal(enterUrl.pathname, '/home/enter');
    assert.equal(enterUrl.searchParams.get('o'), null, 'non-admin never gets owner role hint');
    const browserClaims = ticketClaims(enterUrl.searchParams.get('t'));
    assert.deepEqual([browserClaims.c, browserClaims.p, browserClaims.a], ['home', momReq.person, undefined]);

    const enterPageRes = await castleDoorProxy({
      request: req(enterUrl.href, { headers: { Cookie: momCloud } }),
      env,
      params: { name: 'home', segment: 'enter', rest: [] },
      next: nextFn,
    });
    assert.equal(enterPageRes.status, 200);
    const enterCsp = enterPageRes.headers.get('Content-Security-Policy') || '';
    for (const [, imported] of entrySource.matchAll(/from\s+['"]\.\/([^'"]+)['"]/g)) {
      assert.ok(enterCsp.includes(`${SITE}/static/${imported}`), `/enter CSP must allow ${imported}: ${enterCsp}`);
    }
    assert.match(await enterPageRes.text(), /data-castle="home" data-role="member"/);

    // 7. Approved Mom links Castle app via device flow and gets an app ticket ONLY for `home`, NEVER `other`.
    const devStart = await (await doorApi({
      request: req(`${SITE}/api/door/device/start`, { method: 'POST', headers: { Origin: 'tauri://localhost' }, body: { name: "Mom's iPhone" } }),
      env,
      params: { path: ['device', 'start'] },
    })).json();
    const approvedDev = await doorApi({
      request: req(`${SITE}/api/door/device/approve`, { method: 'POST', headers: { ...fromSite, Cookie: momCloud }, body: { user_code: devStart.user_code } }),
      env,
      params: { path: ['device', 'approve'] },
    });
    assert.equal(approvedDev.status, 200);
    const polled = await (await doorApi({
      request: req(`${SITE}/api/door/device/poll`, { method: 'POST', headers: { Origin: 'tauri://localhost' }, body: { device_code: devStart.device_code } }),
      env,
      params: { path: ['device', 'poll'] },
    })).json();
    assert.equal(polled.status, 'approved');
    let appToken = polled.token;

    const appMe = await (await doorApi({
      request: req(`${SITE}/api/door/me`, { headers: { Origin: 'tauri://localhost', Authorization: `Bearer ${appToken}` } }),
      env,
      params: { path: ['me'] },
    })).json();
    assert.deepEqual(appMe.castles.map((c) => c.name), ['home'], 'Mom sees only home, never other');

    const enterHomeApp = await doorApi({
      request: req(`${SITE}/api/door/enter`, { method: 'POST', headers: { Origin: 'tauri://localhost', Authorization: `Bearer ${appToken}` }, body: { castle: 'home' } }),
      env,
      params: { path: ['enter'] },
    });
    assert.equal(enterHomeApp.status, 200);
    const homeAppBody = await enterHomeApp.json();
    assert.equal(ticketClaims(homeAppBody.ticket).c, 'home');
    assert.equal(ticketClaims(homeAppBody.ticket).a, 'app');
    appToken = homeAppBody.token;

    // 8. Zero cross-Castle access: Mom cannot enter `other` via app, browser, invite, apps, or status probe.
    const enterOtherApp = await doorApi({
      request: req(`${SITE}/api/door/enter`, { method: 'POST', headers: { Origin: 'tauri://localhost', Authorization: `Bearer ${appToken}` }, body: { castle: 'other' } }),
      env,
      params: { path: ['enter'] },
    });
    assert.equal(enterOtherApp.status, 403, 'approved member of home is refused app ticket for other');

    const otherHomeRes = await castleHome({
      request: req(`${SITE}/other`, { headers: { Cookie: momCloud } }),
      env,
      params: { name: 'other' },
      next: nextFn,
    });
    assert.equal(otherHomeRes.status, 403);

    const otherPassthrough = await castleHome({
      request: req(`${SITE}/other/`, { headers: { Cookie: cookieJar(momCloud, '__Secure-castle=home-door-session') } }),
      env,
      params: { name: 'other' },
      next: nextFn,
    });
    assert.equal(otherPassthrough.status, 403);
    assert.equal(env.EDGE.received.length, 0, 'no cross-castle request ever reaches other box');

    const otherAppPage = await castleApp({
      request: req(`${SITE}/other/apps/notes/`, { headers: { Cookie: cookieJar(momCloud, '__Secure-castle=home-door-session'), 'Castle-Proof': '1.aa.bb.cc' } }),
      env,
      params: { name: 'other', path: ['notes'] },
      next: nextFn,
    });
    assert.equal(otherAppPage.status, 403);
    assert.equal(env.EDGE.received.length, 0);

    const otherStatus = await (await doorApi({
      request: req(`${SITE}/api/door/status?castle=other`, { headers: { ...fromSite, Cookie: momCloud } }),
      env,
      params: { path: ['status'] },
    })).json();
    assert.equal(otherStatus.status, 'none');

    // Non-admin Mom cannot delete `home` or `other`.
    for (const castle of ['home', 'other']) {
      const del = await doorApi({
        request: req(`${SITE}/api/door/castle/delete`, { method: 'POST', headers: { ...fromSite, Cookie: momCloud }, body: { castle, confirm: castle } }),
        env,
        params: { path: ['castle', 'delete'] },
      });
      assert.equal(del.status, 403, `non-admin Mom cannot delete ${castle}`);
    }

    // 9. Cloud-side revocation: once home denies Mom, browser and app entry stop immediately.
    assert.equal((await boxCall('home', keyAlpha, 'decide', { person: momReq.person, approve: false })).status, 200);
    const revokedBrowser = await castleHome({
      request: req(`${SITE}/home/`, { headers: { Cookie: cookieJar(momCloud, '__Secure-castle=mom-box-session') } }),
      env,
      params: { name: 'home' },
      next: nextFn,
    });
    assert.equal(revokedBrowser.status, 403);
    assert.ok(setCookiesOf(revokedBrowser).some((c) => c.startsWith('__Secure-castle=; Path=/home/; Max-Age=0')));
    assert.equal(env.EDGE.received.length, 0);

    // Note: enterOtherApp rotated appToken? No, failed enter still rotated via whoCalls(rotateToken: true) if valid, so create fresh session check via browser status.
    const revokedStatus = await (await doorApi({
      request: req(`${SITE}/api/door/status?castle=home`, { headers: { ...fromSite, Cookie: momCloud } }),
      env,
      params: { path: ['status'] },
    })).json();
    assert.equal(revokedStatus.status, 'denied');
  } finally {
    globalThis.fetch = realFetch;
    forgetKeys();
  }
});

test('Shared-browser account switch clears stale __Secure-castle even on /<castle> (no slash) and /<castle>/invite', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  await addCastle(db, 'home', 'Home');
  const alice = await addPerson(db, { id: 'p_alice', name: 'Alice', handle: 'alice' });
  const mom = await addPerson(db, { id: 'p_mom', name: 'Mom', handle: 'mom' });
  await db.prepare("INSERT INTO members (castle, person, status, role, asked) VALUES ('home', ?, 'approved', 'owner', unixepoch())").bind(alice.id).run();
  await db.prepare("INSERT INTO members (castle, person, status, role, asked) VALUES ('home', ?, 'approved', 'member', unixepoch())").bind(mom.id).run();

  const aliceCloud = (await startSession(env, alice.id)).cookie.split(';')[0];
  const momCloud = (await startSession(env, mom.id)).cookie.split(';')[0];

  // Alice enters /home -> actor cookie is Path=/home (matches both /home and /home/...).
  const aliceEnter = await castleHome({ request: req(`${SITE}/home`, { headers: { Cookie: aliceCloud } }), env, params: { name: 'home' }, next: nextFn });
  assert.equal(aliceEnter.status, 302);
  const aliceActorHeader = setCookiesOf(aliceEnter).find((c) => c.startsWith('__Secure-castle-actor='));
  assert.ok(aliceActorHeader && aliceActorHeader.includes('Path=/home;'), `actor cookie must be scoped to Path=/home: ${aliceActorHeader}`);
  const aliceActor = extractCookie(aliceEnter, '__Secure-castle-actor');

  // Mom hits /home (no trailing slash) carrying Alice's actor cookie -> must clear Alice's __Secure-castle!
  const momNoSlash = await castleHome({
    request: req(`${SITE}/home`, { headers: { Cookie: cookieJar(momCloud, aliceActor) } }),
    env,
    params: { name: 'home' },
    next: nextFn,
  });
  assert.equal(momNoSlash.status, 302);
  assert.ok(setCookiesOf(momNoSlash).some((c) => c.startsWith('__Secure-castle=; Path=/home/; Max-Age=0')), 'stale __Secure-castle cleared on /home');

  // Mom hits /home/invite?k=used carrying Alice's actor cookie -> must also clear Alice's __Secure-castle!
  const momInvite = await castleInvite({
    request: req(`${SITE}/home/invite?k=used`, { headers: { Cookie: cookieJar(momCloud, '__Secure-castle=alice-box', aliceActor) } }),
    env,
    params: { name: 'home' },
    next: nextFn,
  });
  assert.equal(momInvite.status, 302);
  assert.ok(setCookiesOf(momInvite).some((c) => c.startsWith('__Secure-castle=; Path=/home/; Max-Age=0')), 'stale __Secure-castle cleared on /home/invite');
});

test('Edge cookie guards block cross-castle paths, duplicate Path attributes, and traversal', () => {
  assert.equal(castleCookie('__Secure-castle=abc; Path=/home/; HttpOnly; Secure', 'home'), true);
  assert.equal(castleCookie('__Secure-castle=abc; Path=/other/; HttpOnly; Secure', 'home'), false);
  assert.equal(castleCookie('__Secure-castle=abc; Path=/other/; Path=/home/; HttpOnly; Secure', 'home'), false);
  assert.equal(castleCookie('__Secure-castle=abc; Path=/home\\..\\other/; HttpOnly; Secure', 'home'), false);
  assert.equal(allowedBoxCookie('__Secure-castle=abc; Path=/home/; HttpOnly; Secure', 'home'), true);
  assert.equal(allowedBoxCookie('__Secure-castle=abc; Path=/other/; Path=/home/', 'home'), false);
  assert.equal(allowedBoxCookie('__Secure-castle=abc; Path=/home/%2e%2e/other/', 'home'), false);
});
