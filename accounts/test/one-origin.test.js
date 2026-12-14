// Every castle lives at castle.dogs.red/<castle>: one origin, kept apart by paths, the sealed
// channel and box-approved devices (notes/zero-trust.md, "One origin"). What must hold:
// nothing a self-hosted box sends, under any of its paths, runs as a page or a script on
// castle.dogs.red; no box gets castle.dogs.red's own cookies or sets one outside its castle;
// a browser's write with cookies comes only from castle.dogs.red's own page.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { castleDoorProxy } from '../lib/routes.js';
import { allowedRequest, boxCookies, castleCookie } from '../edge/worker.js';
import { makeD1, makeEdge, makeEnv } from './helpers.js';

const SITE = 'https://castle.dogs.red';
const KEY = 'cd'.repeat(32);
const CASTLE = 'sams-place';

async function uplinkEdge(answer, calls = { n: 0 }) {
  const db = makeD1();
  await db.prepare("INSERT INTO castles (name, title, door, created, reach) VALUES (?, 'Sam', 'x', 1, 'uplink')").bind(CASTLE).run();
  await db.prepare('INSERT INTO box_keys (castle, key, created) VALUES (?, ?, 1)').bind(CASTLE, KEY).run();
  return { db, edge: makeEdge({ db, uplinkFetch: async (_castle, request) => (calls.n++, answer(request)) }) };
}

// Everything a browser could take as a page or a script.
const ACTIVE = /html|xml|javascript|ecmascript|svg|wasm|pdf|multipart|flash|xsl/i;
const TYPES = [
  'text/html',
  'text/html; charset=utf-8',
  'application/xhtml+xml',
  'image/svg+xml',
  'image/svg+xml; charset=utf-8',
  'text/xml',
  'application/xml',
  'application/rss+xml',
  'text/xsl',
  'text/javascript',
  'application/javascript',
  'application/x-javascript',
  'text/ecmascript',
  'module',
  'application/wasm',
  'application/pdf',
  'multipart/x-mixed-replace; boundary=x',
  'application/octet-stream',
  'TEXT/HTML',
  '',
];
const PATHS = ['/', '/index.html', '/enter?legacy=1', '/api/v1/file?path=a.html', '/api/v1/media/t/x.svg', '/download/t', '/apps/money24/', '/assets/index.js', '/sw.js', '/x.svg', '/a/b/c'];
const STATUSES = [200, 206, 302, 404, 500];

function inert(res, label) {
  const type = res.headers.get('content-type') || '';
  const disposition = res.headers.get('content-disposition') || '';
  assert.match(res.headers.get('content-security-policy') || '', /^sandbox/, `${label}: sandboxed`);
  assert.equal(res.headers.get('x-content-type-options'), 'nosniff', `${label}: nosniff`);
  const shown = !/^attachment/i.test(disposition);
  // Shown in the browser only as words or plain data; anything active is a download.
  if (shown) assert.ok(!ACTIVE.test(type), `${label}: shown as ${type}`);
  assert.ok(!/javascript|ecmascript|wasm/i.test(type), `${label}: never typed as script (${type})`);
}

test('no box answer under any /<castle>/ path is served as a page, script or SVG', async () => {
  let checked = 0;
  for (const type of TYPES) {
    for (const status of STATUSES) {
      const calls = { n: 0 };
      const { edge } = await uplinkEdge(() => {
        const headers = new Headers();
        if (type) headers.set('Content-Type', type);
        headers.set('Content-Disposition', 'inline; filename="x.html"');
        headers.set('Content-Security-Policy', "default-src *; script-src 'unsafe-inline'");
        headers.set('X-Content-Type-Options', 'sniff');
        return new Response(status === 302 ? null : '<script>alert(1)</script>', { status, headers });
      }, calls);
      for (const path of PATHS) {
        for (const method of ['GET', 'HEAD']) {
          const before = calls.n;
          const res = await edge.fetch(new Request(`${SITE}/${CASTLE}${path}`, { method }));
          if (calls.n === before) continue; // answered by the edge itself, not the box
          inert(res, `${method} ${path} ${type || '(none)'} ${status}`);
          checked++;
        }
      }
    }
  }
  // The box answered nearly every path (only the edge's own refusals are skipped).
  assert.ok(checked >= TYPES.length * STATUSES.length * (PATHS.length - 2) * 2, `checked ${checked}`);
});

test('through castle.dogs.red itself (Pages), a box answer is just as inert', async () => {
  const { db, edge } = await uplinkEdge(() => new Response('<svg onload=alert(1)>', { headers: { 'Content-Type': 'image/svg+xml' } }));
  const env = makeEnv(db, { EDGE: edge });
  let checked = 0;
  for (const path of ['api/v1/file', 'api/v1/media/t/x.svg', 'download/t']) {
    const res = await castleDoorProxy({ request: new Request(`${SITE}/${CASTLE}/${path}`), env, params: { name: CASTLE, segment: path.split('/')[0], rest: path.split('/').slice(1) }, next: async () => new Response('next', { status: 404 }) });
    if (res.status === 404 && (await res.clone().text()) === 'next') continue;
    inert(res, path);
    checked++;
  }
  assert.equal(checked, 3);
});

test('no box gets castle.dogs.red cookies; the owner box keeps its apps’ own', () => {
  const sent = '__Host-door=account; __session=clerk; __client_uat=1; __clerk_db_jwt=j; __refresh_x=r; castle_tv=t; __Host-castle-tv=t; __Secure-castle=door; m24_ui=dark';
  assert.equal(boxCookies(sent), '__Secure-castle=door; m24_ui=dark');
  assert.equal(boxCookies(''), '');
});

test('a box sets cookies only inside its own castle path', () => {
  assert.equal(castleCookie(`__Secure-castle=x; Path=/${CASTLE}/; HttpOnly; Secure; SameSite=Strict`, CASTLE), true);
  assert.equal(castleCookie(`m24=1; Path=/${CASTLE}/apps/money24/; Secure; HttpOnly`, CASTLE), true);
  assert.equal(castleCookie('m24=1; Path=/; Secure', CASTLE), false);
  assert.equal(castleCookie('m24=1; Secure', CASTLE), false);
  assert.equal(castleCookie(`m24=1; Path=/${CASTLE}x/`, CASTLE), false);
  assert.equal(castleCookie(`m24=1; Path=/${CASTLE}/../dogs/`, CASTLE), false);
  assert.equal(castleCookie(`m24=1; Path=/${CASTLE}/; Domain=dogs.red`, CASTLE), false);
  assert.equal(castleCookie(`__Host-door=x; Path=/${CASTLE}/`, CASTLE), false);
  assert.equal(castleCookie(`__session=x; Path=/${CASTLE}/`, CASTLE), false);
});

test('the owner box: account cookies stay home, out-of-castle cookies are dropped', async () => {
  const seen = [];
  const edge = makeEdge({
    doorFetch: async (request) => {
      seen.push(request.headers.get('cookie'));
      const headers = new Headers({ 'Content-Type': 'application/json' });
      headers.append('Set-Cookie', '__Secure-castle=ok; Path=/home/; HttpOnly; Secure; SameSite=Strict');
      headers.append('Set-Cookie', 'wide=1; Path=/; Secure');
      headers.append('Set-Cookie', '__Host-door=stolen; Path=/; Secure');
      headers.append('Set-Cookie', 'other=1; Path=/dogs/; Secure');
      return new Response('{}', { headers });
    },
  });
  const res = await edge.fetch(new Request(`${SITE}/home/api/v1/hello`, { headers: { Cookie: '__Host-door=account; __session=clerk; __Secure-castle=door' } }));
  assert.equal(seen[0], '__Secure-castle=door');
  assert.deepEqual(res.headers.getSetCookie(), ['__Secure-castle=ok; Path=/home/; HttpOnly; Secure; SameSite=Strict']);
});

test('a write with cookies must come from castle.dogs.red’s own page', () => {
  const env = {};
  const req = (method, headers, path = `/${CASTLE}/api/v1/file`) => new Request(`${SITE}${path}`, { method, headers });
  const ok = (r) => allowedRequest(r, env, CASTLE);
  // castle.dogs.red's own page
  assert.equal(ok(req('POST', { Origin: SITE, Cookie: '__Secure-castle=x' })), true);
  // another site, a sandboxed box answer ("null"), or no Origin at all, with the cookie: no
  assert.equal(ok(req('POST', { Origin: 'https://evil.example', Cookie: '__Secure-castle=x' })), false);
  assert.equal(ok(req('POST', { Origin: 'null', Cookie: '__Secure-castle=x' })), false);
  assert.equal(ok(req('POST', { Cookie: '__Secure-castle=x' })), false);
  assert.equal(ok(req('PUT', { Origin: 'https://dogs.red', Cookie: '__Secure-castle=x' })), false);
  assert.equal(ok(req('GET', { Origin: 'https://evil.example', Cookie: '__Secure-castle=x', Upgrade: 'websocket' })), false);
  // an installed app: its own Origin or none, never a cookie
  assert.equal(ok(req('POST', { Origin: 'tauri://localhost', Authorization: 'Bearer s' })), true);
  assert.equal(ok(req('POST', { Origin: 'tauri://localhost', Cookie: '__Secure-castle=x' })), false);
  assert.equal(ok(req('POST', { 'Content-Type': 'application/octet-stream' }, `/${CASTLE}/api/v1/seal`)), true);
  assert.equal(ok(req('POST', { Origin: 'https://evil.example' })), false);
  // reads pass (the box checks the session); entering by a ticket is a plain navigation
  assert.equal(ok(req('GET', { Origin: 'https://evil.example' })), true);
  assert.equal(ok(req('GET', { 'Sec-Fetch-Mode': 'navigate' }, `/${CASTLE}/enter`)), true);
  assert.equal(ok(req('GET', { 'Sec-Fetch-Mode': 'cors', Origin: 'https://evil.example' }, `/${CASTLE}/enter`)), false);
  assert.equal(ok(req('POST', { Origin: 'https://evil.example', Cookie: '__Secure-castle=x' }, `/${CASTLE}/enter`)), false);
});
