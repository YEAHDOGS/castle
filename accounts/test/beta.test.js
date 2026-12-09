import { test } from 'node:test';
import assert from 'node:assert/strict';
import { BETA_COOKIE, betaCookie, checkBetaPassword, hasBetaPass } from '../lib/beta.js';
import { doorApi } from '../lib/api.js';
import { account, castleInvite } from '../lib/routes.js';
import { createInvite } from '../lib/door.js';
import { startSession } from '../lib/sessions.js';
import { addCastle, addPerson, makeD1, makeEnv, nextFn, req } from './helpers.js';

test('server-side beta password gate blocks /account until valid password is verified on server', async () => {
  const db = makeD1();
  const env = makeEnv(db, { CASTLE_BETA_PASSWORD: 'test-beta-secret-2026' });

  // Signed-out /account shows the beta gate form, not Clerk.
  const gated = await account({ request: req('https://castle.dogs.red/account'), env });
  assert.equal(gated.status, 200);
  const gatedHtml = await gated.text();
  assert.ok(gatedHtml.includes('action="/api/door/beta"'));
  assert.ok(!gatedHtml.includes('clerk.browser.js'));

  // Wrong password returns 401 and sets no beta cookie.
  const wrongRes = await doorApi({
    request: req('https://castle.dogs.red/api/door/beta', {
      method: 'POST',
      headers: { Origin: 'https://castle.dogs.red', 'Content-Type': 'application/x-www-form-urlencoded' },
      body: 'beta=wrong-guess&then=%2Faccount',
    }),
    env,
    params: { path: ['beta'] },
  });
  assert.equal(wrongRes.status, 401);
  assert.equal(wrongRes.headers.get('Set-Cookie'), null);

  // Right password sets HttpOnly Secure SameSite=Lax __Host-castle_beta cookie and 303s to /account.
  const okRes = await doorApi({
    request: req('https://castle.dogs.red/api/door/beta', {
      method: 'POST',
      headers: { Origin: 'https://castle.dogs.red', 'Content-Type': 'application/x-www-form-urlencoded' },
      body: 'beta=test-beta-secret-2026&then=%2Faccount',
    }),
    env,
    params: { path: ['beta'] },
  });
  assert.equal(okRes.status, 303);
  assert.equal(okRes.headers.get('Location'), '/account');
  const setCookieHeader = okRes.headers.get('Set-Cookie') || '';
  assert.ok(setCookieHeader.startsWith(`${BETA_COOKIE}=`));
  assert.ok(setCookieHeader.includes('HttpOnly'));
  assert.ok(setCookieHeader.includes('Secure'));

  // With the signed cookie, /account now mounts Clerk.
  const cookiePair = setCookieHeader.split(';')[0];
  const unlocked = await account({
    request: req('https://castle.dogs.red/account', { headers: { Cookie: cookiePair } }),
    env,
  });
  assert.equal(unlocked.status, 200);
  assert.ok((await unlocked.text()).includes('clerk.browser.js'));

  // Forged cookie is rejected.
  assert.equal(await hasBetaPass(env, req('https://castle.dogs.red/account', { headers: { Cookie: `${BETA_COOKIE}=9999999999.${'0'.repeat(64)}` } })), false);
  assert.equal(await checkBetaPassword(env, 'test-beta-secret-2026'), true);
  assert.equal(await checkBetaPassword(env, 'wrong'), false);
});

test('castle join requires server-verified beta password even for already-signed-in users', async () => {
  const db = makeD1();
  const env = makeEnv(db, { CASTLE_BETA_PASSWORD: 'test-beta-secret-2026' });
  await addCastle(db, 'dogs', 'DOGS');
  const person = await addPerson(db, { id: 'p_member', name: 'Guest', handle: 'guest' });
  const inv = await createInvite(db, 'dogs', { expiresIn: 3600, maxUses: 1, label: 'Beta invite' });
  const started = await startSession(env, person.id, req('https://castle.dogs.red/account'));
  const sessionCookie = started.cookie.split(';')[0];

  // Invite page for signed-in user without beta cookie renders the beta password input.
  const pageRes = await castleInvite({
    request: req(`https://castle.dogs.red/dogs/invite?k=${encodeURIComponent(inv.key)}`, {
      headers: { Cookie: sessionCookie },
    }),
    env,
    params: { name: 'dogs' },
    next: nextFn,
  });
  assert.equal(pageRes.status, 200);
  assert.ok((await pageRes.text()).includes('name="beta"'));

  // POST /api/door/join with wrong beta password refuses and creates no membership.
  const badJoin = await doorApi({
    request: req('https://castle.dogs.red/api/door/join', {
      method: 'POST',
      headers: {
        Origin: 'https://castle.dogs.red',
        Cookie: sessionCookie,
        'Content-Type': 'application/x-www-form-urlencoded',
      },
      body: `castle=dogs&k=${encodeURIComponent(inv.key)}&beta=nope`,
    }),
    env,
    params: { path: ['join'] },
  });
  assert.equal(badJoin.status, 303);
  assert.ok(badJoin.headers.get('Location').includes('beta=wrong'));
  const noneYet = await db.prepare('SELECT status FROM members WHERE castle = ? AND person = ?').bind('dogs', person.id).first();
  assert.equal(noneYet, null);

  // POST /api/door/join with valid beta password succeeds, creates pending membership, and sets beta cookie.
  const goodJoin = await doorApi({
    request: req('https://castle.dogs.red/api/door/join', {
      method: 'POST',
      headers: {
        Origin: 'https://castle.dogs.red',
        Cookie: sessionCookie,
        'Content-Type': 'application/x-www-form-urlencoded',
      },
      body: `castle=dogs&k=${encodeURIComponent(inv.key)}&beta=test-beta-secret-2026`,
    }),
    env,
    params: { path: ['join'] },
  });
  assert.equal(goodJoin.status, 303);
  assert.ok((goodJoin.headers.get('Set-Cookie') || '').includes(`${BETA_COOKIE}=`));
  const row = await db.prepare('SELECT status FROM members WHERE castle = ? AND person = ?').bind('dogs', person.id).first();
  assert.equal(row?.status, 'pending');
});
