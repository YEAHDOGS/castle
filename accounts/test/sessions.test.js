// Tight Durable Object SessionStore tests: browser session idle (12h), absolute (7d),
// hourly rotation, privilege-change rotation, single revoke & end-all; app token idle (14d),
// absolute (30d), and rotation on POST /api/door/enter; device codes (10m, 1 use),
// claim codes (10m, 1 use), ticket nonces (1 use), and SHA-256-only storage.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  APP_IDLE_SECONDS,
  APP_MAX_SECONDS,
  BROWSER_IDLE_SECONDS,
  BROWSER_MAX_SECONDS,
  BROWSER_ROTATE_SECONDS,
  CLAIM_SECONDS,
  DEVICE_SECONDS,
} from '../edge/worker.js';
import {
  approveDevice,
  consumeNonce,
  listPersonSessions,
  makeLink,
  makeToken as makeAppToken,
  pollDevice,
  revokeAllSessions,
  revokeBrowserSession,
  sessionState,
  startDevice,
  startSession,
  tokenState,
} from '../lib/sessions.js';
import { doorApi } from '../lib/api.js';
import { addCastle, addPerson, extractCookie, makeD1, makeEnv, req, ticketClaims } from './helpers.js';

const BASE_TIME = 1_800_000_000;

test('browser sessions enforce 12h idle, 7d absolute, 1h rotation, and store only SHA-256 hashes', async () => {
  const db = makeD1();
  const env = makeEnv(db, { __TEST_NOW: BASE_TIME });
  const person = await addPerson(db, { id: 'p_alice', name: 'Alice', handle: 'alice' });

  const started = await startSession(env, person.id, req('https://castle.dogs.red/account', { headers: { 'User-Agent': 'Mozilla/5.0 (iPhone) Safari/604.1' } }));
  const initialCookie = started.cookie.split(';')[0];
  const rawSecret = decodeURIComponent(initialCookie.split('=')[1]);

  // Verify raw secret is NEVER stored in either DO SQLite database (only its SHA-256 hash).
  for (const [, doDb] of env.EDGE.sessions.dbs) {
    const browserRows = doDb.prepare('SELECT hash FROM browser_sessions').all();
    const mapRows = doDb.prepare('SELECT hash FROM token_map').all();
    for (const row of [...browserRows, ...mapRows]) {
      assert.notEqual(row.hash, rawSecret);
      assert.match(row.hash, /^[0-9a-f]{64}$/);
    }
  }

  // Within 1 hour: valid, no rotation yet.
  env.__TEST_NOW = BASE_TIME + 1800;
  const s1 = await sessionState(env, db, req('https://castle.dogs.red/account', { headers: { Cookie: initialCookie } }));
  assert.equal(s1?.person.id, person.id);
  assert.equal(s1?.rotatedCookie, null);

  // At 1 hour of use: automatically rotates secret and immediately revokes old cookie.
  env.__TEST_NOW = BASE_TIME + BROWSER_ROTATE_SECONDS;
  const s2 = await sessionState(env, db, req('https://castle.dogs.red/account', { headers: { Cookie: initialCookie } }));
  assert.equal(s2?.person.id, person.id);
  assert.ok(s2?.rotatedCookie, 'should rotate after 1h of use');
  const rotatedCookie = s2.rotatedCookie.split(';')[0];
  assert.notEqual(rotatedCookie, initialCookie);

  // Old secret is dead immediately.
  const stale = await sessionState(env, db, req('https://castle.dogs.red/account', { headers: { Cookie: initialCookie } }));
  assert.equal(stale, null);

  // New secret works; idle for 12h expires it.
  env.__TEST_NOW = BASE_TIME + BROWSER_ROTATE_SECONDS + BROWSER_IDLE_SECONDS;
  const idleExpired = await sessionState(env, db, req('https://castle.dogs.red/account', { headers: { Cookie: rotatedCookie } }));
  assert.equal(idleExpired, null);

  // Absolute 7d cap expires even with continuous activity every 6 hours.
  env.__TEST_NOW = BASE_TIME;
  let active = (await startSession(env, person.id)).cookie.split(';')[0];
  for (let step = 1; step <= 27; step++) {
    env.__TEST_NOW = BASE_TIME + step * 6 * 3600;
    const res = await sessionState(env, db, req('https://castle.dogs.red/account', { headers: { Cookie: active } }));
    assert.ok(res, `expected alive at step ${step}`);
    if (res.rotatedCookie) active = res.rotatedCookie.split(';')[0];
  }
  env.__TEST_NOW = BASE_TIME + BROWSER_MAX_SECONDS;
  const absExpired = await sessionState(env, db, req('https://castle.dogs.red/account', { headers: { Cookie: active } }));
  assert.equal(absExpired, null);
});

test('single-session revoke and "end all sessions" take effect immediately', async () => {
  const db = makeD1();
  const env = makeEnv(db, { __TEST_NOW: BASE_TIME });
  const person = await addPerson(db, { id: 'p_bob', name: 'Bob', handle: 'bob' });

  const sA = await startSession(env, person.id);
  const sB = await startSession(env, person.id);
  const appTok = await makeAppToken(env, person.id, 'MacBook Castle');

  const listed = await listPersonSessions(env, person.id);
  assert.equal(listed.sessions.length, 2);
  assert.equal(listed.tokens.length, 1);

  // Single-session revoke kills sA but leaves sB alive.
  const revokedOne = await revokeBrowserSession(env, person.id, sA.id);
  assert.equal(revokedOne, true);
  assert.equal(await sessionState(env, db, req('https://castle.dogs.red/account', { headers: { Cookie: sA.cookie.split(';')[0] } })), null);
  assert.equal((await sessionState(env, db, req('https://castle.dogs.red/account', { headers: { Cookie: sB.cookie.split(';')[0] } })))?.person.id, person.id);

  // End-all revokes remaining browser session AND app token atomically.
  const all = await revokeAllSessions(env, person.id);
  assert.equal(all.revokedSessions, 1);
  assert.equal(all.revokedTokens, 1);
  assert.equal(await sessionState(env, db, req('https://castle.dogs.red/account', { headers: { Cookie: sB.cookie.split(';')[0] } })), null);
  assert.equal(await tokenState(env, db, req('https://castle.dogs.red/api/door/me', { headers: { Authorization: `Bearer ${appTok.token}` } })), null);
});

test('app tokens enforce 14d idle, 30d absolute, and rotate on POST /api/door/enter', async () => {
  const db = makeD1();
  const env = makeEnv(db, { __TEST_NOW: BASE_TIME });
  const person = await addPerson(db, { id: 'p_carol', name: 'Carol', handle: 'carol' });
  await addCastle(db, 'home', 'Home');
  await db.prepare("INSERT INTO members (castle, person, status, role, asked) VALUES ('home', ?, 'approved', 'member', ?)").bind(person.id, BASE_TIME).run();

  const { token: t1 } = await makeAppToken(env, person.id, 'iPhone App');

  // POST /api/door/enter returns canonical door URL, app ticket, and rotated token.
  const res = await doorApi({
    request: req('https://castle.dogs.red/api/door/enter', {
      method: 'POST',
      headers: { Authorization: `Bearer ${t1}`, Origin: 'tauri://localhost' },
      body: { castle: 'home' },
    }),
    env,
    params: { path: ['enter'] },
  });
  assert.equal(res.status, 200);
  const body = await res.json();
  assert.equal(body.door, 'https://home.box.dogs.red/home');
  assert.equal(ticketClaims(body.ticket).a, 'app');
  assert.ok(body.token && body.token !== t1, 'app token must rotate on POST enter');

  // Old app token is immediately refused.
  const oldUse = await doorApi({
    request: req('https://castle.dogs.red/api/door/me', { headers: { Authorization: `Bearer ${t1}`, Origin: 'tauri://localhost' } }),
    env,
    params: { path: ['me'] },
  });
  assert.equal(oldUse.status, 401);

  // New rotated token works, then expires after 14 days idle.
  const newUse = await doorApi({
    request: req('https://castle.dogs.red/api/door/me', { headers: { Authorization: `Bearer ${body.token}`, Origin: 'tauri://localhost' } }),
    env,
    params: { path: ['me'] },
  });
  assert.equal(newUse.status, 200);

  env.__TEST_NOW = BASE_TIME + APP_IDLE_SECONDS;
  assert.equal(await tokenState(env, db, req('https://castle.dogs.red/api/door/me', { headers: { Authorization: `Bearer ${body.token}` } })), null);

  // Absolute 30d cap expires even with activity every 10 days.
  env.__TEST_NOW = BASE_TIME;
  const { token: t2 } = await makeAppToken(env, person.id, 'Desktop App');
  env.__TEST_NOW = BASE_TIME + 10 * 86400;
  assert.ok(await tokenState(env, db, req('https://castle.dogs.red/api/door/me', { headers: { Authorization: `Bearer ${t2}` } })));
  env.__TEST_NOW = BASE_TIME + 20 * 86400;
  assert.ok(await tokenState(env, db, req('https://castle.dogs.red/api/door/me', { headers: { Authorization: `Bearer ${t2}` } })));
  env.__TEST_NOW = BASE_TIME + APP_MAX_SECONDS;
  assert.equal(await tokenState(env, db, req('https://castle.dogs.red/api/door/me', { headers: { Authorization: `Bearer ${t2}` } })), null);
});

test('device codes (10m, 1 use), claim codes (10m, 1 use + privilege-change rotation), and nonces (1 use)', async () => {
  const db = makeD1();
  const env = makeEnv(db, { __TEST_NOW: BASE_TIME });
  const person = await addPerson(db, { id: 'p_dan', name: 'Dan', handle: 'dan' });
  await addCastle(db, 'home', 'Home');

  // Device flow: pending -> approved -> 1-use exchange -> expired on replay.
  const dev = await startDevice(env, 'Living Room TV');
  assert.equal((await pollDevice(env, db, dev.deviceCode)).status, 'pending');
  const approved = await approveDevice(env, dev.userCode, person.id);
  assert.equal(approved?.name, 'Living Room TV');
  const firstPoll = await pollDevice(env, db, dev.deviceCode);
  assert.equal(firstPoll.status, 'approved');
  assert.ok(firstPoll.token);
  assert.equal(firstPoll.person.handle, 'dan');
  assert.equal((await pollDevice(env, db, dev.deviceCode)).status, 'expired', 'device code must be 1-use');

  // Expired device code after 10 minutes.
  const dev2 = await startDevice(env, 'Old TV');
  env.__TEST_NOW = BASE_TIME + DEVICE_SECONDS;
  assert.equal((await pollDevice(env, db, dev2.deviceCode)).status, 'expired');

  // Claim code: rotates browser session cookie on privilege change and is 1-use.
  env.__TEST_NOW = BASE_TIME;
  const started = await startSession(env, person.id);
  const oldCookie = started.cookie.split(';')[0];
  const code = await makeLink(env, 'home');
  const claimRes = await doorApi({
    request: req('https://castle.dogs.red/api/door/claim', {
      method: 'POST',
      headers: { Cookie: oldCookie, Origin: 'https://castle.dogs.red' },
      body: { code },
    }),
    env,
    params: { path: ['claim'] },
  });
  assert.equal(claimRes.status, 200);
  const rotatedCookie = extractCookie(claimRes);
  assert.ok(rotatedCookie && rotatedCookie !== oldCookie, 'POST /api/door/claim must rotate session cookie');
  assert.equal(await sessionState(env, db, req('https://castle.dogs.red/account', { headers: { Cookie: oldCookie } })), null);

  // Reusing the same claim code fails (410).
  const replayClaim = await doorApi({
    request: req('https://castle.dogs.red/api/door/claim', {
      method: 'POST',
      headers: { Cookie: rotatedCookie, Origin: 'https://castle.dogs.red' },
      body: { code },
    }),
    env,
    params: { path: ['claim'] },
  });
  assert.equal(replayClaim.status, 410);

  // Claim code expires after 10 minutes.
  const code2 = await makeLink(env, 'home');
  env.__TEST_NOW = BASE_TIME + CLAIM_SECONDS;
  const expiredClaim = await doorApi({
    request: req('https://castle.dogs.red/api/door/claim', {
      method: 'POST',
      headers: { Cookie: rotatedCookie, Origin: 'https://castle.dogs.red' },
      body: { code: code2 },
    }),
    env,
    params: { path: ['claim'] },
  });
  assert.equal(expiredClaim.status, 410);

  // Ticket nonce is strictly 1-use.
  env.__TEST_NOW = BASE_TIME;
  assert.equal(await consumeNonce(env, 'ticket', 'nonce_abc', BASE_TIME + 60), true);
  assert.equal(await consumeNonce(env, 'ticket', 'nonce_abc', BASE_TIME + 60), false);
});

test('POST /api/door/sessions/revoke and /api/door/sessions/revoke-all work over HTTP', async () => {
  const db = makeD1();
  const env = makeEnv(db, { __TEST_NOW: BASE_TIME });
  const person = await addPerson(db, { id: 'p_erin', name: 'Erin', handle: 'erin' });

  const s1 = await startSession(env, person.id);
  const s2 = await startSession(env, person.id);
  const c1 = s1.cookie.split(';')[0];
  const c2 = s2.cookie.split(';')[0];
  const tok = await makeAppToken(env, person.id, 'Erin Tablet');

  // Revoke s2 using s1's cookie -> s2 dies, s1 stays alive.
  const revOne = await doorApi({
    request: req('https://castle.dogs.red/api/door/sessions/revoke', {
      method: 'POST',
      headers: { Cookie: c1, Origin: 'https://castle.dogs.red' },
      body: { id: s2.id },
    }),
    env,
    params: { path: ['sessions', 'revoke'] },
  });
  assert.equal(revOne.status, 200);
  assert.equal(await sessionState(env, db, req('https://castle.dogs.red/account', { headers: { Cookie: c2 } })), null);
  assert.ok(await sessionState(env, db, req('https://castle.dogs.red/account', { headers: { Cookie: c1 } })));

  // Revoke all using s1's cookie -> kills s1 AND app token, clears cookie.
  const revAll = await doorApi({
    request: req('https://castle.dogs.red/api/door/sessions/revoke-all', {
      method: 'POST',
      headers: { Cookie: c1, Origin: 'https://castle.dogs.red' },
      body: {},
    }),
    env,
    params: { path: ['sessions', 'revoke-all'] },
  });
  assert.equal(revAll.status, 200);
  const body = await revAll.json();
  assert.equal(body.revokedSessions, 1);
  assert.equal(body.revokedTokens, 1);
  assert.match(revAll.headers.get('Set-Cookie') || '', /Max-Age=0/);
  assert.equal(await sessionState(env, db, req('https://castle.dogs.red/account', { headers: { Cookie: c1 } })), null);
  assert.equal(await tokenState(env, db, req('https://castle.dogs.red/api/door/me', { headers: { Authorization: `Bearer ${tok.token}` } })), null);
});
