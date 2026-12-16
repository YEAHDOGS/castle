// The device's signatures, checked the way the box checks them (castled/src/door/devices.rs):
// run with `node --test src/lib/device-key.test.js`.

import test from 'node:test';
import assert from 'node:assert/strict';
import { webcrypto } from 'node:crypto';
import { proveDevice, requestProof, doorFetch, deviceCode, LEGACY } from './device-key.js';

const BASE = 'https://castle.dogs.red/home';
const utf8 = (text) => new TextEncoder().encode(text);
const hex = (bytes) => Array.from(new Uint8Array(bytes), (b) => b.toString(16).padStart(2, '0')).join('');
const unhex = (text) => Uint8Array.from(text.match(/../g).map((pair) => parseInt(pair, 16)));
const sha256 = async (bytes) => hex(await webcrypto.subtle.digest('SHA-256', bytes));

/** A device's key as device-key.js hands it out, and a check of what it signed. */
async function device() {
  const pair = await webcrypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign', 'verify']);
  const key = {
    publicKey: hex(await webcrypto.subtle.exportKey('raw', pair.publicKey)),
    sign: async (bytes) => hex(await webcrypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, pair.privateKey, bytes)),
  };
  const signed = (signature, text) => webcrypto.subtle.verify({ name: 'ECDSA', hash: 'SHA-256' }, pair.publicKey, unhex(signature), utf8(text));
  return { key, signed };
}

function memory(seed = {}) {
  const kept = new Map(Object.entries(seed));
  return { kept, read: async (name) => kept.get(name), write: async (name, value) => void kept.set(name, value) };
}

test('the key is 65 bytes and a signature 64, in lowercase hex, as the box expects', async () => {
  const { key } = await device();
  assert.match(key.publicKey, /^04[0-9a-f]{128}$/);
  assert.match(await key.sign(utf8('x')), /^[0-9a-f]{128}$/);
  assert.match(await deviceCode(key), /^[0-9A-HJKMNP-TV-Z]{4}(-[0-9A-HJKMNP-TV-Z]{4}){3}$/);
  // 80 bits, the same as the box's (castled/src/door/devices.rs code_of_matches_the_apps).
  assert.equal(await deviceCode({ publicKey: '04' + '11'.repeat(32) + '22'.repeat(32) }), 'TTB2-Y6AE-YD1E-16NJ');
});

test('a sign-in signs the castle, the mode, the ticket and the challenge', async () => {
  const { key, signed } = await device();
  const sent = [];
  const nonce = 'ab'.repeat(32);
  const post = async (path, body) => {
    sent.push([path, body]);
    return path === '/enter' ? { nonce } : { sessionId: 's1', session: 'secret' };
  };
  const answer = await proveDevice(BASE, { mode: 'app', t: 'ticket.sig', device: 'Castle app on Windows' }, post, async () => key);
  assert.equal(answer.sessionId, 's1');
  assert.deepEqual(sent[0], ['/enter', { mode: 'app', t: 'ticket.sig', device: 'Castle app on Windows', publicKey: key.publicKey }]);
  const [, proof] = sent[1];
  assert.equal(proof.nonce, nonce);
  const text = ['castle-device-v1', 'home', 'app', await sha256(utf8('ticket.sig')), key.publicKey, nonce].join('\n');
  assert.equal(await signed(proof.signature, text), true);
});

test('a device nobody allowed waits, with a code to compare, and gets no session', async () => {
  const { key } = await device();
  const post = async (path) => (path === '/enter' ? { nonce: 'cd'.repeat(32) } : { pending: true });
  assert.deepEqual(await proveDevice(BASE, { mode: 'browser', t: 't' }, post, async () => key), { pending: true, code: await deviceCode(key) });
  await assert.rejects(proveDevice(BASE, { mode: 'app', t: 't' }, async () => ({ nonce: 'short' }), async () => key));
  await assert.rejects(proveDevice(BASE, { mode: 'app', t: 't' }, async (path) => (path === '/enter' ? { nonce: 'cd'.repeat(32) } : {}), async () => key));
});

test('a call is signed over its session, time, method, address and body', async () => {
  const { key, signed } = await device();
  const body = JSON.stringify({ id: 'Shared/a b.txt' });
  const proof = await requestProof(key, 's1', `${BASE}/api/v1/delete?x=1&y=a%20b`, 'post', body, 1_800_000_000);
  const [at, nonce, digest, signature] = proof.split('.');
  assert.equal(at, '1800000000');
  assert.match(nonce, /^[0-9a-f]{32}$/);
  assert.equal(digest, await sha256(utf8(body)));
  const text = ['castle-request-v1', 's1', at, nonce, 'POST', '/home/api/v1/delete?x=1&y=a%20b', digest].join('\n');
  assert.equal(await signed(signature, text), true);
  // No body is the hash of nothing; bytes and blobs hash as they are sent.
  const empty = (await requestProof(key, 's1', `${BASE}/api/v1/me`, 'GET')).split('.')[2];
  assert.equal(empty, await sha256(new Uint8Array()));
  const bytes = new Uint8Array([1, 2, 3]);
  assert.equal((await requestProof(key, 's1', `${BASE}/api/v1/upload`, 'PUT', bytes)).split('.')[2], await sha256(bytes));
  assert.equal((await requestProof(key, 's1', `${BASE}/api/v1/upload`, 'PUT', new Blob([bytes]))).split('.')[2], await sha256(bytes));
  await assert.rejects(requestProof(key, 's1', `${BASE}/api/v1/upload`, 'PUT', { not: 'sendable' }));
  // Two proofs of one call differ: each is good once.
  assert.notEqual(await requestProof(key, 's1', `${BASE}/api/v1/me`, 'GET'), await requestProof(key, 's1', `${BASE}/api/v1/me`, 'GET'));
});

test('doorFetch adds the proof for the session the call carries', async () => {
  const { key, signed } = await device();
  const slot = `session:${BASE}:${await sha256(utf8('bearer-1'))}`;
  const store = memory({ [slot]: 's1' });
  const seen = [];
  const fetcher = async (url, init) => {
    seen.push({ url, headers: new Headers(init.headers) });
    return new Response('{}', { status: 200 });
  };
  const res = await doorFetch(BASE, `${BASE}/api/v1/me`, { headers: { Authorization: 'Bearer bearer-1' } }, fetcher, { getKey: async () => key, store });
  assert.equal(res.status, 200);
  const [at, nonce, digest, signature] = seen[0].headers.get('Castle-Proof').split('.');
  assert.equal(await signed(signature, ['castle-request-v1', 's1', at, nonce, 'GET', '/home/api/v1/me', digest].join('\n')), true);
  assert.equal(seen[0].headers.get('Authorization'), 'Bearer bearer-1');
});

test('a wrong clock is put right by the castle, once', async () => {
  const { key } = await device();
  const store = memory({ [`session:${BASE}:cookie`]: 's2' });
  const boxTime = Math.floor(Date.now() / 1000) + 3600;
  const times = [];
  const fetcher = async (url, init) => {
    const at = Number(new Headers(init.headers).get('Castle-Proof').split('.')[0]);
    times.push(at);
    if (Math.abs(at - boxTime) > 300) return new Response('{}', { status: 401, headers: { 'X-Castle-Time': String(boxTime) } });
    return new Response('{}', { status: 200 });
  };
  const deps = { getKey: async () => key, store };
  assert.equal((await doorFetch(BASE, `${BASE}/api/v1/list`, { credentials: 'same-origin' }, fetcher, deps)).status, 200);
  assert.equal(times.length, 2);
  // The next call starts from the castle's time: no second try.
  assert.equal((await doorFetch(BASE, `${BASE}/api/v1/list`, {}, fetcher, deps)).status, 200);
  assert.equal(times.length, 3);
  // A plain 401 (signed out) is handed back as it is.
  const out = await doorFetch(BASE, `${BASE}/api/v1/list`, {}, async () => new Response('{}', { status: 401 }), deps);
  assert.equal(out.status, 401);
});

test('a session from before keeps its device once; one that cannot is signed out', async () => {
  const { key } = await device();
  const store = memory();
  const calls = [];
  const fetcher = async (url, init) => {
    calls.push(url.replace(BASE, ''));
    if (url.endsWith('/api/v1/enter')) {
      assert.deepEqual(JSON.parse(init.body), { mode: 'migrate', publicKey: key.publicKey });
      assert.equal(new Headers(init.headers).get('Authorization'), 'Bearer old-session');
      return new Response(JSON.stringify({ nonce: 'ef'.repeat(32) }), { status: 200 });
    }
    if (url.endsWith('/api/v1/prove')) return new Response(JSON.stringify({ sessionId: 'old-id' }), { status: 200 });
    return new Response('{}', { status: 200 });
  };
  const deps = { getKey: async () => key, store };
  const init = { headers: { Authorization: 'Bearer old-session' } };
  assert.equal((await doorFetch(BASE, `${BASE}/api/v1/me`, init, fetcher, deps)).status, 200);
  assert.equal((await doorFetch(BASE, `${BASE}/api/v1/me`, init, fetcher, deps)).status, 200);
  assert.deepEqual(calls, ['/api/v1/enter', '/api/v1/prove', '/api/v1/me', '/api/v1/me']);
  assert.equal([...store.kept.values()][0], 'old-id');
  // An Owner's old session is refused at /enter: the app sees a session that ended.
  const refused = async () => new Response('{}', { status: 403 });
  const res = await doorFetch(BASE, `${BASE}/api/v1/me`, { headers: { Authorization: 'Bearer owner-old' } }, refused, { getKey: async () => key, store: memory() });
  assert.equal(res.status, 401);
});

test('a castle whose box is not updated yet still opens, and switches by itself when it is', async () => {
  const { key } = await device();
  // The old box answers an app's ticket with the session itself: no challenge, no proof.
  const old = async (path) => (path === '/enter' ? { session: 'old-bearer', person: { id: 'ada', name: 'Ada' }, castle: 'home' } : assert.fail('an old box is not asked to prove'));
  const answer = await proveDevice(BASE, { mode: 'app', t: 'ticket.sig' }, old, async () => key);
  assert.equal(answer.sessionId, LEGACY);
  assert.equal(answer.session, 'old-bearer');
  // Its calls go as they always did, unsigned.
  const slot = `session:${BASE}:${await sha256(utf8('old-bearer'))}`;
  const store = memory({ [slot]: LEGACY });
  const deps = { getKey: async () => key, store };
  const init = { headers: { Authorization: 'Bearer old-bearer' } };
  let updated = false;
  const seen = [];
  const fetcher = async (url, sent) => {
    const headers = new Headers(sent.headers);
    seen.push([url.replace(BASE, ''), headers.has('Castle-Proof')]);
    if (!updated) return new Response('{}', { status: 200 });
    // The updated box: device approval, and this member's old session keeps its device once.
    const says = { 'X-Castle-Devices': '1' };
    if (url.endsWith('/api/v1/enter')) return new Response(JSON.stringify({ nonce: '12'.repeat(32) }), { status: 200, headers: says });
    if (url.endsWith('/api/v1/prove')) return new Response(JSON.stringify({ sessionId: 'sid-9' }), { status: 200, headers: says });
    return new Response('{}', { status: headers.has('Castle-Proof') ? 200 : 401, headers: says });
  };
  assert.equal((await doorFetch(BASE, `${BASE}/api/v1/me`, init, fetcher, deps)).status, 200);
  assert.deepEqual(seen, [['/api/v1/me', false]]);
  updated = true;
  assert.equal((await doorFetch(BASE, `${BASE}/api/v1/me`, init, fetcher, deps)).status, 200);
  assert.deepEqual(seen.slice(1), [['/api/v1/me', false], ['/api/v1/enter', false], ['/api/v1/prove', false], ['/api/v1/me', true]]);
  assert.equal(store.kept.get(slot), 'sid-9');
  // An old box that says signed out (no header) is believed: nothing is tried.
  const gone = memory({ [slot]: LEGACY });
  const out = await doorFetch(BASE, `${BASE}/api/v1/me`, init, async () => new Response('{}', { status: 401 }), { getKey: async () => key, store: gone });
  assert.equal(out.status, 401);
  assert.equal(gone.kept.get(slot), LEGACY);
});
