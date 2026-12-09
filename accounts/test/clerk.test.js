// Clerk session tokens: RS256 against the instance's keys, and nothing else gets through.

import { test, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { clerkConfig, clerkPerson, forgetKeys, verifySessionToken } from '../lib/clerk.js';
import { b64url } from '../lib/util.js';
import { FAPI, PUBLISHABLE, fakeClerkFetch, makeEnv, makeKeys, makeToken } from './helpers.js';

const env = makeEnv(null);
const keys = await makeKeys();
const other = await makeKeys(keys.kid);
const fetcher = fakeClerkFetch(keys);
const check = (token, extra = {}) => verifySessionToken(env, token, { fetcher, ...extra });

beforeEach(() => forgetKeys());

test('the Frontend API host is read out of the publishable key, test or live', () => {
  const config = clerkConfig(env);
  assert.equal(config.host, FAPI);
  assert.equal(config.issuer, `https://${FAPI}`);
  assert.equal(config.development, true);
  const live = clerkConfig({ CLERK_PUBLISHABLE_KEY: `pk_live_${Buffer.from('clerk.castle.dogs.red$').toString('base64')}`, CLERK_SECRET_KEY: 'sk_live_x' });
  assert.equal(live.host, 'clerk.castle.dogs.red');
  assert.equal(live.development, false);
  assert.equal(clerkConfig({ CLERK_PUBLISHABLE_KEY: PUBLISHABLE }), null, 'no secret key, no sign-in');
  assert.equal(clerkConfig({ CLERK_PUBLISHABLE_KEY: `pk_test_${Buffer.from('evil.example/x$').toString('base64')}`, CLERK_SECRET_KEY: 'x' }), null, 'a host with a path is refused');
  assert.equal(clerkConfig({ CLERK_PUBLISHABLE_KEY: `pk_test_${Buffer.from(FAPI).toString('base64')}`, CLERK_SECRET_KEY: 'x' }), null, 'no trailing $');
});

test('a good token passes for castle.dogs.red and transition c.dogs.red', async () => {
  assert.deepEqual(await check(await makeToken(keys, { azp: 'https://castle.dogs.red' })), { ok: true, subject: 'user_test1', session: 'sess_1' });
  assert.deepEqual(await check(await makeToken(keys, { azp: 'https://c.dogs.red' })), { ok: true, subject: 'user_test1', session: 'sess_1' });
});

test('the keys are fetched once and kept', async () => {
  const counting = fakeClerkFetch(keys);
  await verifySessionToken(env, await makeToken(keys), { fetcher: counting });
  await verifySessionToken(env, await makeToken(keys), { fetcher: counting });
  assert.equal(counting.calls.length, 1);
});

test('a token from another issuer, for another site, or out of its time is refused', async () => {
  const at = Math.floor(Date.now() / 1000);
  const cases = [
    [{ iss: 'https://evil.clerk.accounts.dev' }, /another issuer/],
    [{ azp: 'https://evil.example' }, /another site/],
    [{ azp: undefined }, /another site/],
    [{ exp: at - 60 }, /expired/],
    [{ exp: undefined }, /expired/],
    [{ nbf: at + 120 }, /not valid yet/],
    [{ iat: at + 120 }, /future/],
    [{ sts: 'pending' }, /not finished/],
    [{ sub: '../users/x' }, /names no one/],
    [{ sub: 42 }, /names no one/],
  ];
  for (const [claims, why] of cases) {
    const said = await check(await makeToken(keys, claims));
    assert.equal(said.ok, false, JSON.stringify(claims));
    assert.match(said.why, why);
  }
});

test('algorithm confusion: none, HS256 and a header without a key id never reach a key', async () => {
  const good = await makeToken(keys);
  const [, payload] = good.split('.');
  const head = (h) => b64url(new TextEncoder().encode(JSON.stringify(h)));
  assert.equal((await check(`${head({ alg: 'none', kid: keys.kid })}.${payload}.`)).ok, false);
  assert.equal((await check(`${head({ alg: 'none', kid: keys.kid })}.${payload}.AAAA`)).ok, false);
  const secret = await crypto.subtle.importKey('raw', new TextEncoder().encode(JSON.stringify(keys.jwks.keys[0])), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  const h = head({ alg: 'HS256', kid: keys.kid });
  const mac = b64url(await crypto.subtle.sign('HMAC', secret, new TextEncoder().encode(`${h}.${payload}`)));
  const said = await check(`${h}.${payload}.${mac}`);
  assert.equal(said.ok, false);
  assert.match(said.why, /not signed the way/);
  assert.equal((await check(`${head({ alg: 'RS256' })}.${payload}.${good.split('.')[2]}`)).ok, false);
});

test('a changed payload, another key with the same id, or an unknown key id is refused', async () => {
  const good = await makeToken(keys);
  const [h, , s] = good.split('.');
  const forged = b64url(new TextEncoder().encode(JSON.stringify({ iss: `https://${FAPI}`, sub: 'user_admin', azp: 'https://castle.dogs.red', exp: 9999999999 })));
  assert.match((await check(`${h}.${forged}.${s}`)).why, /bad signature/);
  assert.match((await check(await makeToken(other))).why, /bad signature/);
  assert.match((await check(await makeToken(keys, {}, { kid: 'ins_unknown' }))).why, /does not know/);
});

test('malformed tokens are refused without throwing', async () => {
  for (const token of ['', 'a.b', 'a.b.c.d', 'x'.repeat(9000), '!!.??.##', null, 42]) {
    assert.equal((await check(token)).ok, false);
  }
});

test('when the keys cannot be read, sign-in fails closed', async () => {
  const down = async () => new Response('down', { status: 503 });
  const said = await verifySessionToken(env, await makeToken(keys), { fetcher: down });
  assert.equal(said.ok, false);
});

test('what is kept of a Clerk user: a real name, lowercase handle, and ways in — never an email address', async () => {
  const config = clerkConfig(env);
  const users = {
    user_a: { id: 'user_a', first_name: 'Sam', last_name: 'Doe', username: 'SamDoe', email_addresses: [{ email_address: 'sam@example.com' }], external_accounts: [{ provider: 'oauth_google', provider_user_id: '1234567890', verification: { status: 'verified' } }] },
    user_b: { id: 'user_b', first_name: null, last_name: null, username: 'Sam99', password_enabled: true, email_addresses: [{ email_address: 'b@example.com' }], external_accounts: [] },
    user_c: { id: 'user_c', first_name: 'bad@example.com', email_addresses: [{ email_address: 'c@example.com' }] },
    user_d: { id: 'user_d', username: 'alex_d', external_accounts: [{ provider: 'oauth_facebook', first_name: 'Alex', last_name: '', provider_user_id: '99', verification: { status: 'verified' } }, { provider: 'oauth_google', provider_user_id: 'g1', verification: { status: 'unverified' } }] },
  };
  const f = fakeClerkFetch(keys, users);
  assert.deepEqual(await clerkPerson(config, 'user_a', { fetcher: f }), { name: 'Sam Doe', nameFrom: 'name', handle: 'samdoe', providers: 'google', earlier: [{ provider: 'google', subject: '1234567890' }] });
  const b = await clerkPerson(config, 'user_b', { fetcher: f });
  assert.deepEqual(b, { name: 'Sam99', nameFrom: 'username', handle: 'sam99', providers: 'password', earlier: [] });
  assert.deepEqual(await clerkPerson(config, 'user_c', { fetcher: f }), { name: '', nameFrom: '', handle: '', providers: '', earlier: [] });
  assert.deepEqual(await clerkPerson(config, 'user_d', { fetcher: f }), { name: 'Alex', nameFrom: 'name', handle: 'alex_d', providers: 'facebook,google', earlier: [] });
  assert.equal(await clerkPerson(config, 'user_missing', { fetcher: f }), null);
  assert.equal(await clerkPerson(config, 'bad/../id', { fetcher: f }), null);
  assert.ok(!JSON.stringify(b).includes('@'));
});
