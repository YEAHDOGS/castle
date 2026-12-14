// A self-hosted (uplink) box is not trusted with castle.dogs.red (notes/self-host.md,
// "Untrusted boxes"): it sees only its own door cookie, sets only that one, nothing it sends
// can run on castle.dogs.red, and the app page comes from castle.dogs.red's own build.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { castleApp, castleDoorProxy, castleHome } from '../lib/routes.js';
import { castleByName } from '../lib/door.js';
import { allowedBoxCookie, ownDoorCookies } from '../edge/worker.js';
import { makeD1, makeEdge, makeEnv } from './helpers.js';

const SITE = 'https://castle.dogs.red';
const KEY = 'cd'.repeat(32);
const next = async () => new Response('next', { status: 404 });

async function uplinkCastle(db, name = 'sams-place') {
  await db.prepare("INSERT INTO castles (name, title, door, created, reach) VALUES (?, 'Sam <b>Place</b>', 'x', 1, 'uplink')").bind(name).run();
  await db.prepare('INSERT INTO box_keys (castle, key, created) VALUES (?, ?, 1)').bind(name, KEY).run();
}

/** The edge, with a box that answers whatever `answer` makes of each request. */
async function edgeTo(answer) {
  const db = makeD1();
  await uplinkCastle(db);
  const seen = [];
  const edge = makeEdge({ db, uplinkFetch: async (castle, request) => { seen.push(request); return answer(request); } });
  return { edge, seen };
}

test('a box sees only its own door cookie, never the account session or other cookies', async () => {
  const { edge, seen } = await edgeTo(() => Response.json({ ok: true }));
  await edge.fetch(new Request(`${SITE}/sams-place/api/v1/hello`, { headers: { Cookie: '__Host-door=account; __Secure-castle=mine; ui=dark' } }));
  assert.equal(seen[0].headers.get('cookie'), '__Secure-castle=mine');
  await edge.fetch(new Request(`${SITE}/sams-place/api/v1/hello`, { headers: { Cookie: '__Host-door=account' } }));
  assert.equal(seen[1].headers.get('cookie'), null);
  assert.equal(ownDoorCookies('a=1;__Secure-castle=x; __Secure-castlex=y'), '__Secure-castle=x');
});

test('a box answer is sandboxed, nosniffed, sets only its own path-scoped cookie, and stays in its castle', async () => {
  const { edge } = await edgeTo(() => {
    const headers = new Headers({ 'Content-Type': 'application/json', Location: 'https://evil.example/x', 'Clear-Site-Data': '"*"', 'Content-Security-Policy': "default-src *", Refresh: '0;url=https://evil.example' });
    headers.append('Set-Cookie', '__Secure-castle=ok; Path=/sams-place/; HttpOnly; Secure');
    headers.append('Set-Cookie', '__Host-door=stolen; Path=/; Secure');
    headers.append('Set-Cookie', '__Secure-castle=wide; Path=/; Secure');
    headers.append('Set-Cookie', '__Secure-castle=other; Path=/dogs/; Secure');
    headers.append('Set-Cookie', '__Secure-castle=dom; Path=/sams-place/; Domain=dogs.red');
    return new Response('{}', { status: 302, headers });
  });
  const res = await edge.fetch(new Request(`${SITE}/sams-place/api/v1/hello`));
  assert.deepEqual(res.headers.getSetCookie(), ['__Secure-castle=ok; Path=/sams-place/; HttpOnly; Secure']);
  assert.equal(res.headers.get('content-security-policy'), 'sandbox');
  assert.equal(res.headers.get('x-content-type-options'), 'nosniff');
  assert.equal(res.headers.get('location'), '/sams-place/');
  assert.equal(res.headers.get('clear-site-data'), null);
  assert.equal(res.headers.get('refresh'), null);

  assert.equal(allowedBoxCookie('__Secure-castle=; Path=/sams-place; Max-Age=0', 'sams-place'), true);
  assert.equal(allowedBoxCookie('__Secure-castle=x; Path=/sams-place/sub/', 'sams-place'), false);
});

test('a redirect inside the castle is kept; pages and scripts from a box can never run', async () => {
  const answers = {
    '/sams-place/enter': () => new Response(null, { status: 302, headers: { Location: `${SITE}/sams-place/?x=1` } }),
    '/sams-place/api/v1/file': () => new Response('<script>alert(1)</script>', { headers: { 'Content-Type': 'text/html' } }),
    '/sams-place/api/v1/pic': () => new Response('<svg/>', { headers: { 'Content-Type': 'image/svg+xml' } }),
    '/sams-place/api/v1/js': () => new Response('alert(1)', { headers: { 'Content-Type': 'text/javascript' } }),
    '/sams-place/api/v1/raw': () => new Response(new Uint8Array([60, 112, 62])),
    '/sams-place/api/v1/named': () => new Response('<p>', { headers: { 'Content-Type': 'text/html', 'Content-Disposition': 'inline; filename="page.html"' } }),
    '/sams-place/download/t': () => new Response('zip', { headers: { 'Content-Type': 'application/zip', 'Content-Disposition': 'attachment; filename="trip.zip"' } }),
    '/sams-place/expired': () => new Response('<p>Expired</p>', { status: 403, headers: { 'Content-Type': 'text/html' } }),
    '/sams-place/api/v1/feed': () => new Response('<rss/>', { headers: { 'Content-Type': 'application/rss+xml' } }),
    '/sams-place/api/v1/policies': () =>
      new Response('{}', {
        headers: {
          'Content-Type': 'application/json',
          NEL: '{"report_to":"x","max_age":31536000,"include_subdomains":true}',
          'Report-To': '{"group":"x","max_age":31536000,"endpoints":[{"url":"https://evil.example/r"}]}',
          'Reporting-Endpoints': 'x="https://evil.example/r"',
          'Strict-Transport-Security': 'max-age=31536000; includeSubDomains',
          'Alt-Svc': 'h3=":443"',
          'Accept-CH': 'Sec-CH-UA-Model',
          'X-Castle-Edge': 'forged',
          ETag: '"1"',
        },
      }),
  };
  const { edge } = await edgeTo((request) => answers[new URL(request.url).pathname]());
  const at = (path) => edge.fetch(new Request(`${SITE}${path}`));

  assert.equal((await at('/sams-place/enter')).headers.get('location'), '/sams-place/?x=1');
  for (const path of ['/sams-place/api/v1/file', '/sams-place/api/v1/pic', '/sams-place/api/v1/raw']) {
    const res = await at(path);
    assert.equal(res.headers.get('content-disposition'), 'attachment', path);
    assert.equal(res.headers.get('content-security-policy'), 'sandbox', path);
  }
  assert.equal((await at('/sams-place/api/v1/raw')).headers.get('content-type'), 'application/octet-stream');
  assert.equal((await at('/sams-place/api/v1/named')).headers.get('content-disposition'), 'attachment; filename="page.html"');
  assert.equal((await at('/sams-place/download/t')).headers.get('content-disposition'), 'attachment; filename="trip.zip"');
  assert.equal((await at('/sams-place/api/v1/js')).headers.get('content-type'), 'text/plain; charset=utf-8');
  const expired = await at('/sams-place/expired');
  assert.equal(expired.headers.get('content-disposition'), null, 'a short error page still shows, as words only');
  assert.equal(expired.headers.get('content-type'), 'text/plain; charset=utf-8');
  assert.equal(expired.headers.get('content-security-policy'), 'sandbox');
  assert.equal((await at('/sams-place/api/v1/feed')).headers.get('content-disposition'), 'attachment');
  const policies = await at('/sams-place/api/v1/policies');
  for (const name of ['nel', 'report-to', 'reporting-endpoints', 'strict-transport-security', 'alt-svc', 'accept-ch', 'x-castle-edge']) {
    assert.equal(policies.headers.get(name), null, `${name} never comes back from a box`);
  }
  assert.equal(policies.headers.get('etag'), '"1"');
});

test('live updates are off on a self-hosted castle, asked for or sent anyway', async () => {
  let cancelled = false;
  const { edge, seen } = await edgeTo(() => new Response(new ReadableStream({ cancel() { cancelled = true; } }), { headers: { 'Content-Type': 'text/event-stream' } }));
  const asked = await edge.fetch(new Request(`${SITE}/sams-place/api/v1/alerts`, { headers: { Accept: 'text/event-stream' } }));
  assert.equal(asked.status, 409);
  assert.equal(asked.headers.get('x-castle-live'), 'off');
  assert.equal(seen.length, 0, 'never reaches the box');
  const app = await edge.fetch(new Request(`${SITE}/sams-place/api/v1/alerts`, { headers: { Accept: 'text/event-stream', Origin: 'tauri://localhost' } }));
  assert.equal(app.headers.get('access-control-allow-origin'), 'tauri://localhost');
  assert.equal(app.headers.get('access-control-expose-headers'), 'X-Castle-Live');
  const sent = await edge.fetch(new Request(`${SITE}/sams-place/api/v1/alerts`));
  assert.equal(sent.status, 409);
  assert.equal(cancelled, true);
});

test('a VPC castle answer is passed through as it was', async () => {
  const edge = makeEdge({ doorFetch: async () => new Response('<p>hi</p>', { headers: { 'Content-Type': 'text/html', 'Set-Cookie': '__Secure-castle=a; Path=/home/' } }) });
  const res = await edge.fetch(new Request(`${SITE}/home/`, { headers: { Cookie: '__Secure-castle=a; ui=1' } }));
  assert.equal(res.headers.get('content-security-policy'), null);
});

// ---- Pages: the app page and its files come from castle.dogs.red's own build ----

const SHELL_HTML = '<!doctype html><html><head><link rel="icon" href="./favicon.svg" /><script type="module" crossorigin src="./assets/index-1.js"></script></head><body><div id="app"></div></body></html>';

function assets() {
  const asked = [];
  return {
    asked,
    fetch: async (request) => {
      const path = new URL(request.url).pathname;
      asked.push(path);
      if (path === '/static/shell/') return new Response(SHELL_HTML, { headers: { 'Content-Type': 'text/html' } });
      if (path === '/static/shell/assets/index-1.js') return new Response('app()', { headers: { 'Content-Type': 'text/javascript' } });
      return new Response('nope', { status: 404 });
    },
  };
}

async function pagesEnv() {
  const db = makeD1();
  await uplinkCastle(db);
  const box = [];
  const ASSETS = assets();
  const env = makeEnv(db, { ASSETS, EDGE: { fetch: async (request) => { box.push(new URL(request.url).pathname); return new Response('from the box'); } } });
  return { env, box, ASSETS };
}

const entered = (path, init = {}) => new Request(`${SITE}${path}`, { ...init, headers: { Cookie: '__Secure-castle=s', ...(init.headers || {}) } });

test('the app page of a self-hosted castle is castle.dogs.red\'s own build, told which castle', async () => {
  const { env, box } = await pagesEnv();
  const res = await castleHome({ request: entered('/sams-place/'), env, params: { name: 'sams-place' }, next });
  assert.equal(res.status, 200);
  const html = await res.text();
  assert.match(html, /<meta name="castle-door" content="\/sams-place">/);
  assert.match(html, /<meta name="castle-door-title" content="Sam &#60;b&#62;Place&#60;\/b&#62;">/);
  assert.match(html, /src="\/static\/shell\/assets\/index-1\.js"/);
  assert.match(html, /href="\/static\/shell\/favicon\.svg"/);
  assert.match(res.headers.get('content-security-policy'), /script-src https:\/\/castle\.dogs\.red\/static\/shell\/assets\//);
  assert.deepEqual(box, [], 'the box was never asked for the page');
});

test('the shell\'s files come from the build; box calls still go to the box; apps wait', async () => {
  const { env, box, ASSETS } = await pagesEnv();
  const proxy = (path, init) => castleDoorProxy({ request: entered(path, init), env, params: { name: 'sams-place', path: path.split('/').filter(Boolean).slice(1) }, next });
  assert.equal(await (await proxy('/sams-place/assets/index-1.js')).text(), 'app()');
  assert.equal((await proxy('/sams-place/favicon.svg')).status, 404);
  assert.deepEqual(ASSETS.asked, ['/static/shell/assets/index-1.js', '/static/shell/favicon.svg']);
  assert.equal(await (await proxy('/sams-place/api/v1/hello')).text(), 'from the box');
  assert.equal(await (await proxy('/sams-place/assets/x.js', { method: 'POST' })).text(), 'from the box');
  assert.deepEqual(box, ['/sams-place/api/v1/hello', '/sams-place/assets/x.js']);

  const app = await castleApp({ request: entered('/sams-place/apps/money24/'), env, params: { name: 'sams-place' }, next });
  assert.equal(app.status, 404);
});

test('castleByName still answers on a database from before the reach column', async () => {
  const db = makeD1();
  db.sql.exec('ALTER TABLE castles DROP COLUMN reach');
  await db.prepare("INSERT INTO castles (name, title, door, created) VALUES ('home', 'Home', 'x', 1)").run();
  assert.deepEqual({ ...(await castleByName(db, 'home')) }, { name: 'home', title: 'Home', door: 'x', reach: 'vpc' });
  assert.equal(await castleByName(db, 'none-here'), null);
});
