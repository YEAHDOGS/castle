// Edge Door Proxy tests: header stripping (X-Castle-*, X-Forwarded-*, Forwarded, CF-*),
// X-Castle-Edge HMAC-SHA256 verification, unchanged path forwarding, 100 MB 413 limit,
// WebSocket upgrade passthrough, and /<castle>/apps/<app>/* ticket vs __Secure-castle flow.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { MAX_UPLOAD_BYTES, signEdgeHeader } from '../edge/worker.js';
import { castleApp, castleDoorProxy, castleHome } from '../lib/routes.js';
import { startSession } from '../lib/sessions.js';
import { fromHex } from '../lib/util.js';
import { BOX_KEY, addCastle, addPerson, makeD1, makeEnv, nextFn, req, ticketClaims } from './helpers.js';

test('edge proxy strips spoofed headers, forwards path unchanged, and sets valid X-Castle-Edge HMAC', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  await addCastle(db, 'home', 'Home');

  const res = await castleDoorProxy({
    request: req('https://castle.dogs.red/home/api/v1/files?dir=%2FShared', {
      method: 'POST',
      headers: {
        'CF-Connecting-IP': '198.51.100.42',
        'CF-Ray': 'spoofed-ray',
        'CF-IPCountry': 'XX',
        'X-Castle-Edge': '9999999999.forged',
        'X-Castle-Person': 'admin',
        'X-Forwarded-For': '127.0.0.1',
        'X-Forwarded-Host': 'evil.example',
        'X-Forwarded-Proto': 'http',
        Forwarded: 'for=127.0.0.1',
        'X-Custom-Ok': 'keep-me',
        Cookie: '__Secure-castle=door-cookie-val',
        // A browser's write with the door cookie comes from castle.dogs.red's own page.
        Origin: 'https://castle.dogs.red',
      },
      body: '{"hello":"world"}',
    }),
    env,
    params: { name: 'home', path: ['api', 'v1', 'files'] },
    next: nextFn,
  });

  assert.equal(res.status, 200);
  assert.equal(env.EDGE.received.length, 1);
  const hit = env.EDGE.received[0];

  // Path and query forwarded UNCHANGED (prefix included) to VPC 127.0.0.1:8788.
  assert.equal(hit.url, 'http://127.0.0.1:8788/home/api/v1/files?dir=%2FShared');
  assert.equal(hit.method, 'POST');
  assert.equal(hit.body, '{"hello":"world"}');

  // Client spoofed headers stripped; safe headers preserved.
  assert.equal(hit.headers['cf-ray'], undefined);
  assert.equal(hit.headers['cf-connecting-ip'], undefined);
  assert.equal(hit.headers['cf-ipcountry'], undefined);
  assert.equal(hit.headers['x-castle-person'], undefined);
  assert.equal(hit.headers['forwarded'], undefined);
  assert.equal(hit.headers['x-custom-ok'], 'keep-me');
  assert.equal(hit.headers['cookie'], '__Secure-castle=door-cookie-val');

  // Trusted edge headers set accurately.
  assert.equal(hit.headers['x-forwarded-for'], '198.51.100.42');
  assert.equal(hit.headers['x-forwarded-host'], 'castle.dogs.red');
  assert.equal(hit.headers['x-forwarded-proto'], 'https');

  // Verify X-Castle-Edge HMAC-SHA256 matches the exact contract formula.
  const edgeHeader = hit.headers['x-castle-edge'];
  assert.ok(edgeHeader && edgeHeader.includes('.'));
  const [secs] = edgeHeader.split('.');
  const expected = await signEdgeHeader(fromHex(BOX_KEY), Number(secs), 'POST', '/home/api/v1/files?dir=%2FShared');
  assert.equal(edgeHeader, expected);

  // Country 'XX' is Cloudflare's "unknown": no place is sent.
  assert.equal(hit.headers['x-castle-place'], undefined);
});

test('edge proxy tells the box where the visitor is, and drops a place the visitor sent', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  await addCastle(db, 'home', 'Home');
  await castleDoorProxy({
    request: req('https://castle.dogs.red/home/api/v1/enter', {
      method: 'POST',
      headers: { 'CF-Connecting-IP': '198.51.100.42', 'CF-IPCity': 'São Paulo', 'CF-IPCountry': 'BR', 'X-Castle-Place': 'Nowhere' },
      body: '{}',
    }),
    env,
    params: { name: 'home', path: ['api', 'v1', 'enter'] },
    next: nextFn,
  });
  const hit = env.EDGE.received[0];
  assert.equal(decodeURIComponent(hit.headers['x-castle-place']), 'São Paulo, BR');
});

test('edge proxy rejects uploads larger than 100 MB with a clean 413 JSON or HTML error', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  await addCastle(db, 'home', 'Home');

  const jsonRes = await castleDoorProxy({
    request: req('https://castle.dogs.red/home/api/v1/upload', {
      method: 'POST',
      headers: { 'Content-Length': String(MAX_UPLOAD_BYTES + 1), Accept: 'application/json' },
    }),
    env,
    params: { name: 'home', path: ['api', 'v1', 'upload'] },
    next: nextFn,
  });
  assert.equal(jsonRes.status, 413);
  assert.match(jsonRes.headers.get('Content-Type'), /application\/json/);
  assert.match((await jsonRes.json()).error, /100 MB/);
  assert.equal(env.EDGE.received.length, 0, 'oversized request must never reach VPC');

  const htmlRes = await castleDoorProxy({
    request: req('https://castle.dogs.red/home/upload', {
      method: 'POST',
      headers: { 'Content-Length': String(MAX_UPLOAD_BYTES + 1), Accept: 'text/html' },
    }),
    env,
    params: { name: 'home', path: ['upload'] },
    next: nextFn,
  });
  assert.equal(htmlRes.status, 413);
  assert.match(htmlRes.headers.get('Content-Type'), /text\/html/);
  assert.match(await htmlRes.text(), /100 MB/);
});

test('edge proxy passes WebSocket upgrade headers through to the box', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  await addCastle(db, 'home', 'Home');

  const res = await castleApp({
    request: req('https://castle.dogs.red/home/apps/money24/ws', {
      headers: { Upgrade: 'websocket', Connection: 'Upgrade', Cookie: '__Secure-castle=abc', Origin: 'https://castle.dogs.red' },
    }),
    env,
    params: { name: 'home', path: ['money24', 'ws'] },
    next: nextFn,
  });
  assert.equal(res.status, 200);
  assert.equal(env.EDGE.received.length, 1);
  assert.equal(env.EDGE.received[0].headers['upgrade'], 'websocket');
  assert.equal(env.EDGE.received[0].url, 'http://127.0.0.1:8788/home/apps/money24/ws');
});

test('/<castle>/apps/<app>/* does cloud ticket redirect without __Secure-castle and proxies with __Secure-castle', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  await addCastle(db, 'home', 'Home');
  const person = await addPerson(db, { id: 'p_evan', name: 'Evan', handle: 'evan' });
  await db.prepare("INSERT INTO members (castle, person, status, role, asked) VALUES ('home', ?, 'approved', 'member', unixepoch())").bind(person.id).run();
  const started = await startSession(env, person.id);
  const cloudCookie = started.cookie.split(';')[0];

  // 1. Direct link GET without __Secure-castle -> mints ticket and redirects to /home/enter?t=...&next=/home/apps/money24/...
  const direct = await castleApp({
    request: req('https://castle.dogs.red/home/apps/money24/desk/btc?range=1d', {
      headers: { Cookie: cloudCookie },
    }),
    env,
    params: { name: 'home', path: ['money24', 'desk', 'btc'] },
    next: nextFn,
  });
  assert.equal(direct.status, 302);
  const loc = new URL(direct.headers.get('Location'));
  assert.equal(loc.origin, 'https://castle.dogs.red');
  assert.equal(loc.pathname, '/home/enter');
  assert.equal(loc.searchParams.get('next'), '/home/apps/money24/desk/btc?range=1d');
  assert.equal(ticketClaims(loc.searchParams.get('t')).p, person.id);
  assert.equal(env.EDGE.received.length, 0);

  // 2. Subsequent browser request WITH __Secure-castle, signed by the castle's worker
  //    (Castle-Proof) -> proxies straight through to VPC!
  const signedIn = await castleApp({
    request: req('https://castle.dogs.red/home/apps/money24/assets/desk.js', {
      headers: { Cookie: `${cloudCookie}; __Secure-castle=box-door-sess`, 'Castle-Proof': '1.aa.bb.cc' },
    }),
    env,
    params: { name: 'home', path: ['money24', 'assets', 'desk.js'] },
    next: nextFn,
  });
  assert.equal(signedIn.status, 200);
  assert.equal(env.EDGE.received.length, 1);
  assert.equal(env.EDGE.received[0].url, 'http://127.0.0.1:8788/home/apps/money24/assets/desk.js');

  // 3. Trailing-slash /home/ WITH __Secure-castle proxies to box instead of looping back to /home/enter!
  const doorRoot = await castleHome({
    request: req('https://castle.dogs.red/home/', {
      headers: { Cookie: `${cloudCookie}; __Secure-castle=box-door-sess` },
    }),
    env,
    params: { name: 'home' },
    next: nextFn,
  });
  assert.equal(doorRoot.status, 200);
  assert.equal(env.EDGE.received.length, 2);
  assert.equal(env.EDGE.received[1].url, 'http://127.0.0.1:8788/home/');
});

test('unknown castle path never proxies to VPC and falls through to static site', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  const res = await castleDoorProxy({
    request: req('https://castle.dogs.red/nonexistent/enter'),
    env,
    params: { name: 'nonexistent', segment: 'enter', rest: [] },
    next: nextFn,
  });
  assert.equal(res.headers.get('X-Static'), '1');
  assert.equal(env.EDGE.received.length, 0);
});

test('castleDoorProxy accepts [segment]/[[rest]] params for invite and deep paths', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  await addCastle(db, 'home', 'Home');

  // /home/invite?k=bogus resolves to the cloud invite handler (410), not the box proxy.
  const invRes = await castleDoorProxy({
    request: req('https://castle.dogs.red/home/invite?k=bogus'),
    env,
    params: { name: 'home', segment: 'invite', rest: [] },
    next: nextFn,
  });
  assert.equal(invRes.status, 410);
  assert.equal(env.EDGE.received.length, 0);

  // /home/api/v1/hello proxies straight through env.EDGE.
  const apiRes = await castleDoorProxy({
    request: req('https://castle.dogs.red/home/api/v1/hello'),
    env,
    params: { name: 'home', segment: 'api', rest: ['v1', 'hello'] },
    next: nextFn,
  });
  assert.equal(apiRes.status, 200);
  assert.equal(env.EDGE.received.length, 1);
  assert.equal(env.EDGE.received[0].url, 'http://127.0.0.1:8788/home/api/v1/hello');
});
