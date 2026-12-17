// Self-hosted castles (notes/self-host.md): a box pairs itself with a short code, the person
// who approves it names the castle and owns it, the box's secret lives in D1, and the castle
// is reached through the box's own uplink (accounts/edge/uplink.js).

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { doorApi } from '../lib/api.js';
import { pair, newCastle, userHub } from '../lib/routes.js';
import { startSession } from '../lib/sessions.js';
import { BoxUplink, DAILY, MAX_QUEUED, T, WINDOW, CHUNK, frame, parseFrame, creditFrame } from '../edge/uplink.js';
import { addPerson, boxReq, makeD1, makeEdge, makeEnv, req } from './helpers.js';
import { fromHex, hex, hmac, sha256 } from '../lib/util.js';

const SITE = 'https://castle.dogs.red';
const PAIRED_KEY = 'cd'.repeat(32);

function api(env, path, init = {}) {
  const parts = path.split('?')[0].split('/').filter(Boolean);
  return doorApi({ request: req(`${SITE}/api/door/${path}`, init), env, params: { path: parts } });
}

async function signedIn(env, db, who = { id: 'p_sam', name: 'Sam', handle: 'sam' }) {
  const person = await addPerson(db, who);
  const cookie = (await startSession(env, person.id)).cookie.split(';')[0];
  return { person, headers: { Cookie: cookie, Origin: SITE } };
}

function edgeWithUplink(db, uplinkFetch) {
  return makeEdge({ db, uplinkFetch: uplinkFetch || (async () => Response.json({ via: 'uplink' })) });
}

test('a box pairs itself: code, named castle, owner approved, secret in D1, box can retry until saved', async () => {
  const db = makeD1();
  const env = makeEnv(db, { EDGE: edgeWithUplink(db) });
  const { person, headers } = await signedIn(env, db);

  const ask = req(`${SITE}/api/door/pair/start`, { method: 'POST', body: { key: PAIRED_KEY, host: 'old-laptop' } });
  Object.defineProperty(ask, 'cf', { value: { city: 'Dallas', country: 'US' } });
  const started = await doorApi({ request: ask, env, params: { path: ['pair', 'start'] } });
  assert.equal(started.status, 200);
  const begun = await started.json();
  assert.match(begun.user_code, /^[A-Z0-9]{8}$/);
  assert.equal(begun.url, `${SITE}/pair?code=${begun.user_code}`);
  assert.ok(begun.pair_code.length > 30);

  // Nothing yet.
  assert.equal((await (await api(env, 'pair/poll', { method: 'POST', body: { pair_code: begun.pair_code } })).json()).status, 'pending');

  // The page names the machine and asks for a name (signed out: Welcome to Castle).
  const out = await pair({ request: req(`${SITE}/pair?code=${begun.user_code}`), env });
  assert.match(await out.text(), /Welcome to Castle/);
  const page = await pair({ request: req(`${SITE}/pair?code=${begun.user_code}`, { headers }), env });
  const html = await page.text();
  assert.match(html, /Name your castle/);
  assert.match(html, /<b>old-laptop<\/b> · Dallas, US/);
  assert.match(html, /Only continue if you are setting up this machine right now\./);
  assert.doesNotMatch(html, new RegExp(PAIRED_KEY));

  // A bad name and a reserved one are refused; the code still waits.
  assert.equal((await api(env, 'pair', { method: 'POST', headers, body: { code: begun.user_code, name: 'ab' } })).status, 400);
  assert.equal((await api(env, 'pair', { method: 'POST', headers, body: { code: begun.user_code, name: 'pair' } })).status, 400);

  const done = await api(env, 'pair', { method: 'POST', headers, body: { code: begun.user_code, name: 'sams-place', title: "Sam's Place" } });
  assert.equal(done.status, 200);
  assert.deepEqual(await done.json(), { ok: true, castle: 'sams-place', title: "Sam's Place", door: `${SITE}/sams-place` });

  const castle = await db.prepare('SELECT name, title, reach FROM castles WHERE name = ?').bind('sams-place').first();
  assert.deepEqual(castle, { name: 'sams-place', title: "Sam's Place", reach: 'uplink' });
  assert.equal((await db.prepare('SELECT key FROM box_keys WHERE castle = ?').bind('sams-place').first()).key, PAIRED_KEY);
  assert.deepEqual(await db.prepare('SELECT status, role FROM members WHERE castle = ? AND person = ?').bind('sams-place', person.id).first(), { status: 'approved', role: 'owner' });

  // Used once: a second approval fails, the box can lose an answer and ask again.
  assert.equal((await api(env, 'pair', { method: 'POST', headers, body: { code: begun.user_code, name: 'other-name' } })).status, 410);
  const heard = await (await api(env, 'pair/poll', { method: 'POST', body: { pair_code: begun.pair_code } })).json();
  assert.deepEqual(heard, { status: 'approved', castle: 'sams-place', title: "Sam's Place", door: `${SITE}/sams-place`, owner: { id: person.id, name: 'Sam' } });
  const poll = async (saved = false) => (await api(env, 'pair/poll', { method: 'POST', body: { pair_code: begun.pair_code, saved } })).json();
  assert.deepEqual(await poll(), heard);
  assert.equal((await poll(true)).status, 'saved');
  assert.equal((await poll(true)).status, 'saved');
  assert.equal((await poll()).status, 'expired');

  // The box's secret from D1 now signs its calls, and tickets are minted with it.
  const ping = await doorApi({ request: await boxReq(`${SITE}/api/door/box/ping`, { method: 'GET', castle: 'sams-place', secretHex: PAIRED_KEY }), env, params: { path: ['box', 'ping'] } });
  assert.equal(ping.status, 200);
  const wrong = await doorApi({ request: await boxReq(`${SITE}/api/door/box/ping`, { method: 'GET', castle: 'sams-place' }), env, params: { path: ['box', 'ping'] } });
  assert.equal(wrong.status, 401);

  // The hub lists it.
  const hub = await userHub({ request: req(`${SITE}/u/sam`, { headers }), env, params: { handle: 'sam' } });
  assert.match(await hub.text(), /Sam&#39;s Place|Sam's Place/);
});

test('a taken castle name leaves the code waiting for another try', async () => {
  const db = makeD1();
  const env = makeEnv(db, { EDGE: edgeWithUplink(db) });
  const { headers } = await signedIn(env, db);
  await db.prepare("INSERT INTO castles (name, title, door, created) VALUES ('home', 'Home', 'x', 1)").run();
  const begun = await (await api(env, 'pair/start', { method: 'POST', body: { key: PAIRED_KEY, host: 'pc' } })).json();
  const taken = await api(env, 'pair', { method: 'POST', headers, body: { code: begun.user_code, name: 'home' } });
  assert.equal(taken.status, 409);
  const ok = await api(env, 'pair', { method: 'POST', headers, body: { code: begun.user_code, name: 'home-two' } });
  assert.equal(ok.status, 200);
});

test('pair/start refuses a key that is not 256 bits of hex, and /pair refuses an unknown code', async () => {
  const db = makeD1();
  const env = makeEnv(db, { EDGE: edgeWithUplink(db) });
  assert.equal((await api(env, 'pair/start', { method: 'POST', body: { key: 'abc', host: 'pc' } })).status, 400);
  const gone = await pair({ request: req(`${SITE}/pair?code=ABCDEFGH`), env });
  assert.equal(gone.status, 410);
});

test('the app pairs with its bearer token, and an app origin gets CORS', async () => {
  const db = makeD1();
  const env = makeEnv(db, { EDGE: edgeWithUplink(db) });
  const person = await addPerson(db, { id: 'p_alex', name: 'Alex', handle: 'alex' });
  const { makeToken } = await import('../lib/sessions.js');
  const { token } = await makeToken(env, person.id, 'Castle on a laptop');
  const begun = await (await api(env, 'pair/start', { method: 'POST', body: { key: PAIRED_KEY, host: 'laptop' } })).json();
  const res = await api(env, 'pair', { method: 'POST', headers: { Authorization: `Bearer ${token}`, Origin: 'tauri://localhost' }, body: { code: begun.user_code, name: 'alex-home' } });
  assert.equal(res.status, 200, await res.clone().text());
  assert.equal(res.headers.get('Access-Control-Allow-Origin'), 'tauri://localhost');
  const me = await (await api(env, 'me', { headers: { Authorization: `Bearer ${token}` } })).json();
  assert.deepEqual(me.castles, [{ name: 'alex-home', title: 'alex-home', status: 'approved', role: 'owner' }]);
});

test('/new offers the three ways, hardware and this-machine greyed out in a browser', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  const { headers } = await signedIn(env, db);
  const html = await (await newCastle({ request: req(`${SITE}/new`, { headers }), env })).text();
  assert.match(html, /I bought Castle hardware/);
  assert.match(html, /Coming soon/);
  assert.match(html, /Host my own on another machine/);
  assert.match(html, /Use this as a Castle/);
  assert.match(html, /install\.sh/);
  assert.equal((await newCastle({ request: req(`${SITE}/new`), env })).status, 302);
});

test('the uplink socket is opened only for a box that signs with its own secret', async () => {
  const db = makeD1();
  const edge = edgeWithUplink(db, async () => Response.json({ connected: true }));
  const env = makeEnv(db, { EDGE: edge });
  const { headers } = await signedIn(env, db);
  const begun = await (await api(env, 'pair/start', { method: 'POST', body: { key: PAIRED_KEY, host: 'pc' } })).json();
  await api(env, 'pair', { method: 'POST', headers, body: { code: begun.user_code, name: 'sams-place' } });

  const noUpgrade = await doorApi({ request: await boxReq(`${SITE}/api/door/uplink`, { method: 'GET', castle: 'sams-place', secretHex: PAIRED_KEY }), env, params: { path: ['uplink'] } });
  assert.equal(noUpgrade.status, 426);

  const signed = await boxReq(`${SITE}/api/door/uplink`, { method: 'GET', castle: 'sams-place', secretHex: PAIRED_KEY });
  signed.headers.set('Upgrade', 'websocket');
  const res = await doorApi({ request: signed, env, params: { path: ['uplink'] } });
  assert.equal(res.status, 200);
  assert.deepEqual(edge.uplinks.map((u) => [u.castle, new URL(u.url).pathname, u.headers.upgrade]), [['sams-place', '/_uplink/connect', 'websocket']]);

  const forged = await boxReq(`${SITE}/api/door/uplink`, { method: 'GET', castle: 'sams-place' });
  forged.headers.set('Upgrade', 'websocket');
  assert.equal((await doorApi({ request: forged, env, params: { path: ['uplink'] } })).status, 401);

  // Internal paths are never reached from outside the service binding.
  assert.equal((await edge.fetch(new Request('https://edge.internal/_uplink/sams-place/connect'))).status, 403);
});

test('castle-edge sends an uplink castle through its BoxUplink, signed with the D1 secret', async () => {
  const db = makeD1();
  await db.prepare("INSERT INTO castles (name, title, door, created, reach) VALUES ('sams-place', 'S', 'x', 1, 'uplink')").run();
  await db.prepare('INSERT INTO box_keys (castle, key, created) VALUES (?, ?, 1)').bind('sams-place', PAIRED_KEY).run();
  const edge = edgeWithUplink(db, async (castle, request) => Response.json({ castle, path: new URL(request.url).pathname }));
  const res = await edge.fetch(new Request(`${SITE}/sams-place/api/v1/hello`, { headers: { 'X-Castle-Edge': 'spoofed', 'CF-Connecting-IP': '198.51.100.7' } }));
  assert.deepEqual(await res.json(), { castle: 'sams-place', path: '/sams-place/api/v1/hello' });
  const sent = edge.uplinks[0].headers;
  assert.equal(sent['x-forwarded-for'], '198.51.100.7');
  const [secs, mac] = sent['x-castle-edge'].split('.');
  const want = Buffer.from(await hmac(fromHex(PAIRED_KEY), `castle-edge\n${secs}\nGET\n/sams-place/api/v1/hello`)).toString('base64url');
  assert.equal(mac, want);
  assert.equal(edge.received.length, 0, 'never through the VPC door');
});

// ---- The BoxUplink object itself, with a pretend box on the other end of its socket ----

function fakeUplink(box) {
  const socket = { sent: [], send(data) { this.sent.push(data); queueMicrotask(() => box(data, socket)); } };
  const ctx = { getWebSockets: () => [socket], acceptWebSocket() {}, setWebSocketAutoResponse() {} };
  const uplink = new BoxUplink(ctx, {});
  socket.reply = (bytes) => uplink.webSocketMessage(socket, bytes);
  return { uplink, socket };
}

const json = (value) => new TextEncoder().encode(JSON.stringify(value));

test('BoxUplink carries a request down and a streamed answer up, within the credit window', async () => {
  const size = WINDOW + 3 * CHUNK + 17; // more than one window: needs credit to finish
  let credits = 0;
  let sentBody = 0;
  let gotRequest = null;
  const { uplink } = fakeUplink((data, socket) => {
    if (typeof data === 'string') return;
    const f = parseFrame(data);
    if (f.type === T.OPEN) gotRequest = JSON.parse(new TextDecoder().decode(f.payload));
    if (f.type === T.END) {
      socket.reply(frame(T.HEAD, f.stream, json({ s: 200, h: [['content-type', 'application/octet-stream'], ['set-cookie', 'a=1'], ['set-cookie', 'b=2'], ['transfer-encoding', 'chunked']] })));
      const pushMore = () => {
        while (sentBody < size && sentBody - credits * 0 < size) {
          const inFlight = sentBody - credits;
          if (inFlight + CHUNK > WINDOW && sentBody < size) return;
          const n = Math.min(CHUNK, size - sentBody);
          socket.reply(frame(T.BODY, f.stream, new Uint8Array(n).fill(7)));
          sentBody += n;
        }
        socket.reply(frame(T.END, f.stream));
      };
      socket.pushMore = pushMore;
      pushMore();
    }
    if (f.type === T.CREDIT) {
      credits += new DataView(f.payload.buffer, f.payload.byteOffset, 4).getUint32(0);
      if (sentBody < size) socket.pushMore();
    }
  });
  const res = await uplink.fetch(new Request(`${SITE}/sams-place/api/v1/file?id=1`, { headers: { 'X-Castle-Edge': 'sig' } }));
  assert.equal(res.status, 200);
  assert.deepEqual(res.headers.getSetCookie(), ['a=1', 'b=2']);
  assert.equal(res.headers.get('transfer-encoding'), null);
  const body = new Uint8Array(await res.arrayBuffer());
  assert.equal(body.length, size);
  assert.ok(body.every((b) => b === 7));
  assert.equal(gotRequest.m, 'GET');
  assert.equal(gotRequest.p, '/sams-place/api/v1/file?id=1');
  assert.ok(gotRequest.h.some(([k, v]) => k === 'x-castle-edge' && v === 'sig'));
  assert.equal(uplink.streams.size, 0);
});

test('BoxUplink sends an upload down in chunks, waiting for the box to take each window', async () => {
  const size = WINDOW * 2 + 5;
  let got = 0;
  const { uplink } = fakeUplink((data, socket) => {
    const f = parseFrame(data);
    if (f.type === T.BODY) {
      got += f.payload.length;
      assert.ok(f.payload.length <= CHUNK);
      socket.reply(creditFrame(f.stream, f.payload.length));
    }
    if (f.type === T.END) {
      socket.reply(frame(T.HEAD, f.stream, json({ s: 201, h: [] })));
      socket.reply(frame(T.END, f.stream));
    }
  });
  const upload = new Request(`${SITE}/sams-place/api/v1/upload`, { method: 'POST', body: new Uint8Array(size), duplex: 'half' });
  const res = await uplink.fetch(upload);
  assert.equal(res.status, 201);
  assert.equal((await res.arrayBuffer()).byteLength, 0);
  assert.equal(got, size);
});

test('BoxUplink answers 502 with no box, 204 with no body, and fails streams when the box goes', async () => {
  const none = new BoxUplink({ getWebSockets: () => [], setWebSocketAutoResponse() {} }, {});
  assert.equal((await none.fetch(new Request(`${SITE}/x-castle/api/v1/hello`))).status, 502);

  const { uplink: quiet } = fakeUplink((data, socket) => {
    const f = parseFrame(data);
    if (f.type === T.END) socket.reply(frame(T.HEAD, f.stream, json({ s: 204, h: [] })));
  });
  const empty = await quiet.fetch(new Request(`${SITE}/x-castle/api/v1/thing`, { method: 'DELETE' }));
  assert.equal(empty.status, 204);
  assert.equal(quiet.streams.size, 0);

  let socketRef;
  const { uplink: gone } = fakeUplink((data, socket) => {
    socketRef = socket;
    const f = parseFrame(data);
    if (f.type === T.END) socket.reply(frame(T.HEAD, f.stream, json({ s: 200, h: [] })));
  });
  const res = await gone.fetch(new Request(`${SITE}/x-castle/api/v1/stream`));
  const reading = res.arrayBuffer();
  gone.webSocketClose(socketRef);
  await assert.rejects(reading);
});

test('BoxUplink waits on a slow upload that keeps moving, and lets a silent box go', async () => {
  const { uplink } = fakeUplink((data, socket) => {
    const f = parseFrame(data);
    if (f.type === T.BODY) socket.reply(creditFrame(f.stream, f.payload.length));
    if (f.type === T.END) {
      socket.reply(frame(T.HEAD, f.stream, json({ s: 201, h: [] })));
      socket.reply(frame(T.END, f.stream));
    }
  });
  uplink.waitMs = 60;
  // Seven pieces 25 ms apart: 175 ms in all, far past the 60 ms wait, never 60 ms without progress.
  let sent = 0;
  const trickle = new ReadableStream({
    async pull(controller) {
      if (sent === 7) return controller.close();
      await new Promise((r) => setTimeout(r, 25));
      sent += 1;
      controller.enqueue(new Uint8Array(1000));
    },
  });
  const res = await uplink.fetch(new Request(`${SITE}/x-castle/api/v1/upload`, { method: 'POST', body: trickle, duplex: 'half' }));
  assert.equal(res.status, 201);

  const { uplink: silent } = fakeUplink(() => {});
  silent.waitMs = 40;
  const late = await silent.fetch(new Request(`${SITE}/x-castle/api/v1/hello`));
  assert.equal(late.status, 504);
  assert.equal(silent.streams.size, 0);
});

test('BoxUplink cuts off a box that sends past its credit, or more than the object may hold', async () => {
  const { uplink } = fakeUplink((data, socket) => {
    const f = parseFrame(data);
    if (f.type !== T.END) return;
    socket.reply(frame(T.HEAD, f.stream, json({ s: 200, h: [] })));
    for (let i = 0; i <= WINDOW / CHUNK; i += 1) socket.reply(frame(T.BODY, f.stream, new Uint8Array(CHUNK)));
  });
  const res = await uplink.fetch(new Request(`${SITE}/x-castle/api/v1/film`));
  await assert.rejects(res.arrayBuffer());
  assert.equal(uplink.queued, 0, 'what waited is let go');

  const { uplink: full } = fakeUplink((data, socket) => {
    const f = parseFrame(data);
    if (f.type === T.END) socket.reply(frame(T.HEAD, f.stream, json({ s: 200, h: [] })));
  });
  full.queued = MAX_QUEUED - 10;
  const res2 = await full.fetch(new Request(`${SITE}/x-castle/api/v1/film`));
  const reading = res2.arrayBuffer();
  const [id] = full.streams.keys();
  full.webSocketMessage(full.socket(), frame(T.BODY, id, new Uint8Array(100)));
  await assert.rejects(reading);
  assert.equal(full.streams.size, 0);
});

test("BoxUplink keeps each castle to its day's share, carried on the box's socket", async () => {
  let clock = 1_000 * 86_400_000;
  const { uplink, socket } = fakeUplink((data, sock) => {
    const f = parseFrame(data);
    if (f.type !== T.END) return;
    clock += 30_000; // the box takes 30 s to answer
    sock.reply(frame(T.HEAD, f.stream, json({ s: 200, h: [] })));
    sock.reply(frame(T.BODY, f.stream, new Uint8Array(10)));
    sock.reply(frame(T.END, f.stream));
  });
  let attached = null;
  socket.serializeAttachment = (v) => { attached = structuredClone(v); };
  socket.deserializeAttachment = () => attached;
  uplink.now = () => clock;
  const res = await uplink.fetch(new Request(`${SITE}/x-castle/api/v1/a`));
  await res.arrayBuffer();
  assert.deepEqual(attached, { day: 1000, seconds: 30, bytes: 10, requests: 1, frames: 3, strays: 0, next: 2 });

  // A new object (after hibernation) takes the count from the socket.
  const again = new BoxUplink(uplink.ctx, {});
  again.now = () => clock;
  socket.reply = (bytes) => again.webSocketMessage(socket, bytes);
  attached = { ...attached, seconds: DAILY.seconds };
  const refused = await again.fetch(new Request(`${SITE}/x-castle/api/v1/b`));
  assert.equal(refused.status, 429);
  assert.equal((await refused.json()).spent, true);

  // A new day starts again.
  clock += 86_400_000;
  const next = await again.fetch(new Request(`${SITE}/x-castle/api/v1/c`));
  assert.equal(next.status, 200);
  await next.arrayBuffer();
  assert.equal(attached.requests, 1);
});

test('BoxUplink cuts off a box that floods stray frames, and an answer nobody reads', async () => {
  // Stray frames: credit for streams that do not exist.
  let closed = null;
  const { uplink, socket } = fakeUplink(() => {});
  socket.close = (code, why) => { closed = [code, why]; };
  for (let i = 0; i < 200 && !closed; i++) uplink.webSocketMessage(socket, frame(T.CREDIT, 999, new Uint8Array(4)));
  assert.equal(closed?.[0], 1008);
  assert.ok(uplink.usage().frames > 0, 'every frame counts against the day');

  // An honest box's late END after a bodiless answer (204) is not a stray.
  let lateClosed = false;
  const { uplink: honest, socket: hs } = fakeUplink((data, so) => {
    const f = parseFrame(data);
    if (f?.type !== T.END) return;
    so.reply(frame(T.HEAD, f.stream, json({ s: 204, h: [] })));
    so.reply(frame(T.END, f.stream));
  });
  hs.close = () => { lateClosed = true; };
  for (let i = 0; i < 100; i++) assert.equal((await honest.fetch(new Request(`${SITE}/x-castle/api/v1/n${i}`))).status, 204);
  await new Promise((r) => setTimeout(r, 10));
  assert.equal(lateClosed, false);
  assert.equal(honest.usage().strays, 0);

  // After a sleep the object forgets which streams it let go: a late END for an id it did hand
  // out is charged as a wake, never counted toward cutting the box off; ids are not reused.
  let saved = null;
  hs.serializeAttachment = (v) => { saved = structuredClone(v); };
  hs.deserializeAttachment = () => saved;
  honest.keepUsage(true);
  const woke = new BoxUplink(honest.ctx, {});
  for (let i = 0; i < 100; i++) woke.webSocketMessage(hs, frame(T.END, 50));
  assert.equal(lateClosed, false);
  assert.equal(woke.usage().strays, 0);
  assert.ok(woke.next > 100, 'stream ids go on from where they were');

  // A reader that stops reading while bytes wait: the stream is reset, not kept open.
  const { uplink: up } = fakeUplink((data, so) => {
    const f = parseFrame(data);
    if (f?.type !== T.END) return;
    so.reply(frame(T.HEAD, f.stream, json({ s: 200, h: [] })));
    so.reply(frame(T.BODY, f.stream, new Uint8Array(10)));
    so.reply(frame(T.BODY, f.stream, new Uint8Array(10)));
  });
  up.waitMs = 60;
  const res = await up.fetch(new Request(`${SITE}/x-castle/api/v1/a`));
  const reader = res.body.getReader();
  await reader.read(); // the first chunk; the second waits and nobody reads it
  await new Promise((r) => setTimeout(r, 300));
  assert.equal(up.streams.size, 0, 'the unread stream was let go');
});

test('BoxUplink charges idle frames as awake time: frames every few seconds hit the day\'s share', async () => {
  let clock = 2_000 * 86_400_000;
  let closed = null;
  const { uplink, socket } = fakeUplink((data, so) => {
    const f = parseFrame(data);
    if (f?.type !== T.END) return;
    so.reply(frame(T.HEAD, f.stream, json({ s: 204, h: [] })));
  });
  uplink.now = () => clock;
  socket.close = (code) => { closed = code; };
  const res = await uplink.fetch(new Request(`${SITE}/x-castle/api/v1/a`));
  assert.equal(res.status, 204);
  // Credit for that just-finished stream (in `recent`), every 9 s, all day.
  for (let i = 0; i < 2_000 && closed === null; i++) {
    clock += 9_000;
    uplink.webSocketMessage(socket, frame(T.CREDIT, 1, new Uint8Array(4)));
  }
  assert.equal(closed, 1008, 'cut off once the day\'s awake time is used');
  assert.ok(uplink.usage().seconds >= DAILY.seconds);
});

test('BoxUplink talks to the newest open socket, never a replaced one still closing', () => {
  const old = { readyState: 2, sent: [] };
  const fresh = { readyState: 1, sent: [] };
  const uplink = new BoxUplink({ getWebSockets: () => [old, fresh], acceptWebSocket() {} }, {});
  assert.equal(uplink.socket(), fresh);
  const none = new BoxUplink({ getWebSockets: () => [old], acceptWebSocket() {} }, {});
  assert.equal(none.socket(), null);
});

test('frames round-trip', () => {
  const f = parseFrame(frame(T.BODY, 0xfffffffe, new Uint8Array([1, 2, 3])));
  assert.equal(f.type, T.BODY);
  assert.equal(f.stream, 0xfffffffe);
  assert.deepEqual([...f.payload], [1, 2, 3]);
  assert.equal(parseFrame(new Uint8Array([9, 0, 0, 0, 1])), null);
  assert.equal(parseFrame(new Uint8Array([1, 0])), null);
});

test('a poll cannot see the approval during a failed D1 batch', async () => {
  const db = makeD1();
  const env = makeEnv(db, { EDGE: edgeWithUplink(db) });
  const { headers } = await signedIn(env, db);
  const begun = await (await api(env, 'pair/start', { method: 'POST', body: { key: PAIRED_KEY, host: 'pc' } })).json();
  const poll = async () => (await api(env, 'pair/poll', { method: 'POST', body: { pair_code: begun.pair_code } })).json();
  const approve = () => api(env, 'pair', { method: 'POST', headers, body: { code: begun.user_code, name: 'new-home' } });
  const batch = db.batch;
  let during;
  db.batch = async () => {
    during = await poll();
    throw new Error('write failed');
  };
  assert.notEqual((await approve()).status, 200);
  assert.equal(during.status, 'pending');
  assert.equal((await poll()).status, 'pending');
  db.batch = batch;
  assert.equal((await approve()).status, 200);
  assert.equal((await poll()).status, 'approved');
  for (const sql of env.EDGE.sessions.dbs.values()) sql.exec('UPDATE pair_codes SET expires = 0');
  assert.equal((await poll()).status, 'expired');
});
