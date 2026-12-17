// Box-approved devices, on castle.dogs.red's side (notes/zero-trust.md, "Devices"): the page
// where a browser signs in at a castle's door with its own key, the ticket someone waiting
// shows their device with, and the worker that signs an app page's calls. castle.dogs.red
// only carries these: every decision is the box's (castled/src/door/devices.rs).

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import vm from 'node:vm';
import { castleApp, castleDoorProxy, castleHome } from '../lib/routes.js';
import { doorApi } from '../lib/api.js';
import { startSession } from '../lib/sessions.js';
import { signs, clientOf, openedFrom } from '../lib/device-worker.js';
import { createJoinRegistrar, entryNext } from '../lib/door-next.js';
import { plainScript, signingWorker } from '../lib/worker-build.js';
import { addCastle, addPerson, makeD1, makeEnv, nextFn, req, ticketClaims } from './helpers.js';

const SITE = 'https://castle.dogs.red';
const here = dirname(fileURLToPath(import.meta.url));
const source = (...path) => readFileSync(join(here, '..', '..', ...path), 'utf8');

async function world({ reach = 'vpc', status = 'approved', role = 'member' } = {}) {
  const db = makeD1();
  const asked = [];
  const ASSETS = {
    fetch: async (request) => {
      const path = new URL(request.url).pathname;
      asked.push(path);
      return path === '/static/device-worker.js' ? new Response('/* worker */', { headers: { 'Content-Type': 'application/javascript' } }) : new Response('no', { status: 404 });
    },
  };
  const env = makeEnv(db, { ASSETS });
  await addCastle(db, 'home', 'Home');
  if (reach === 'uplink') await db.prepare("UPDATE castles SET reach = 'uplink' WHERE name = 'home'").run();
  const person = await addPerson(db, { id: 'p_ada', name: 'Ada', handle: 'ada' });
  await db.prepare('INSERT INTO members (castle, person, status, role, asked) VALUES (?, ?, ?, ?, unixepoch())').bind('home', person.id, status, role).run();
  const cookie = (await startSession(env, person.id)).cookie.split(';')[0];
  const door = (path, init = {}) => castleDoorProxy({ request: req(`${SITE}${path}`, init), env, params: { name: 'home', segment: path.split('/')[2].split('?')[0], rest: [] }, next: nextFn });
  return { db, env, person, cookie, door, asked };
}

test('/<castle>/enter is castle.dogs.red\'s own page: the device signs in there, the box is not asked', async () => {
  const { env, door } = await world();
  const res = await door('/home/enter?t=ticket.sig&next=%2Fhome%2Fapps%2Fmoney24%2F&o=1');
  assert.equal(res.status, 200);
  assert.equal(env.EDGE.received.length, 0, 'no call to the box for a link alone');
  const html = await res.text();
  assert.match(html, /id="device-entry" data-castle="home" data-role="owner" data-worker="1"/);
  assert.match(html, /<script type="module" nonce="[0-9a-f]+" src="\/static\/door-entry\.js"><\/script>/);
  assert.doesNotMatch(html, /ticket\.sig/, 'the ticket is read from the address by the script, never written into the page');
  // Only the entry script and every static module it imports may run, by their full addresses; the worker may start.
  const policy = res.headers.get('Content-Security-Policy');
  assert.match(
    policy,
    /script-src 'nonce-[0-9a-f]+' https:\/\/castle\.dogs\.red\/static\/door-entry\.js https:\/\/castle\.dogs\.red\/static\/device-key\.js https:\/\/castle\.dogs\.red\/static\/door-next\.js;/,
  );
  // Every local ES module imported by door-entry.js must be explicitly allowed in script-src.
  const entrySource = source('accounts', 'lib', 'door-entry.js');
  for (const [, imported] of entrySource.matchAll(/from\s+['"]\.\/([^'"]+)['"]/g)) {
    assert.ok(policy.includes(`https://castle.dogs.red/static/${imported}`), `CSP script-src must allow imported module ${imported}: ${policy}`);
  }
  assert.match(policy, /worker-src 'self'/);
  assert.match(policy, /connect-src 'self'/);
  assert.equal(res.headers.get('Cache-Control'), 'no-store');
  // Without the owner hint the words are a member's. A browser that carries a door cookie
  // may hold a member's session from before: the script tries to keep it, once.
  assert.doesNotMatch(html, /data-migrate/);
  assert.match(await (await door('/home/enter?t=x', { headers: { Cookie: '__Secure-castle=old' } })).text(), /data-role="member" data-worker="1" data-migrate="1"/);
});

test('a self-hosted castle gets the entry page, and never the worker or apps', async () => {
  const { env, door, asked } = await world({ reach: 'uplink' });
  const html = await (await door('/home/enter?t=ticket.sig')).text();
  assert.match(html, /id="device-entry" data-castle="home" data-role="member" aria-live/);
  assert.doesNotMatch(html, /data-worker/);
  const worker = await door('/home/device-worker.js');
  assert.equal(worker.status, 404);
  assert.deepEqual(asked, []);
  assert.equal(env.EDGE.received.length, 0, 'the box is not asked for a script either');
});

test('the signing worker is served for a castle whose pages run here, scoped to that castle', async () => {
  const { env, door, asked } = await world();
  const res = await door('/home/device-worker.js');
  assert.equal(res.status, 200);
  assert.equal(res.headers.get('Content-Type'), 'text/javascript; charset=utf-8');
  assert.equal(res.headers.get('Service-Worker-Allowed'), '/home/');
  assert.equal(await res.text(), '/* worker */');
  assert.deepEqual(asked, ['/static/device-worker.js']);
  assert.equal(env.EDGE.received.length, 0);
  // The door's own sign-in calls still go to the box.
  await door('/home/enter', { method: 'POST', body: '{}' });
  assert.equal(env.EDGE.received.length, 1);
  // A box from before device approval signs a browser in at its own /enter: the entry page
  // hands the browser there when it finds one (door-entry.js), and only then.
  await door('/home/enter?t=ticket.sig&legacy=1');
  assert.equal(env.EDGE.received.length, 2);
  assert.equal(env.EDGE.received[1].url, 'http://127.0.0.1:8788/home/enter?t=ticket.sig&legacy=1');
});

test('an app page with the door cookie but no signature goes through /enter again', async () => {
  const { env, cookie } = await world({ role: 'owner' });
  const app = (headers) => castleApp({ request: req(`${SITE}/home/apps/money24/desk?x=1`, { headers }), env, params: { name: 'home', path: ['money24', 'desk'] }, next: nextFn });
  // The worker is not in this browser (or was cleared): a fresh ticket, and the way back.
  const unsigned = await app({ Cookie: `${cookie}; __Secure-castle=door-session` });
  assert.equal(unsigned.status, 302);
  const to = new URL(unsigned.headers.get('Location'));
  assert.equal(to.pathname, '/home/enter');
  assert.equal(to.searchParams.get('next'), '/home/apps/money24/desk?x=1');
  assert.equal(to.searchParams.get('o'), '1', 'the owner is told where to allow a new device');
  assert.equal(env.EDGE.received.length, 0);
  // Signed by the worker: straight to the box, signature and all.
  const signed = await app({ Cookie: `${cookie}; __Secure-castle=door-session`, 'Castle-Proof': '1.aa.bb.cc' });
  assert.equal(signed.status, 200);
  assert.equal(env.EDGE.received.length, 1);
  assert.equal(env.EDGE.received[0].headers['castle-proof'], '1.aa.bb.cc');
});

test('someone waiting to be let in shows their device with a join ticket, and only that', async () => {
  const { env, cookie, person } = await world({ status: 'pending' });
  const res = await castleHome({ request: req(`${SITE}/home`, { headers: { Cookie: cookie } }), env, params: { name: 'home' }, next: nextFn });
  assert.equal(res.status, 200);
  const html = await res.text();
  const ticket = /id="device-entry" data-castle="home" data-join="1" data-t="([^"]+)"/.exec(html)?.[1];
  assert.ok(ticket, html);
  const claims = ticketClaims(ticket);
  assert.deepEqual([claims.c, claims.p, claims.a], ['home', person.id, 'join'], 'never a ticket that signs anyone in');
  assert.match(html, /src="\/static\/door-entry\.js"/);
  assert.match(res.headers.get('Content-Security-Policy'), /static\/device-key\.js/);
  // The owner linking their own account shows no device: theirs is allowed from a private way in.
  const owner = await world({ status: 'pending', role: 'owner' });
  const page = await (await castleHome({ request: req(`${SITE}/home`, { headers: { Cookie: owner.cookie } }), env: owner.env, params: { name: 'home' }, next: nextFn })).text();
  assert.doesNotMatch(page, /device-entry/);
  // An approved member gets a sign-in ticket, with nothing saying join.
  const approved = await world();
  const entered = await castleHome({ request: req(`${SITE}/home`, { headers: { Cookie: approved.cookie } }), env: approved.env, params: { name: 'home' }, next: nextFn });
  assert.equal(entered.status, 302);
  assert.equal(ticketClaims(new URL(entered.headers.get('Location')).searchParams.get('t')).a, undefined);
});

test('the worker signs an app page\'s calls, and nothing a stranger\'s page could set off', () => {
  const castlePage = clientOf('/home', 'https://castle.dogs.red/home/');
  const money24 = clientOf('/home', 'https://castle.dogs.red/home/apps/money24/desk');
  const other = clientOf('/home', 'https://castle.dogs.red/home/apps/other/');
  assert.deepEqual(castlePage, { castle: true });
  assert.deepEqual(money24, { app: 'money24' });
  assert.equal(clientOf('/home', 'https://castle.dogs.red/mom/'), null, 'another castle');
  assert.deepEqual(clientOf('/home', 'https://castle.dogs.red/home/apps%2Fmoney24/x'), { app: 'money24' }, 'an app however it is written, never the castle');
  assert.equal(clientOf('/home', 'https://castle.dogs.red/home/Apps/money24/'), null);
  assert.equal(clientOf('/home', 'https://castle.dogs.red/home/apps/'), null);
  // Already signed (the Castle app's own calls): left alone.
  assert.equal(signs('/api/v1/list', 'GET', { signed: true, client: castlePage }), false);
  // Opening an app's page from castle.dogs.red itself; from anywhere else, only its front page.
  assert.equal(signs('/apps/money24/desk', 'GET', { navigate: true, fromHere: true }), true);
  assert.equal(signs('/apps/money24/desk', 'HEAD', { navigate: true, fromHere: true }), true);
  assert.equal(signs('/apps/money24/desk', 'GET', { navigate: true }), false, 'another site\'s link to an inner page');
  assert.equal(signs('/apps/money24/export', 'GET', { navigate: true, fromHere: false }), false);
  assert.equal(signs('/apps/money24', 'GET', { navigate: true }), true, 'the front page');
  assert.equal(signs('/apps/money24/', 'GET', { navigate: true }), true, 'the front page');
  assert.equal(signs('/apps/money24/', 'POST', { navigate: true, fromHere: true }), false);
  // Opened from: this castle's page, or the same app's page; never another castle's, app's or site's.
  const ORIGIN = 'https://castle.dogs.red';
  assert.equal(openedFrom('/home', `${ORIGIN}/home/`, '/apps/money24/export', ORIGIN), true);
  assert.equal(openedFrom('/home', `${ORIGIN}/home/enter`, '/apps/money24/', ORIGIN), true);
  assert.equal(openedFrom('/home', `${ORIGIN}/home/apps/money24/desk`, '/apps/money24/export', ORIGIN), true);
  assert.equal(openedFrom('/home', `${ORIGIN}/home/apps/other/`, '/apps/money24/export', ORIGIN), false, 'another app');
  assert.equal(openedFrom('/home', `${ORIGIN}/mom/`, '/apps/money24/export', ORIGIN), false, 'another castle');
  assert.equal(openedFrom('/home', `${ORIGIN}/mom/apps/money24/`, '/apps/money24/export', ORIGIN), false, 'another castle\'s app');
  assert.equal(openedFrom('/home', 'https://evil.example/home/', '/apps/money24/export', ORIGIN), false, 'another site');
  assert.equal(openedFrom('/home', '', '/apps/money24/export', ORIGIN), false);
  assert.equal(openedFrom('/home', 'not a url', '/apps/money24/export', ORIGIN), false);
  // A stranger's picture, script or form: nothing signed.
  assert.equal(signs('/apps/money24/app.js', 'GET'), false);
  assert.equal(signs('/apps/money24/export.csv', 'GET', { client: null }), false);
  assert.equal(signs('/apps/money24/order', 'POST', { navigate: true }), false);
  assert.equal(signs('/api/v1/apps/money24/approval', 'GET'), false);
  // The app's own pages: its own paths, any method.
  assert.equal(signs('/apps/money24/app.js', 'GET', { client: money24 }), true);
  assert.equal(signs('/apps/money24/order', 'POST', { client: money24 }), true);
  assert.equal(signs('/api/v1/apps/money24/approval', 'GET', { client: money24 }), true);
  // ...and nothing of another app's.
  assert.equal(signs('/apps/money24/order', 'POST', { client: other }), false);
  assert.equal(signs('/apps/money24/app.js', 'GET', { client: other }), false);
  assert.equal(signs('/api/v1/apps/money24/approval', 'GET', { client: other }), false);
  // The castle's own pages: any app's paths.
  assert.equal(signs('/apps/money24/order', 'POST', { client: castlePage }), true);
  // The member page's calls (the person's files): the castle's own pages only, never an app's.
  for (const path of ['/api/v1/list', '/api/v1/file', '/api/v1/thumb', '/api/v1/upload', '/api/v1/folder', '/me', '/signout']) {
    assert.equal(signs(path, 'GET', { client: castlePage }), true, path);
    assert.equal(signs(path, 'POST', { client: money24 }), false, path);
    assert.equal(signs(path, 'GET', { client: money24 }), false, path);
    assert.equal(signs(path, 'GET', { navigate: true }), false, path);
    assert.equal(signs(path, 'GET'), false, path);
  }
  // Nothing else of the box is ever signed for a page that did not sign it itself.
  for (const path of ['/api/v1/door/devices', '/api/v1/delete', '/api/v1/people', '/api/v1/apps/money24/approval/x', '/', '/enter']) {
    assert.equal(signs(path, 'POST', { client: castlePage }), false, path);
    assert.equal(signs(path, 'GET', { client: castlePage }), false, path);
  }
});

test('the worker a browser loads is one plain script that compiles', () => {
  const key = source('app', 'src', 'lib', 'device-key.js');
  const worker = signingWorker(key, source('accounts', 'lib', 'device-worker.js'));
  assert.doesNotMatch(worker, /^(export|import)[ {]/m);
  assert.match(worker, /async function doorFetch\(/);
  assert.match(worker, /function signs\(/);
  new vm.Script(worker, { filename: 'device-worker.js' }); // throws on a syntax error or a name declared twice
  assert.equal(plainScript('export const a = 1;\nexport async function b() {}\nconst exported = 2;'), 'const a = 1;\nasync function b() {}\nconst exported = 2;');
  assert.throws(() => signingWorker("import x from './y.js';", ''));
  // The entry page's script imports the key module from beside itself in /static/.
  assert.match(source('accounts', 'lib', 'door-entry.js'), /from '\.\/device-key\.js';/);
  assert.doesNotMatch(key, /^import /m, 'device-key.js is copied as it is: it imports nothing');
});

test('the entry page goes on only to this castle\'s page or an app\'s front page', () => {
  const O = 'https://castle.dogs.red';
  assert.equal(entryNext('home', '', O), `${O}/home/`);
  assert.equal(entryNext('home', '/home', O), `${O}/home/`);
  assert.equal(entryNext('home', '/home/?x=1#storage', O), `${O}/home/?x=1#storage`);
  assert.equal(entryNext('home', '/home/apps/money24', O), `${O}/home/apps/money24/`);
  assert.equal(entryNext('home', '/home/apps/money24/', O), `${O}/home/apps/money24/`);
  assert.equal(entryNext('home', '/home/apps/money24/?all=1', O), `${O}/home/apps/money24/`, 'the query is dropped');
  assert.equal(entryNext('home', '/home/apps/money24/export?all=1', O), null, 'an inner page');
  assert.equal(entryNext('home', '/home/apps/money24%2Fexport', O), null);
  assert.equal(entryNext('home', '/home/apps/', O), null);
  assert.equal(entryNext('home', '/home/apps/%2e%2e/', O), `${O}/home/`, 'dots are the castle page, as the browser reads them');
  assert.equal(entryNext('home', '/home/settings', O), null);
  assert.equal(entryNext('home', '/mom/', O), null, 'another castle');
  assert.equal(entryNext('home', '/homes/', O), null);
  assert.equal(entryNext('home', 'https://evil.example/home/', O), null);
  assert.equal(entryNext('home', '//evil.example/home/', O), null);
  assert.equal(entryNext('home', 'javascript:alert(1)', O), null);
});

test('waiting page offers a Retry button and POST /api/door/join-ticket mints a fresh join ticket only for pending members', async () => {
  const { env, cookie, person } = await world({ status: 'pending' });
  const page = await castleHome({ request: req(`${SITE}/home`, { headers: { Cookie: cookie } }), env, params: { name: 'home' }, next: nextFn });
  const html = await page.text();
  assert.match(html, /id="device-again"[^>]*hidden/);

  const fresh = await doorApi({
    request: req(`${SITE}/api/door/join-ticket`, { method: 'POST', headers: { Origin: SITE, Cookie: cookie }, body: { castle: 'home' } }),
    env,
    params: { path: ['join-ticket'] },
  });
  assert.equal(fresh.status, 200);
  const body = await fresh.json();
  assert.equal(body.status, 'pending');
  assert.ok(body.ticket);
  const claims = ticketClaims(body.ticket);
  assert.deepEqual([claims.c, claims.p, claims.a], ['home', person.id, 'join']);

  // Signed-out caller is refused.
  const anon = await doorApi({
    request: req(`${SITE}/api/door/join-ticket`, { method: 'POST', headers: { Origin: SITE }, body: { castle: 'home' } }),
    env,
    params: { path: ['join-ticket'] },
  });
  assert.equal(anon.status, 401);

  // Approved member gets status: approved without minting a join ticket.
  const approved = await world({ status: 'approved' });
  const approvedRes = await doorApi({
    request: req(`${SITE}/api/door/join-ticket`, { method: 'POST', headers: { Origin: SITE, Cookie: approved.cookie }, body: { castle: 'home' } }),
    env: approved.env,
    params: { path: ['join-ticket'] },
  });
  assert.equal(approvedRes.status, 200);
  assert.deepEqual(await approvedRes.json(), { status: 'approved' });

  // Pending owner link gets no join ticket.
  const owner = await world({ status: 'pending', role: 'owner' });
  const ownerRes = await doorApi({
    request: req(`${SITE}/api/door/join-ticket`, { method: 'POST', headers: { Origin: SITE, Cookie: owner.cookie }, body: { castle: 'home' } }),
    env: owner.env,
    params: { path: ['join-ticket'] },
  });
  assert.equal(ownerRes.status, 200);
  assert.deepEqual(await ownerRes.json(), { status: 'pending' });
});

test('device registration failure surfaces Retry, requests a fresh ticket on retry/reconnect, and stays compatible with older boxes', async () => {
  let shown = '';
  let warn = false;
  let retryVisible = false;
  let retryDisabled = false;
  let reloaded = 0;
  const ticketsUsed = [];
  let freshCount = 0;
  let attempts = 0;

  const registrar = createJoinRegistrar({
    castle: 'home',
    base: `${SITE}/home`,
    initialTicket: 'tkt_initial',
    canKeepKey: () => true,
    proveDevice: async (_base, fields) => {
      ticketsUsed.push(fields.t);
      attempts += 1;
      if (attempts === 1) throw new Error('network down');
      return { pending: true, code: '482-910' };
    },
    post: async () => ({}),
    fetchJoinTicket: async () => ({ status: 'pending', ticket: `tkt_fresh_${++freshCount}` }),
    say: (text) => { shown = text; },
    setWarn: (on) => { warn = on; },
    setRetry: (vis, dis = false) => { retryVisible = vis; retryDisabled = dis; },
    onReload: () => { reloaded += 1; },
  });

  // 1. Initial registration fails: explicit error shown, warn flag set, Retry button visible.
  assert.equal(await registrar.start(), false);
  assert.deepEqual(ticketsUsed, ['tkt_initial']);
  assert.equal(warn, true);
  assert.equal(retryVisible, true);
  assert.equal(retryDisabled, false);
  assert.match(shown, /Could not register this device/);

  // 2. Clicking Retry requests a fresh join ticket and succeeds.
  assert.equal(await registrar.retry(), true);
  assert.deepEqual(ticketsUsed, ['tkt_initial', 'tkt_fresh_1']);
  assert.equal(warn, false);
  assert.equal(retryVisible, false);
  assert.equal(shown, 'This device \u00b7 code 482-910');
  assert.equal(registrar.state.done, true);

  // 3. Automatic retry on connectivity return (`onOnline`) fetches a fresh ticket and recovers.
  let onlineAttempts = 0;
  const seenOnline = [];
  let onlineText = '';
  const auto = createJoinRegistrar({
    castle: 'home',
    base: `${SITE}/home`,
    initialTicket: 'tkt_first',
    canKeepKey: () => true,
    proveDevice: async (_base, fields) => {
      seenOnline.push(fields.t);
      onlineAttempts += 1;
      if (onlineAttempts === 1) throw Object.assign(new Error('offline'), { status: 503 });
      return { pending: true, code: '111-222' };
    },
    post: async () => ({}),
    fetchJoinTicket: async () => ({ status: 'pending', ticket: 'tkt_after_online' }),
    say: (text) => { onlineText = text; },
  });
  assert.equal(await auto.start(), false);
  assert.equal(auto.state.failed, true);
  assert.equal(await auto.onOnline(), true);
  assert.deepEqual(seenOnline, ['tkt_first', 'tkt_after_online']);
  assert.equal(onlineText, 'This device \u00b7 code 111-222');

  // 4. Backward compatibility: an older box without Devices header completes silently.
  let oldText = 'before';
  let oldRetry = true;
  const legacy = createJoinRegistrar({
    castle: 'home',
    base: `${SITE}/home`,
    initialTicket: 'tkt_old',
    canKeepKey: () => true,
    proveDevice: async () => { throw Object.assign(new Error('refused'), { status: 404, old: true }); },
    post: async () => ({}),
    fetchJoinTicket: async () => { throw new Error('should not fetch'); },
    say: (text) => { oldText = text; },
    setRetry: (vis) => { oldRetry = vis; },
  });
  assert.equal(await legacy.start(), true);
  assert.equal(oldText, '');
  assert.equal(oldRetry, false);
  assert.equal(legacy.state.done, true);

  // 5. If the request was already approved before retry, reload straight into the castle.
  const approvedReg = createJoinRegistrar({
    castle: 'home',
    base: `${SITE}/home`,
    initialTicket: '',
    canKeepKey: () => true,
    proveDevice: async () => { throw new Error('should not prove'); },
    post: async () => ({}),
    fetchJoinTicket: async () => ({ status: 'approved' }),
    say: () => {},
    onReload: () => { reloaded += 1; },
  });
  assert.equal(await approvedReg.start(), true);
  assert.equal(reloaded, 1);
});
