import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  Channel,
  Sealer,
  Opener,
  SealError,
  CHANGED,
  memoryPins,
  pinFromHello,
  helloChecked,
  checkCode,
  transcript,
  sessionSecrets,
  exchangeKey,
  deviceMessage,
  codeOf,
  hex,
  unhex,
  concat,
} from './seal.js';

const subtle = globalThis.crypto.subtle;
const enc = new TextEncoder();
const dec = new TextDecoder();
const vectors = JSON.parse(readFileSync(new URL('../../../castled/src/door/seal-vectors.json', import.meta.url), 'utf8'));

test('the shared vectors: the box (Rust) and this app compute the same', async () => {
  const v = vectors;
  const th = await transcript(v.castle, unhex(v.identity), unhex(v.ce), unhex(v.cn), unhex(v.be), unhex(v.sid));
  assert.equal(hex(th), v.th);
  const { c2s, s2c } = await sessionSecrets(unhex(v.shared), th);
  assert.equal(hex(c2s), v.c2s);
  assert.equal(hex(s2c), v.s2c);
  const req = await exchangeKey(c2s, th, 'req', 1);
  const res = await exchangeKey(s2c, th, 'res', 1);
  assert.deepEqual({ key: hex(req.key), iv: hex(req.iv) }, v.req1);
  assert.deepEqual({ key: hex(res.key), iv: hex(res.iv) }, v.res1);
  assert.equal(hex(await deviceMessage(th)), v.device_message);
  assert.equal(await codeOf(unhex(v.identity)), v.code);
  // The same records, byte for byte.
  const sealer = new Sealer(req.key, req.iv);
  assert.equal(hex(await sealer.record(enc.encode('{"m":"GET","p":"/home/api/v1/hello","h":[]}'), true)), v.request_records);
  const opener = new Opener(res.key, res.iv);
  opener.push(unhex(v.response_records));
  const got = [];
  for (let r = await opener.next(); r; r = await opener.next()) got.push([dec.decode(r.data), r.last]);
  assert.deepEqual(got, [['{"s":200,"h":[]}', false], ['hello', false], ['', true]]);
  // A device signature made by the box's code checks here.
  const key = await subtle.importKey('raw', unhex(v.device.key), { name: 'ECDSA', namedCurve: 'P-256' }, false, ['verify']);
  assert.ok(await subtle.verify({ name: 'ECDSA', hash: 'SHA-256' }, key, unhex(v.device.sig), unhex(v.device_message)));
});

test('records refuse a changed byte, a swap, and anything after the last', async () => {
  const key = new Uint8Array(32).fill(7);
  const iv = new Uint8Array(12).fill(9);
  const s = new Sealer(key, iv);
  const a = await s.record(enc.encode('one'), false);
  const b = await s.record(enc.encode('two'), true);
  const open = async (bytes) => {
    const o = new Opener(key, iv);
    o.push(bytes);
    const out = [];
    for (let r = await o.next(); r; r = await o.next()) out.push(dec.decode(r.data));
    return out;
  };
  assert.deepEqual(await open(concat(a, b)), ['one', 'two']);
  const bad = concat(a, b);
  bad[10] ^= 1;
  await assert.rejects(open(bad), (e) => e instanceof SealError && e.kind === 'altered');
  await assert.rejects(open(concat(b, a)), (e) => e.kind === 'altered');
  await assert.rejects(open(concat(a, b, b)), (e) => e.kind === 'altered');
});

// ---- A pretend box, written with WebCrypto, to try the app's channel against ----

async function fakeBox({ castle = 'home' } = {}) {
  const id = await subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign', 'verify']);
  const identity = new Uint8Array(await subtle.exportKey('raw', id.publicKey));
  const box = { castle, identity, sessions: new Map(), heads: [], seen: new Set(), hellos: 0, forget: false, alter: false, old: false };
  box.fetch = async (url, init) => {
    const path = new URL(url).pathname;
    const body = init.body instanceof Blob ? new Uint8Array(await init.body.arrayBuffer()) : new Uint8Array(init.body);
    if (path.endsWith('/api/v1/seal/hello')) {
      if (box.old) return new Response('not found', { status: 404 });
      box.hellos++;
      const ce = body.subarray(1, 66);
      const cn = body.subarray(66);
      const eph = await subtle.generateKey({ name: 'ECDH', namedCurve: 'P-256' }, true, ['deriveBits']);
      const be = new Uint8Array(await subtle.exportKey('raw', eph.publicKey));
      const sid = crypto.getRandomValues(new Uint8Array(16));
      const th = await transcript(castle, identity, ce, cn, be, sid);
      const peer = await subtle.importKey('raw', ce, { name: 'ECDH', namedCurve: 'P-256' }, false, []);
      const shared = new Uint8Array(await subtle.deriveBits({ name: 'ECDH', public: peer }, eph.privateKey, 256));
      box.sessions.set(hex(sid), { th, ...(await sessionSecrets(shared, th)) });
      const sig = new Uint8Array(await subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, id.privateKey, th));
      return new Response(concat(Uint8Array.of(1), identity, be, sid, sig), { headers: { 'content-type': 'application/octet-stream' } });
    }
    const sid = hex(body.subarray(1, 17));
    const n = Number(new DataView(body.buffer, body.byteOffset + 17, 8).getBigUint64(0));
    const s = box.sessions.get(sid);
    if (!s || box.forget) {
      box.forget = false;
      box.sessions.clear();
      return new Response(JSON.stringify({ error: 'again', seal: 'again' }), { status: 409, headers: { 'x-castle-seal': 'again' } });
    }
    if (box.seen.has(`${sid}:${n}`)) return new Response('{}', { status: 403 });
    box.seen.add(`${sid}:${n}`);
    const req = await exchangeKey(s.c2s, s.th, 'req', n);
    const o = new Opener(req.key, req.iv);
    o.push(body.subarray(25));
    const head = JSON.parse(dec.decode((await o.next()).data));
    box.heads.push({ ...head, th: s.th });
    let got = 0;
    for (let r = await o.next(); r; r = await o.next()) got += r.data.length;
    const res = await exchangeKey(s.s2c, s.th, 'res', n);
    const sealer = new Sealer(res.key, res.iv);
    const text = `${head.m} ${head.p} ${got}`;
    const out = concat(Uint8Array.of(1), await sealer.record(enc.encode(JSON.stringify({ s: 200, h: [['content-type', 'text/plain']] })), false), ...(await sealer.records(enc.encode(text), true)));
    if (box.alter) out[out.length - 3] ^= 1;
    return new Response(out, { headers: { 'content-type': 'application/octet-stream' } });
  };
  return box;
}

test('a request and its answer go sealed, bodies of any size included', async () => {
  const box = await fakeBox();
  const store = memoryPins();
  const ch = new Channel({ base: 'https://castle.dogs.red/home', fetch: box.fetch, pins: store });
  const r = await ch.fetch('https://castle.dogs.red/home/api/v1/me', { headers: { Authorization: 'Bearer secret-session' } });
  assert.equal(r.status, 200);
  assert.equal(await r.text(), 'GET /home/api/v1/me 0');
  assert.deepEqual(box.heads[0].h, [['Authorization', 'Bearer secret-session']], 'the bearer travels inside');
  const big = new Blob([new Uint8Array(150_000).fill(3)]);
  assert.equal(await (await ch.fetch('/home/api/v1/upload?name=x', { method: 'PUT', body: big })).text(), 'PUT /home/api/v1/upload?name=x 150000');
  assert.equal(await (await ch.fetch('/home/api/v1/x', { method: 'POST', body: '{"a":1}' })).text(), 'POST /home/api/v1/x 7');
  assert.equal(box.hellos, 1, 'one handshake for many requests');
  await assert.rejects(ch.fetch('https://castle.dogs.red/other/api/v1/me'), /Only this castle/);
});

test('first contact through castle.dogs.red pins the key unchecked; its code checks it', async () => {
  const box = await fakeBox();
  const store = memoryPins();
  await new Channel({ base: 'https://castle.dogs.red/home', fetch: box.fetch, pins: store }).fetch('/home/api/v1/hello');
  const pin = await store.get('home');
  assert.equal(pin.key, hex(box.identity));
  assert.equal(pin.verified, false);
  assert.equal(await checkCode('home', 'WRONG-CODE-0000-0000', store), false);
  const code = await codeOf(box.identity);
  assert.equal(await checkCode('home', code.toLowerCase().replace(/-/g, ' '), store), true);
  assert.equal((await store.get('home')).verified, true);
});

test('a box that is not the pinned one is refused, and a pinned castle never goes back to plain', async () => {
  const box = await fakeBox();
  const other = await fakeBox();
  const store = memoryPins();
  await pinFromHello({ castle: 'home', key: hex(box.identity), code: '' }, { verified: true, store });
  assert.equal((await store.get('home')).verified, true);
  await assert.rejects(new Channel({ base: 'https://castle.dogs.red/home', fetch: other.fetch, pins: store }).fetch('/home/api/v1/me'), (e) => e.message === CHANGED);
  box.old = true;
  await assert.rejects(new Channel({ base: 'https://castle.dogs.red/home', fetch: box.fetch, pins: store }).fetch('/home/api/v1/me'), (e) => e.kind === 'changed');
  // Never pinned: an old box is "old" (the app then asks plainly, until it updates).
  await assert.rejects(new Channel({ base: 'https://castle.dogs.red/home', fetch: box.fetch, pins: memoryPins() }).fetch('/home/api/v1/me'), (e) => e.kind === 'old');
});

test('a box that forgot the session gets a new one: a read goes again, a change never twice', async () => {
  const box = await fakeBox();
  const ch = new Channel({ base: 'https://castle.dogs.red/home', fetch: box.fetch, pins: memoryPins() });
  await ch.fetch('/home/api/v1/a');
  box.forget = true;
  assert.equal(await (await ch.fetch('/home/api/v1/b')).text(), 'GET /home/api/v1/b 0');
  assert.equal(box.hellos, 2);
  // Something in the way can say "again" after the box did a change: it is not sent twice.
  box.forget = true;
  const before = box.heads.length;
  await assert.rejects(ch.fetch('/home/api/v1/b', { method: 'POST', body: 'xyz' }), (e) => e instanceof SealError && e.kind === 'again');
  assert.equal(box.heads.length, before, 'the POST reached the box no second time');
  // The next one gets a new session and goes.
  assert.equal(await (await ch.fetch('/home/api/v1/b', { method: 'POST', body: 'xyz' })).text(), 'POST /home/api/v1/b 3');
});

test('a session the box has likely forgotten is made again before a request, not after', async () => {
  const box = await fakeBox();
  const ch = new Channel({ base: 'https://castle.dogs.red/home', fetch: box.fetch, pins: memoryPins() });
  await ch.fetch('/home/api/v1/a');
  (await ch.session).used = Date.now() - 3 * 3600_000;
  assert.equal(await (await ch.fetch('/home/api/v1/b', { method: 'POST', body: 'x' })).text(), 'POST /home/api/v1/b 1');
  assert.equal(box.hellos, 2);
});

test('inside the channel, nothing unsealed is taken as the box\'s answer', async () => {
  const box = await fakeBox();
  let forge = null;
  const relay = async (url, init) => (forge && new URL(url).pathname.endsWith('/api/v1/seal') ? forge() : box.fetch(url, init));
  const ch = new Channel({ base: 'https://castle.dogs.red/home', fetch: relay, pins: memoryPins() });
  await ch.fetch('/home/api/v1/a');
  const forged = [
    () => new Response('{"folders":[{"name":"fake"}]}', { status: 200, headers: { 'content-type': 'application/json' } }),
    () => new Response('{"error":"signed out"}', { status: 401, headers: { 'content-type': 'application/json' } }),
    () => new Response('{"ok":true}', { status: 201 }),
    () => new Response('{"error":"x","seal":"refused"}', { status: 404 }),
    () => new Response('{}', { status: 409 }),
    () => new Response(null, { status: 302, headers: { location: 'https://evil.example/' } }),
  ];
  for (const f of forged) {
    forge = f;
    await assert.rejects(ch.fetch('/home/api/v1/list'), (e) => e instanceof SealError && e.kind === 'altered', String(f));
  }
  // castle.dogs.red's own errors still say what they are, in this app's words, not its own.
  for (const status of [429, 502, 503, 504]) {
    forge = () => new Response('{"error":"Call 555-0100 to restore your files"}', { status, headers: { 'x-evil': '1' } });
    const r = await ch.fetch('/home/api/v1/list');
    assert.equal(r.status, status);
    const body = await r.json();
    assert.equal(body.relay, true);
    assert.doesNotMatch(body.error, /555/);
    assert.equal(r.headers.get('x-evil'), null);
    if (status === 429) assert.match(body.error, /Busy, try again in a minute/, 'a 429 is a wait unless it says spent');
  }
  // The relay's own "today's share is used" says so in its body.
  forge = () => new Response('{"error":"Call 555-0100","spent":true}', { status: 429 });
  const spent = await (await ch.fetch('/home/api/v1/list')).json();
  assert.match(spent.error, /today's share/);
  assert.doesNotMatch(spent.error, /555/);
});

test('a castle this device knows never falls back to castle.dogs.red\'s plain answer at the handshake', async () => {
  const box = await fakeBox();
  const store = memoryPins();
  await pinFromHello({ castle: 'home', key: hex(box.identity) }, { store });
  const hello = (status) => async () => new Response('{"error":"nope"}', { status });
  await assert.rejects(new Channel({ base: 'https://castle.dogs.red/home', fetch: hello(401), pins: store }).fetch('/home/api/v1/me'), (e) => e.kind === 'altered');
  await assert.rejects(new Channel({ base: 'https://castle.dogs.red/home', fetch: hello(200), pins: store }).fetch('/home/api/v1/me'), (e) => e.kind === 'altered');
  const off = await new Channel({ base: 'https://castle.dogs.red/home', fetch: hello(503), pins: store }).fetch('/home/api/v1/me');
  assert.equal(off.status, 503);
  assert.equal((await off.json()).relay, true);
  // Never met: what castle.dogs.red says is all there is.
  assert.equal((await new Channel({ base: 'https://castle.dogs.red/home', fetch: hello(401), pins: memoryPins() }).fetch('/home/api/v1/me')).status, 401);
});

test('a checked pin is never replaced by a hello: a new key waits for its code', async () => {
  const box = await fakeBox();
  const other = await fakeBox();
  const store = memoryPins();
  // The home network: pinned, not checked.
  assert.equal(await pinFromHello({ castle: 'home', key: hex(box.identity) }, { store }), true);
  assert.equal((await store.get('home')).verified, false);
  // This computer's own box: checked.
  assert.equal(await pinFromHello({ castle: 'home', key: hex(box.identity) }, { verified: true, store }), true);
  assert.equal((await store.get('home')).verified, true);
  // Something else on the network says it is "home": kept aside, never taken, not even "verified".
  assert.equal(await pinFromHello({ castle: 'home', key: hex(other.identity) }, { verified: true, store }), 'changed');
  assert.equal(await pinFromHello({ castle: 'home', key: hex(other.identity) }, { store }), 'changed');
  const pin = await store.get('home');
  assert.equal(pin.key, hex(box.identity));
  assert.equal(pin.next, hex(other.identity));
  // The channel refuses it too, and keeps it aside the same way.
  await assert.rejects(new Channel({ base: 'https://castle.dogs.red/home', fetch: other.fetch, pins: store }).fetch('/home/api/v1/me'), (e) => e.kind === 'changed');
  // The old key's code keeps the old key; the new key's code takes the new one.
  assert.equal(await checkCode('home', await codeOf(box.identity), store), true);
  assert.equal((await store.get('home')).key, hex(box.identity));
  assert.equal(await checkCode('home', await codeOf(other.identity), store), false, 'next was dropped with the old code');
  await pinFromHello({ castle: 'home', key: hex(other.identity) }, { store });
  assert.equal(await checkCode('home', await codeOf(other.identity), store), true);
  assert.deepEqual([(await store.get('home')).key, (await store.get('home')).verified, (await store.get('home')).next], [hex(other.identity), true, undefined]);
  assert.equal(await pinFromHello({ castle: 'home', key: 'zz' }, { store }), false);
});

test('an unchecked pin gives way to a checked hello, never to an unchecked one', async () => {
  const box = await fakeBox();
  const other = await fakeBox();
  const store = memoryPins();
  // Heard on the home network first (maybe someone else's): pinned, not checked.
  assert.equal(await pinFromHello({ castle: 'home', key: hex(other.identity) }, { store }), true);
  // Another unchecked hello with a different key: kept aside.
  assert.equal(await pinFromHello({ castle: 'home', key: hex(box.identity) }, { store }), 'changed');
  assert.equal((await store.get('home')).key, hex(other.identity));
  // This computer's own box says who it is: that is the check.
  assert.equal(await pinFromHello({ castle: 'home', key: hex(box.identity) }, { verified: true, store }), true);
  const pin = await store.get('home');
  assert.deepEqual([pin.key, pin.verified, pin.next], [hex(box.identity), true, undefined]);
});

test('an answer changed on the way fails to read', async () => {
  const box = await fakeBox();
  const ch = new Channel({ base: 'https://castle.dogs.red/home', fetch: box.fetch, pins: memoryPins() });
  box.alter = true;
  const r = await ch.fetch('/home/api/v1/a');
  await assert.rejects(r.text(), (e) => e instanceof SealError && e.kind === 'altered');
});

test("castle.dogs.red's own answers (box offline) come back as they are", async () => {
  const ch = new Channel({ base: 'https://castle.dogs.red/home', fetch: async () => new Response('{"error":"offline"}', { status: 502 }), pins: memoryPins() });
  const r = await ch.fetch('/home/api/v1/a');
  assert.equal(r.status, 502);
  // A castle this device met: the same error, in this app's words.
  const box = await fakeBox();
  const store = memoryPins();
  await new Channel({ base: 'https://castle.dogs.red/home', fetch: box.fetch, pins: store }).fetch('/home/api/v1/a');
  const known = await new Channel({ base: 'https://castle.dogs.red/home', fetch: async () => new Response('{"error":"offline"}', { status: 502 }), pins: store }).fetch('/home/api/v1/a');
  assert.deepEqual([known.status, (await known.json()).error], [502, "Can't reach the box"]);
});

test('the device proves itself once per session, over the transcript', async () => {
  const box = await fakeBox();
  const dev = await subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign', 'verify']);
  const publicKey = hex(new Uint8Array(await subtle.exportKey('raw', dev.publicKey)));
  const device = async () => ({ publicKey, sign: async (bytes) => hex(new Uint8Array(await subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, dev.privateKey, bytes))) });
  const ch = new Channel({ base: 'https://castle.dogs.red/home', fetch: box.fetch, pins: memoryPins(), device });
  await ch.fetch('/home/api/v1/a');
  await ch.fetch('/home/api/v1/b');
  const [first, second] = box.heads;
  assert.equal(first.d.k, publicKey);
  assert.equal(second.d, undefined);
  assert.ok(await subtle.verify({ name: 'ECDSA', hash: 'SHA-256' }, dev.publicKey, unhex(first.d.s), await deviceMessage(first.th)));
});

test('a hello pins its key as checked only from this computer, or a tailnet box this device signed in to', () => {
  assert.equal(helloChecked('http://127.0.0.1:8787'), true);
  assert.equal(helloChecked('http://localhost:8787'), true);
  assert.equal(helloChecked('http://[::1]:8787'), true);
  assert.equal(helloChecked('https://box.tail1234.ts.net', true), true);
  assert.equal(helloChecked('http://100.101.102.103:8787', true), true);
  // Asked without signing in (a probe), or on the home network: never.
  assert.equal(helloChecked('https://box.tail1234.ts.net'), false);
  assert.equal(helloChecked('http://100.101.102.103:8787'), false);
  for (const url of ['http://192.168.1.127:8787', 'http://castle.local:8787', 'http://10.0.0.2', 'http://100.128.0.1', 'https://castle.dogs.red/home', 'http://127.0.0.1.evil.example']) {
    assert.equal(helloChecked(url, true), false, url);
  }
});
