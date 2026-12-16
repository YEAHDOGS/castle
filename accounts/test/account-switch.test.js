// Shared-browser account-switch & sign-out security tests (D1 P0):
// Prevent User B (or a signed-out browser) from bypassing /<castle>/enter via a stale
// __Secure-castle cookie left behind by User A after sign-out or switching accounts at /account.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { doorApi } from '../lib/api.js';
import { account, castleApp, castleDoorProxy, castleHome, ssoCallback } from '../lib/routes.js';
import { startSession } from '../lib/sessions.js';
import { addCastle, addPerson, extractCookie, makeD1, makeEnv, nextFn, req, ticketClaims } from './helpers.js';

const SITE = 'https://castle.dogs.red';

function setCookiesOf(res) {
  return typeof res.headers.getSetCookie === 'function' ? res.headers.getSetCookie() : [res.headers.get('Set-Cookie')].filter(Boolean);
}

function cookieJar(...pairs) {
  return pairs.filter(Boolean).join('; ');
}

async function setupSharedBrowserWorld({ reach = 'vpc' } = {}) {
  const db = makeD1();
  const ASSETS = {
    fetch: async (request) => {
      const path = new URL(request.url).pathname;
      if (path === '/static/shell/') return new Response('<html><head></head><body>shell</body></html>', { headers: { 'Content-Type': 'text/html' } });
      return new Response('missing', { status: 404 });
    },
  };
  const env = makeEnv(db, { ASSETS });
  await addCastle(db, 'home', 'Home');
  if (reach === 'uplink') {
    await db.prepare("UPDATE castles SET reach = 'uplink' WHERE name = 'home'").run();
  }
  const alice = await addPerson(db, { id: 'p_alice', name: 'Alice', handle: 'alice' });
  const bob = await addPerson(db, { id: 'p_bob', name: 'Bob', handle: 'bob' });
  const outsider = await addPerson(db, { id: 'p_outsider', name: 'Outsider', handle: 'outsider' });
  await db.prepare("INSERT INTO members (castle, person, status, role, asked) VALUES ('home', ?, 'approved', 'owner', unixepoch())").bind(alice.id).run();
  await db.prepare("INSERT INTO members (castle, person, status, role, asked) VALUES ('home', ?, 'approved', 'member', unixepoch())").bind(bob.id).run();

  const aliceCloud = (await startSession(env, alice.id)).cookie.split(';')[0];
  const bobCloud = (await startSession(env, bob.id)).cookie.split(';')[0];
  const outsiderCloud = (await startSession(env, outsider.id)).cookie.split(';')[0];
  return { db, env, alice, bob, outsider, aliceCloud, bobCloud, outsiderCloud };
}

test('User B switching accounts on a shared browser cannot bypass /enter via User A stale __Secure-castle', async () => {
  const { env, alice, bob, aliceCloud, bobCloud } = await setupSharedBrowserWorld();

  // 1. User A (Alice) enters /home and receives a door-actor binding cookie.
  const aliceEnter = await castleHome({
    request: req(`${SITE}/home`, { headers: { Cookie: aliceCloud } }),
    env,
    params: { name: 'home' },
    next: nextFn,
  });
  assert.equal(aliceEnter.status, 302);
  assert.equal(ticketClaims(new URL(aliceEnter.headers.get('Location')).searchParams.get('t')).p, alice.id);
  const aliceActor = extractCookie(aliceEnter, '__Secure-castle-actor');
  assert.ok(aliceActor, 'entering sets __Secure-castle-actor bound to Alice');

  // Alice's own subsequent request to /home/ with her __Secure-castle + actor passes through.
  const aliceDoor = await castleHome({
    request: req(`${SITE}/home/`, { headers: { Cookie: cookieJar(aliceCloud, '__Secure-castle=alice-box-session', aliceActor) } }),
    env,
    params: { name: 'home' },
    next: nextFn,
  });
  assert.equal(aliceDoor.status, 200);
  assert.equal(env.EDGE.received.length, 1);

  // 2. User B (Bob) signs in on the same shared browser; Alice's stale __Secure-castle and
  //    __Secure-castle-actor remain in the browser jar for /home/.
  const bobVisit = await castleHome({
    request: req(`${SITE}/home/`, { headers: { Cookie: cookieJar(bobCloud, '__Secure-castle=alice-box-session', aliceActor) } }),
    env,
    params: { name: 'home' },
    next: nextFn,
  });

  // Must NOT proxy to the box as Alice: must redirect to /home/enter with Bob's ticket,
  // wipe Alice's stale __Secure-castle, and bind __Secure-castle-actor to Bob.
  assert.equal(bobVisit.status, 302);
  assert.equal(env.EDGE.received.length, 1, 'stale __Secure-castle must never reach the box');
  const loc = new URL(bobVisit.headers.get('Location'));
  assert.equal(loc.pathname, '/home/enter');
  assert.equal(ticketClaims(loc.searchParams.get('t')).p, bob.id);
  const cookies = setCookiesOf(bobVisit);
  assert.ok(cookies.some((c) => c.startsWith('__Secure-castle=; Path=/home/; Max-Age=0')), 'stale __Secure-castle is cleared');
  const bobActor = extractCookie(bobVisit, '__Secure-castle-actor');
  assert.ok(bobActor && bobActor !== aliceActor, '__Secure-castle-actor is rebound to Bob');

  // 3. Once Bob has entered and holds his own __Secure-castle + actor, /home/ passes through.
  const bobEntered = await castleHome({
    request: req(`${SITE}/home/`, { headers: { Cookie: cookieJar(bobCloud, '__Secure-castle=bob-box-session', bobActor) } }),
    env,
    params: { name: 'home' },
    next: nextFn,
  });
  assert.equal(bobEntered.status, 200);
  assert.equal(env.EDGE.received.length, 2);
});

test('After User A signs out at /account?out, a signed-out browser hitting /home/ with stale __Secure-castle is refused and cleared', async () => {
  const { env, aliceCloud } = await setupSharedBrowserWorld();

  // Alice signs out via POST /api/door/signout, then lands on /account?out.
  const outRes = await doorApi({
    request: req(`${SITE}/api/door/signout`, { method: 'POST', headers: { Origin: SITE, Cookie: aliceCloud } }),
    env,
    params: { path: ['signout'] },
  });
  assert.equal(outRes.status, 200);

  const accountOut = await account({
    request: req(`${SITE}/account?out`),
    env,
  });
  assert.equal(accountOut.status, 200);
  const reauth = extractCookie(accountOut, '__Host-door-reauth');
  assert.ok(reauth, '/account?out stamps __Host-door-reauth');

  // Even without __Host-door (or with the revoked __Host-door still sent), hitting /home/
  // with Alice's stale __Secure-castle MUST NOT proxy to the box.
  for (const cookieHeader of [
    cookieJar('__Secure-castle=alice-box-session', reauth),
    cookieJar(aliceCloud, '__Secure-castle=alice-box-session', reauth),
    '__Secure-castle=alice-box-session',
  ]) {
    const res = await castleHome({
      request: req(`${SITE}/home/`, { headers: { Cookie: cookieHeader } }),
      env,
      params: { name: 'home' },
      next: nextFn,
    });
    assert.equal(res.status, 200);
    assert.equal(env.EDGE.received.length, 0, 'signed-out browser must never reach box with stale __Secure-castle');
    assert.match(await res.text(), /Welcome to Castle/);
    assert.ok(
      setCookiesOf(res).some((c) => c.startsWith('__Secure-castle=; Path=/home/; Max-Age=0')),
      'stale __Secure-castle cookie is explicitly cleared',
    );
  }
});

test('Legacy __Secure-castle without actor cookie still forces /enter after /account?again or /sso-callback switch', async () => {
  const { env, bob, bobCloud } = await setupSharedBrowserWorld();

  // Visiting /account?again or finishing sign-in at /sso-callback stamps __Host-door-reauth.
  const again = await account({ request: req(`${SITE}/account?again`), env });
  const reauthFromAccount = extractCookie(again, '__Host-door-reauth');
  assert.ok(reauthFromAccount);

  const cb = await ssoCallback({ request: req(`${SITE}/sso-callback?castle=home`), env });
  const reauthFromCallback = extractCookie(cb, '__Host-door-reauth');
  assert.ok(reauthFromCallback);

  // Bob now carries his new __Host-door + __Host-door-reauth + Alice's legacy __Secure-castle (no actor cookie).
  const res = await castleHome({
    request: req(`${SITE}/home/`, { headers: { Cookie: cookieJar(bobCloud, '__Secure-castle=legacy-alice-cookie', reauthFromCallback) } }),
    env,
    params: { name: 'home' },
    next: nextFn,
  });
  assert.equal(res.status, 302);
  assert.equal(env.EDGE.received.length, 0, 'must not proxy legacy __Secure-castle after account switch');
  const loc = new URL(res.headers.get('Location'));
  assert.equal(loc.pathname, '/home/enter');
  assert.equal(ticketClaims(loc.searchParams.get('t')).p, bob.id);
  assert.ok(setCookiesOf(res).some((c) => c.startsWith('__Secure-castle=; Path=/home/; Max-Age=0')));
});

test('Non-member User B cannot enter User A castle via stale __Secure-castle even without reauth or actor cookies', async () => {
  const { env, outsiderCloud } = await setupSharedBrowserWorld();

  const res = await castleHome({
    request: req(`${SITE}/home/`, { headers: { Cookie: cookieJar(outsiderCloud, '__Secure-castle=alice-box-session') } }),
    env,
    params: { name: 'home' },
    next: nextFn,
  });
  assert.equal(res.status, 403);
  assert.equal(env.EDGE.received.length, 0, 'non-member must never proxy to box');
  assert.ok(setCookiesOf(res).some((c) => c.startsWith('__Secure-castle=; Path=/home/; Max-Age=0')));
});

test('Signed /<castle>/apps/* requests and /<castle>/enter migration also reject stale __Secure-castle after account switch', async () => {
  const { env, bob, aliceCloud, bobCloud } = await setupSharedBrowserWorld();

  // Alice enters /home -> gets actor cookie.
  const aliceEnter = await castleHome({
    request: req(`${SITE}/home`, { headers: { Cookie: aliceCloud } }),
    env,
    params: { name: 'home' },
    next: nextFn,
  });
  const aliceActor = extractCookie(aliceEnter, '__Secure-castle-actor');

  // Bob hits /home/apps/money24/desk with Castle-Proof + Alice's stale __Secure-castle & actor.
  const appRes = await castleApp({
    request: req(`${SITE}/home/apps/money24/desk`, {
      headers: {
        Cookie: cookieJar(bobCloud, '__Secure-castle=alice-box-session', aliceActor),
        'Castle-Proof': '1.aa.bb.cc',
      },
    }),
    env,
    params: { name: 'home', path: ['money24', 'desk'] },
    next: nextFn,
  });
  assert.equal(appRes.status, 302);
  assert.equal(env.EDGE.received.length, 0, 'app route must not proxy stale door session for switched account');
  const loc = new URL(appRes.headers.get('Location'));
  assert.equal(loc.pathname, '/home/enter');
  assert.equal(ticketClaims(loc.searchParams.get('t')).p, bob.id);
  assert.ok(setCookiesOf(appRes).some((c) => c.startsWith('__Secure-castle=; Path=/home/; Max-Age=0')));

  // /home/enter itself must NOT set data-migrate="1" when __Secure-castle belongs to Alice.
  const enterPageRes = await castleDoorProxy({
    request: req(`${SITE}/home/enter?t=bob-ticket`, {
      headers: { Cookie: cookieJar(bobCloud, '__Secure-castle=alice-box-session', aliceActor) },
    }),
    env,
    params: { name: 'home', segment: 'enter', rest: [] },
    next: nextFn,
  });
  assert.equal(enterPageRes.status, 200);
  assert.doesNotMatch(await enterPageRes.text(), /data-migrate="1"/);
});

test('Self-hosted uplink castle also blocks stale __Secure-castle after account switch or sign-out', async () => {
  const { env, bob, aliceCloud, bobCloud } = await setupSharedBrowserWorld({ reach: 'uplink' });

  const aliceEnter = await castleHome({
    request: req(`${SITE}/home`, { headers: { Cookie: aliceCloud } }),
    env,
    params: { name: 'home' },
    next: nextFn,
  });
  const aliceActor = extractCookie(aliceEnter, '__Secure-castle-actor');

  // Bob on the shared browser hits /home/ with Alice's stale __Secure-castle + actor.
  const bobVisit = await castleHome({
    request: req(`${SITE}/home/`, { headers: { Cookie: cookieJar(bobCloud, '__Secure-castle=alice-box-session', aliceActor) } }),
    env,
    params: { name: 'home' },
    next: nextFn,
  });
  assert.equal(bobVisit.status, 302);
  assert.equal(ticketClaims(new URL(bobVisit.headers.get('Location')).searchParams.get('t')).p, bob.id);
  assert.ok(setCookiesOf(bobVisit).some((c) => c.startsWith('__Secure-castle=; Path=/home/; Max-Age=0')));

  // Signed-out browser after /account?out hitting uplink /home/ gets sign-in page, not shell.
  const outPage = await account({ request: req(`${SITE}/account?out`), env });
  const reauth = extractCookie(outPage, '__Host-door-reauth');
  const signedOut = await castleHome({
    request: req(`${SITE}/home/`, { headers: { Cookie: cookieJar('__Secure-castle=alice-box-session', reauth) } }),
    env,
    params: { name: 'home' },
    next: nextFn,
  });
  assert.equal(signedOut.status, 200);
  assert.match(await signedOut.text(), /Welcome to Castle/);
  assert.ok(setCookiesOf(signedOut).some((c) => c.startsWith('__Secure-castle=; Path=/home/; Max-Age=0')));
});
