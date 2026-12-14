// Canonical host 301 redirects (c.dogs.red -> castle.dogs.red) and castle-name validation
// (4..=30 chars, lowercase ASCII [a-z0-9-], spaces -> hyphens, no leading/trailing/consecutive
// hyphens, reserved path segments, and D1 reserved table).

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { isAllowedCastleName, isReservedCastleName, normalizeCastleName, validCastleName } from '../lib/util.js';
import { updateCastle } from '../lib/door.js';
import { account, canonicalMiddleware, castleDoorProxy, castleHome, castleInvite, home, userHub } from '../lib/routes.js';
import { doorApi } from '../lib/api.js';
import { addCastle, makeD1, makeEnv, nextFn, req } from './helpers.js';

test('castle-name normalization converts spaces to hyphens and lowercases', () => {
  assert.equal(normalizeCastleName('My Family Castle'), 'my-family-castle');
  assert.equal(normalizeCastleName('  Lake   House  '), 'lake-house');
  assert.equal(normalizeCastleName('Home'), 'home');
  assert.equal(validCastleName(normalizeCastleName('My Family Castle')), true);
  assert.equal(validCastleName(normalizeCastleName('my--castle')), false);
});

test('castle-name validation enforces 4..=30 chars, lowercase [a-z0-9-], and hyphen rules', () => {
  for (const good of ['home', 'a1b2', 'lake-house', 'north-99-box', 'a'.repeat(30), 'ab-cd-ef']) {
    assert.equal(validCastleName(good), true, `expected valid: ${good}`);
    assert.equal(isAllowedCastleName(good), true, `expected allowed: ${good}`);
  }
  const bad = [
    '',
    'abc', // 3 chars (too short)
    'a'.repeat(31), // 31 chars (too long)
    'Home', // uppercase
    '-home', // leading hyphen
    'home-', // trailing hyphen
    'my--home', // consecutive hyphens
    'my_home', // underscore not allowed
    'my.home', // dot not allowed
    'my home', // raw space (must normalize first)
    'café', // non-ASCII
  ];
  for (const name of bad) {
    assert.equal(validCastleName(name), false, `expected invalid: ${name}`);
    assert.equal(isAllowedCastleName(name), false, `expected disallowed: ${name}`);
  }
});

test('every reserved first path segment is blocked as a castle name', () => {
  const reserved = [
    'u', 'account', 'link', 'claim', 'sso-callback', 'demo', 'api', 'assets',
    'invite', 'apps', 'static', '_', 'admin', 'login', 'signin', 'signup',
    'join', 'auth', 'settings', 'health', 'status', 'privacy', 'docs',
    'thanks', 'derp', 'cdn-cgi',
  ];
  for (const name of reserved) {
    assert.equal(isReservedCastleName(name), true, `expected reserved: ${name}`);
    assert.equal(isAllowedCastleName(name), false, `expected blocked: ${name}`);
  }
  assert.equal(isAllowedCastleName('home'), true, 'home (4 chars) must be allowed');
});

test('updateCastle blocks reserved segments and D1 reserved table entries, accepts valid names', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  await db.prepare('INSERT INTO reserved (name) VALUES (?)').bind('secret-reserved').run();

  const r1 = await updateCastle(env, db, 'admin', { title: 'Admin' });
  assert.match(r1.error, /cannot be a castle/);

  const r2 = await updateCastle(env, db, 'secret-reserved', { title: 'Reserved' });
  assert.match(r2.error, /cannot be a castle/);

  const r3 = await updateCastle(env, db, 'abc', { title: 'Short' });
  assert.match(r3.error, /cannot be a castle/);

  const ok = await updateCastle(env, db, 'home', { title: 'Home' });
  assert.equal(ok.error, undefined);
  assert.deepEqual(ok.castle, { name: 'home', title: 'Home', door: 'https://home.box.dogs.red/home' });
});

test('c.dogs.red/<anything> 301-redirects to https://castle.dogs.red/<same path and query>', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  await addCastle(db, 'home', 'Home');

  const cases = [
    ['https://c.dogs.red/', 'https://castle.dogs.red/', (r) => home({ request: r, env, next: nextFn })],
    ['https://c.dogs.red/account?provider=google', 'https://castle.dogs.red/account?provider=google', (r) => account({ request: r, env })],
    ['https://c.dogs.red/u/samdoe/devices?x=1', 'https://castle.dogs.red/u/samdoe/devices?x=1', (r) => userHub({ request: r, env, params: { handle: 'samdoe', section: ['devices'] } })],
    ['https://c.dogs.red/home?foo=bar', 'https://castle.dogs.red/home?foo=bar', (r) => castleHome({ request: r, env, params: { name: 'home' }, next: nextFn })],
    ['https://c.dogs.red/home/invite?k=abc123', 'https://castle.dogs.red/home/invite?k=abc123', (r) => castleInvite({ request: r, env, params: { name: 'home' }, next: nextFn })],
    ['https://c.dogs.red/home/apps/money24/desk?a=1', 'https://castle.dogs.red/home/apps/money24/desk?a=1', (r) => castleDoorProxy({ request: r, env, params: { name: 'home', path: ['apps', 'money24', 'desk'] }, next: nextFn })],
    ['https://c.dogs.red/api/door/me', 'https://castle.dogs.red/api/door/me', (r) => doorApi({ request: r, env, params: { path: ['me'] } })],
    ['https://c.dogs.red/anything/here?z=9', 'https://castle.dogs.red/anything/here?z=9', (r) => canonicalMiddleware({ request: r, env, next: nextFn })],
  ];

  for (const [from, to, fn] of cases) {
    const res = await fn(req(from));
    assert.equal(res.status, 301, from);
    assert.equal(res.headers.get('Location'), to, from);
  }

  // castle.dogs.red/ falls through to the static landing page.
  const landing = await home({ request: req('https://castle.dogs.red/'), env, next: nextFn });
  assert.equal(landing.status, 200);
  assert.equal(landing.headers.get('X-Static'), '1');
});
