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
  await pinFromHello({ castle: 'home', key: hex(box.identity), code: '' }, store);
  assert.equal((await store.get('home')).verified, true);
  await assert.rejects(new Channel({ base: 'https://castle.dogs.red/home', fetch: other.fetch, pins: store }).fetch('/home/api/v1/me'), (e) => e.message === CHANGED);
  box.old = true;
  await assert.rejects(new Channel({ base: 'https://castle.dogs.red/home', fetch: box.fetch, pins: store }).fetch('/home/api/v1/me'), (e) => e.kind === 'changed');
  // Never pinned: an old box is "old" (the app then asks plainly, until it updates).
  await assert.rejects(new Channel({ base: 'https://castle.dogs.red/home', fetch: box.fetch, pins: memoryPins() }).fetch('/home/api/v1/me'), (e) => e.kind === 'old');
});

test('a box that forgot the session gets a new one, and the request goes again', async () => {
  const box = await fakeBox();
  const ch = new Channel({ base: 'https://castle.dogs.red/home', fetch: box.fetch, pins: memoryPins() });
  await ch.fetch('/home/api/v1/a');
  box.forget = true;
  assert.equal(await (await ch.fetch('/home/api/v1/b', { method: 'POST', body: 'xyz' })).text(), 'POST /home/api/v1/b 3');
  assert.equal(box.hellos, 2);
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
