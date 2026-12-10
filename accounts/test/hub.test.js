// Account hub (/account), strictly private /u/<username> (zero-enumeration 404),
// 30-day handle-change 301 redirects, subpaths (/castles, /devices, /security),
// and GET /api/door/me returning person.handle.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { account, userHub } from '../lib/routes.js';
import { doorApi } from '../lib/api.js';
import { DAY_SECONDS } from '../lib/util.js';
import { makeToken as makeAppToken, startSession } from '../lib/sessions.js';
import { syncHandle } from '../lib/door.js';
import { addCastle, addPerson, makeD1, makeEnv, req } from './helpers.js';

/** Strips per-response random CSP nonce so two 404 responses can be compared byte-for-byte. */
function normalize404(html) {
  return html.replace(/nonce="[0-9a-f]+"/g, 'nonce="NONCE"');
}

test('/account shows Welcome to Castle (no phone mention) when signed out, and 302s to /u/<handle> when signed in', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  const person = await addPerson(db, { id: 'p_1', name: 'Sam Doe', handle: 'samdoe' });

  const out = await account({ request: req('https://castle.dogs.red/account'), env });
  assert.equal(out.status, 200);
  const outHtml = await out.text();
  assert.match(outHtml, /Welcome to Castle/);
  assert.match(outHtml, /or launch demo/);
  assert.doesNotMatch(outHtml, /phone/i);

  const started = await startSession(env, person.id);
  const signedIn = await account({
    request: req('https://castle.dogs.red/account', { headers: { Cookie: started.cookie.split(';')[0] } }),
    env,
  });
  assert.equal(signedIn.status, 302);
  assert.equal(signedIn.headers.get('Location'), '/u/samdoe');
});

test('/u/<username> is strictly private: zero enumeration across signed-out, other user, and nonexistent handle', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  const alice = await addPerson(db, { id: 'p_alice', name: 'Alice <script>alert(1)</script>', handle: 'alice' });
  const bob = await addPerson(db, { id: 'p_bob', name: 'Bob', handle: 'bob' });
  await addCastle(db, 'home', 'Home Castle');
  await db.prepare("INSERT INTO members (castle, person, status, role, asked) VALUES ('home', ?, 'approved', 'owner', unixepoch())").bind(alice.id).run();

  const aliceCookie = (await startSession(env, alice.id)).cookie.split(';')[0];
  const bobCookie = (await startSession(env, bob.id)).cookie.split(';')[0];
  await makeAppToken(env, alice.id, 'Alice Phone');

  // Signed-out visitor hitting existing handle vs nonexistent handle: IDENTICAL 404.
  const anonExisting = await userHub({ request: req('https://castle.dogs.red/u/alice'), env, params: { handle: 'alice' } });
  const anonMissing = await userHub({ request: req('https://castle.dogs.red/u/nobody999'), env, params: { handle: 'nobody999' } });
  // Signed-in Bob hitting Alice's handle vs nonexistent handle: IDENTICAL 404.
  const bobOnAlice = await userHub({ request: req('https://castle.dogs.red/u/alice', { headers: { Cookie: bobCookie } }), env, params: { handle: 'alice' } });
  const bobOnMissing = await userHub({ request: req('https://castle.dogs.red/u/nobody999', { headers: { Cookie: bobCookie } }), env, params: { handle: 'nobody999' } });

  const texts = await Promise.all([anonExisting, anonMissing, bobOnAlice, bobOnMissing].map(async (r) => {
    assert.equal(r.status, 404);
    return normalize404(await r.text());
  }));
  assert.equal(texts[0], texts[1], 'signed-out existing vs missing must be identical');
  assert.equal(texts[0], texts[2], 'other signed-in user vs signed-out must be identical');
  assert.equal(texts[2], texts[3], 'other user on existing vs missing must be identical');

  // Alice herself sees her hub (with XSS escaped, castles, devices, Clerk profile, privacy line).
  const own = await userHub({ request: req('https://castle.dogs.red/u/alice', { headers: { Cookie: aliceCookie } }), env, params: { handle: 'alice' } });
  assert.equal(own.status, 200);
  const html = await own.text();
  assert.ok(!html.includes('<script>alert(1)</script>'), 'shown name must be HTML-escaped');
  assert.match(html, /@alice/);
  assert.match(html, /Home Castle/);
  assert.match(html, /Alice Phone/);
  assert.match(html, /End all sessions/);
  assert.match(html, /mountUserProfile/);
  assert.match(html, /never your email address or password/i);
  assert.doesNotMatch(html, /phone number/i);

  // Subpaths /castles, /devices, /security all work for owner; unknown subpath returns 404.
  for (const sec of ['castles', 'devices', 'security']) {
    const r = await userHub({ request: req(`https://castle.dogs.red/u/alice/${sec}`, { headers: { Cookie: aliceCookie } }), env, params: { handle: 'alice', section: [sec] } });
    assert.equal(r.status, 200, sec);
  }
  const badSec = await userHub({ request: req('https://castle.dogs.red/u/alice/nope', { headers: { Cookie: aliceCookie } }), env, params: { handle: 'alice', section: ['nope'] } });
  assert.equal(badSec.status, 404);
});

test('handle change creates a 30-day 301 redirect for the signed-in owner only and frees after 30 days', async () => {
  const db = makeD1();
  const baseAt = Math.floor(Date.now() / 1000);
  const env = makeEnv(db);
  const alice = await addPerson(db, { id: 'p_alice', name: 'Alice', handle: 'oldalice' });
  const bob = await addPerson(db, { id: 'p_bob', name: 'Bob', handle: 'bob' });

  const updated = await syncHandle(db, alice.id, 'oldalice', 'newalice', baseAt);
  assert.equal(updated, 'newalice');

  const aliceCookie = (await startSession(env, alice.id)).cookie.split(';')[0];
  const bobCookie = (await startSession(env, bob.id)).cookie.split(';')[0];

  // Owner visiting old handle gets 301 to new handle (preserving section).
  const ownerRedir = await userHub({
    request: req('https://castle.dogs.red/u/oldalice/devices', { headers: { Cookie: aliceCookie } }),
    env,
    params: { handle: 'oldalice', section: ['devices'] },
  });
  assert.equal(ownerRedir.status, 301);
  assert.equal(ownerRedir.headers.get('Location'), '/u/newalice/devices');

  // Signed-out visitor and Bob STILL get 404 on oldalice (no enumeration of handle history!).
  assert.equal((await userHub({ request: req('https://castle.dogs.red/u/oldalice'), env, params: { handle: 'oldalice' } })).status, 404);
  assert.equal((await userHub({ request: req('https://castle.dogs.red/u/oldalice', { headers: { Cookie: bobCookie } }), env, params: { handle: 'oldalice' } })).status, 404);

  // While within 30 days, Bob cannot take oldalice.
  assert.equal(await syncHandle(db, bob.id, 'bob', 'oldalice', baseAt + 10 * DAY_SECONDS), 'bob');

  // After 30 days, oldalice frees up and Bob can claim it.
  assert.equal(await syncHandle(db, bob.id, 'bob', 'oldalice', baseAt + 31 * DAY_SECONDS), 'oldalice');
});

test('GET /api/door/me returns person: { id, name, handle }', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  const alice = await addPerson(db, { id: 'p_alice', name: 'Alice', handle: 'alice' });
  const { token } = await makeAppToken(env, alice.id, 'Castle Mac');

  const res = await doorApi({
    request: req('https://castle.dogs.red/api/door/me', { headers: { Authorization: `Bearer ${token}`, Origin: 'tauri://localhost' } }),
    env,
    params: { path: ['me'] },
  });
  assert.equal(res.status, 200);
  const body = await res.json();
  assert.deepEqual(body.person, { id: 'p_alice', name: 'Alice', handle: 'alice' });
});

test('a new Clerk instance (development to production) finds the same person through their Google id', async () => {
  const { personFor } = await import('../lib/door.js');
  const { makeD1 } = await import('./helpers.js');
  const db = makeD1();
  const google = [{ provider: 'google', subject: '1234567890' }];
  const first = await personFor(db, 'user_dev', { name: 'Sam', providers: 'google', handle: 'sam', earlier: google });
  assert.equal(first.fresh, true);
  const moved = await personFor(db, 'user_prod', { name: 'Sam', providers: 'google', handle: 'sam', earlier: google });
  assert.equal(moved.fresh, false);
  assert.equal(moved.id, first.id);
  const stranger = await personFor(db, 'user_other', { name: 'Sam', providers: 'password', handle: 'sam2', earlier: [] });
  assert.notEqual(stranger.id, first.id, 'a matching name or handle never carries anyone over');
});
