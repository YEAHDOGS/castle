import { test } from 'node:test';
import assert from 'node:assert/strict';
import { doorApi } from '../lib/api.js';
import { account, canonicalMiddleware, castleApp, castleDoorProxy, castleHome } from '../lib/routes.js';
import { startSession } from '../lib/sessions.js';
import { onRequest as tv } from '../../functions/d.js';
import { BOX_KEY, addCastle, addPerson, makeD1, makeEdge, makeEnv, nextFn, req } from './helpers.js';

const SITE = 'https://castle.dogs.red';
const HOME = 'https://home.box.dogs.red';
const OTHER = 'https://other.box.dogs.red';
const cookie = '__Host-castle=mine';
const api = (env, path, init, origin = SITE) => doorApi({
  env, params: { path: path.split('/') }, request: req(`${origin}/api/door/${path}`, init),
});

test('the public route binds one exact HTTPS hostname to one castle and never dispatches private RPC', async () => {
  const edge = makeEdge({ doorBoxKeys: JSON.stringify({ home: [BOX_KEY], other: [BOX_KEY] }) });
  for (const host of [SITE, 'http://home.box.dogs.red', OTHER, HOME + ':8080', HOME + '.', HOME + '.invalid', 'https://a.home.box.dogs.red']) {
    const res = await edge.fetch(req(host + '/home/api/v1/hello'));
    assert.equal(res.status, 404, host);
  }
  for (const path of ['/u/test', '/pair', '/claim', '/new', '/link', '/sso-callback', '/api/door/me',
    '/home/invite?k=test', '/home/invite/', '/other/enter?t=test', '/home%2Fother/api', '/_sessions/browser/create', '/_uplink/home/state']) {
    const request = req(HOME + path, { headers: { Cookie: cookie, 'X-Edge-Internal': '1' } });
    assert.equal((await edge.fetch(request)).status, 404, path);
    assert.equal((await canonicalMiddleware({ request, env: {}, next: nextFn })).status, 404);
  }
  assert.equal(edge.received.length, 0);
  for (const path of ['/', '/home', '/home/']) {
    const res = await edge.fetch(req(HOME + path));
    assert.equal(res.headers.get('Location'), SITE + '/home');
  }
  const account = await edge.fetch(req(HOME + '/account?out', { headers: { Cookie: cookie } }));
  assert.equal(account.headers.get('Location'), SITE + '/account?out');
  assert.equal((await edge.fetch(req(HOME + '/account', { method: 'POST', headers: { Origin: HOME } }))).status, 404);
  assert.equal(edge.received.length, 0);
  assert.equal((await edge.fetch(req(OTHER + '/other/api/v1/hello'))).status, 200);
  assert.equal(edge.received[0].url, 'http://127.0.0.1:8788/other/api/v1/hello');
});

test('Pages never relays box responses or write bodies, even with stale cookies or bearer auth', async () => {
  const db = makeD1();
  await addCastle(db);
  const env = makeEnv(db, { EDGE: { fetch: () => assert.fail('unexpected box request') } });
  const headers = { Cookie: '__Secure-castle=old; ' + cookie, Authorization: 'Bearer test' };
  for (const reach of ['vpc', 'uplink']) {
    await db.prepare('UPDATE castles SET reach = ?').bind(reach).run();
    const run = (handler, path, init = {}) => handler({
      env, request: req(SITE + '/home/' + path, { headers, ...init }),
      params: { name: 'home', path: path.split('/') }, next: nextFn,
    });
    assert.equal((await run(castleHome, '')).status, 200);
    assert.equal((await run(castleApp, 'apps/music/')).status, reach === 'vpc' ? 200 : 404);
    for (const path of ['enter?t=one&next=%2Fhome%2Fapps%2Fmusic%2F', 'assets/a.js', 'api/v1/download/a%2Fb?x=2']) {
      const res = await run(castleDoorProxy, path, { headers: { Cookie: headers.Cookie } });
      assert.equal(res.status, 302);
      assert.equal(res.headers.get('Location'), HOME + '/home/' + path);
      assert.equal(res.headers.get('Referrer-Policy'), 'no-referrer');
      assert.equal(res.headers.has('Set-Cookie'), false);
    }
    assert.equal((await run(castleDoorProxy, 'change', { method: 'POST', body: 'private' })).status, 405);
    assert.equal((await run(castleDoorProxy, 'api/v1/change', { method: 'POST', body: 'private' })).status, 401);
    assert.equal((await run(castleDoorProxy, 'api/v1/socket', { headers: { Upgrade: 'websocket' } })).status, 401);
  }
});

test('an app or tab from before the split is told to sign in again, in words it can read', async () => {
  const db = makeD1();
  await addCastle(db);
  const env = makeEnv(db, { EDGE: { fetch: () => assert.fail('unexpected box request') } });
  const call = (method, headers, path = 'api/v1/list') => castleDoorProxy({
    env, request: req(SITE + '/home/' + path, { method, headers }),
    params: { name: 'home', segment: path.split('/')[0], rest: path.split('/').slice(1) }, next: nextFn,
  });
  const app = 'http://tauri.localhost';
  const preflight = await call('OPTIONS', { Origin: app, 'Access-Control-Request-Headers': 'authorization' });
  assert.equal(preflight.status, 204);
  assert.equal(preflight.headers.get('Access-Control-Allow-Origin'), app);
  assert.match(preflight.headers.get('Access-Control-Allow-Methods'), /PUT/);
  for (const [method, headers] of [
    ['GET', { Origin: app, Authorization: 'Bearer old' }],
    ['PUT', { Origin: app, Authorization: 'Bearer old' }],
    ['GET', { 'X-Castle-Door': '1', Cookie: '__Secure-castle=old' }],
    ['GET', { Authorization: 'Bearer phone-watcher' }],
  ]) {
    const res = await call(method, headers);
    assert.equal(res.status, 401);
    assert.equal(res.headers.get('Access-Control-Allow-Origin'), headers.Origin ?? null);
    assert.equal(res.headers.has('Access-Control-Allow-Credentials'), false);
  }
  const stranger = await call('GET', { Origin: 'https://evil.example', Authorization: 'Bearer x' });
  assert.equal(stranger.headers.has('Access-Control-Allow-Origin'), false);
  // A plain link, such as a film or a download, still follows the castle.
  assert.equal((await call('GET', {}, 'api/v1/media/abc')).headers.get('Location'), HOME + '/home/api/v1/media/abc');
});

test('cookie writes and WebSockets require this exact castle Origin, installed clients use no cookies', async () => {
  const edge = makeEdge();
  const call = (method, headers, path = '/home/api/v1/change') => edge.fetch(req(HOME + path, { method, headers }));
  for (const method of ['POST', 'PUT', 'PATCH', 'DELETE', 'GET']) {
    for (const origin of ['', 'null', OTHER, SITE, 'https://tauri.localhost']) {
      const headers = { Cookie: cookie, 'Sec-Fetch-Site': 'same-origin', ...(origin && { Origin: origin }) };
      if (method === 'GET') headers.Upgrade = 'websocket';
      assert.equal((await call(method, headers)).status, 403);
    }
  }
  assert.equal((await call('POST', { Origin: OTHER, Authorization: 'Bearer token' })).status, 403);
  assert.equal((await call('GET', { 'Sec-Fetch-Mode': 'no-cors' }, '/home/enter?t=t')).status, 403);
  assert.equal(edge.received.length, 0);
  assert.equal((await call('POST', { Origin: HOME, Cookie: cookie, 'X-Castle-Door': '1' })).status, 200);
  assert.equal(edge.received[0].headers.origin, SITE);
  assert.equal(edge.received[0].headers['x-castle-door'], '1');
  assert.equal((await call('OPTIONS', { Origin: 'tauri://localhost' })).status, 200);
  assert.equal((await call('POST', { Origin: 'https://tauri.localhost' }, '/home/api/v1/enter')).status, 200);
  assert.equal((await call('POST', { Authorization: 'Bearer native' })).status, 200);
  assert.equal((await call('POST', { Origin: 'tauri://localhost', Authorization: 'Bearer app' })).status, 200);
  assert.equal(edge.received.at(-1).headers.origin, 'tauri://localhost');
});

test('VPC app cookies retain their app scope, and a door logout clears the host cookie', async () => {
  const seen = [];
  const edge = makeEdge({ doorFetch: async (request) => {
    seen.push(request.headers.get('Cookie'));
    const headers = new Headers();
    headers.append('Set-Cookie', 'ui=dark; Path=/home/apps/music/; Secure; HttpOnly');
    headers.append('Set-Cookie', 'bad=1; Path=/home/apps/music/; Domain=dogs.red');
    headers.append('Set-Cookie', '__Host-door=wrong; Path=/; Secure');
    headers.append('Set-Cookie', '__Secure-castle=; Path=/home/; Max-Age=0; SameSite=Lax');
    return new Response(null, { headers });
  } });
  const at = (path, cookies) => edge.fetch(req(HOME + '/home/' + path, { headers: { Cookie: cookies } }));
  const res = await at('apps/music/', '__Host-door=account; __Secure-castle=old; ui=wrong; ' + cookie);
  const lines = res.headers.getSetCookie();
  assert.equal(lines.length, 2);
  assert.match(lines[0], /^__Host-app-.*=dark; Path=\/; Secure; HttpOnly; SameSite=Strict$/);
  assert.equal(lines[1], '__Host-castle=; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=0');
  const jar = cookie + '; ' + lines[0].split(';')[0];
  for (const path of ['apps/music/task', 'apps/music2/', 'api/v1/me']) await at(path, jar);
  assert.deepEqual(seen, ['__Secure-castle=mine', '__Secure-castle=mine; ui=dark', '__Secure-castle=mine', '__Secure-castle=mine']);
});

test('account and TV sessions are strict and host-only, and a castle cannot mutate them', async () => {
  const db = makeD1();
  const env = makeEnv(db, { CASTLE_TV_PASSWORD: 'test' });
  const person = await addPerson(db);
  const started = await startSession(env, person.id);
  assert.match(started.cookie, /^__Host-door=.+; Path=\/; Max-Age=\d+; HttpOnly; Secure; SameSite=Strict$/);
  const Cookie = started.cookie.split(';')[0];
  for (const origin of ['', 'null', HOME, 'https://tauri.localhost']) {
    const headers = { Cookie, 'Sec-Fetch-Site': 'same-origin', ...(origin && { Origin: origin }) };
    for (const path of ['signout', 'session', 'device/start', 'pair/start', 'sessions/revoke-all']) {
      assert.equal((await api(env, path, { method: 'POST', headers })).status, 403, path);
    }
    assert.equal((await tv({ request: req(SITE + '/d', { method: 'POST', headers, body: 'p=test' }), env })).status, 403);
  }
  assert.equal((await api(env, 'me', { headers: { Cookie, Origin: SITE } }, HOME)).status, 403);
  const confirm = await account({ request: req(SITE + '/account?out', { headers: { Cookie } }), env });
  assert.match(await confirm.text(), /action="\/api\/door\/signout\?out"/);
  const headers = { Cookie, Origin: SITE };
  assert.equal((await api(env, 'me', { headers })).status, 200);
  const signedOut = await doorApi({
    env, params: { path: ['signout'] },
    request: req(SITE + '/api/door/signout?out', {
      method: 'POST', headers: { ...headers, 'Content-Type': 'application/x-www-form-urlencoded' },
    }),
  });
  assert.equal(signedOut.headers.get('Location'), '/account?out');
  assert.match(signedOut.headers.get('Set-Cookie'), /Max-Age=0; HttpOnly; Secure; SameSite=Strict/);
  const oldTv = await tv({ request: req(SITE + '/d', { method: 'POST', body: 'p=test' }), env });
  assert.equal(oldTv.status, 303);
  const opened = await tv({ request: req(SITE + '/d', { method: 'POST', headers, body: 'p=test' }), env });
  assert.match(opened.headers.get('Set-Cookie'), /^__Host-castle-tv=.+; Path=\/; Max-Age=\d+; HttpOnly; Secure; SameSite=Strict$/);
});

test('only the public outage check is readable by the castle, and reaches the matching door', async () => {
  const db = makeD1();
  await addCastle(db);
  const env = makeEnv(db);
  const headers = { Origin: HOME };
  const res = await doorApi({ env, params: { path: ['reach'] }, request: req(SITE + '/api/door/reach?castle=home', { headers }) });
  assert.equal(res.headers.get('Access-Control-Allow-Origin'), HOME);
  assert.equal(res.headers.has('Access-Control-Allow-Credentials'), false);
  assert.equal(env.EDGE.received[0].url, 'http://127.0.0.1:8788/home/api/v1/hello');
  assert.equal(env.EDGE.received[0].headers.cookie, undefined);
  const privateRes = await api(env, 'me', { headers });
  assert.equal(privateRes.status, 403);
  assert.equal(privateRes.headers.has('Access-Control-Allow-Origin'), false);
});
