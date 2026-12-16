// node --test src/lib/account-switch.test.js
//
// Signing out, being signed out, and one account after another on the same device: the real
// store (compiled by Vite, as the app is) in a stand-in browser. Nothing of one account may be
// left for the next, and signing out of the Castle account must reach castle.dogs.red.
import { test, before, after, beforeEach } from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'vite';

const CASTLE = 'https://castle.dogs.red';
let vite;
let store, door, music, tokens, takeReenter, lastContact, heardVitals, HttpAdapter, whenSignedOut;
let went; // every address the page was sent to, in order

function shelf() {
  const kept = new Map();
  return {
    getItem: (k) => (kept.has(k) ? kept.get(k) : null),
    setItem: (k, v) => kept.set(k, String(v)),
    removeItem: (k) => kept.delete(k),
    clear: () => kept.clear(),
  };
}

const set = (name, value) => Object.defineProperty(globalThis, name, { value, configurable: true, writable: true });

before(async () => {
  set('localStorage', shelf());
  set('sessionStorage', shelf());
  set('location', {
    origin: CASTLE, pathname: '/home/', search: '', hash: '', href: `${CASTLE}/home/`, protocol: 'https:', hostname: 'castle.dogs.red',
    assign: (to) => went.push(['assign', String(to)]),
    replace: (to) => went.push(['replace', String(to)]),
  });
  set('history', { replaceState() {} });
  set('fetch', async () => new Response('{}', { status: 200, headers: { 'Content-Type': 'application/json' } }));
  vite = await createServer({ server: { middlewareMode: true, hmr: false, ws: false, watch: null }, appType: 'custom', logLevel: 'error', optimizeDeps: { noDiscovery: true } });
  ({ store } = await vite.ssrLoadModule('/src/lib/store.svelte.js'));
  ({ door } = await vite.ssrLoadModule('/src/lib/door.svelte.js'));
  ({ music } = await vite.ssrLoadModule('/src/lib/music.svelte.js'));
  ({ tokens, takeReenter } = await vite.ssrLoadModule('/src/lib/account-store.js'));
  ({ lastContact, heardVitals } = await vite.ssrLoadModule('/src/lib/outage.js'));
  ({ HttpAdapter, whenSignedOut } = await vite.ssrLoadModule('/src/lib/box.js'));
});
after(() => vite?.close());

/** A box adapter that answers from here; `more` is what this one does differently. */
function adapterFor(more = {}) {
  return {
    isBox: true, url: `${CASTLE}/home`, door: true, castle: 'home', session: 's',
    listChildren: async () => [], jobs: async () => [], stats: async () => ({ used: 1, quota: null }),
    signOut: async () => true, dispose() {}, stillHeld: () => true, ...more,
  };
}

beforeEach(() => {
  went = [];
  localStorage.clear();
  sessionStorage.clear();
  store.wiping = false;
  store.useAdapter(adapterFor());
});

/** Leaves something of an account everywhere the app keeps it. */
function live() {
  store.items = [{ id: 'People/mom/letter.txt', name: 'letter.txt', kind: 'file' }];
  store.transfers = [{ id: 't', name: 'letter.txt', state: 'done' }];
  store.jobs = [{ id: 'j', name: 'letter.txt', state: 'running' }];
  store.stats = { used: 5, quota: 10 };
  store.myFolder = { id: 'People/mom', name: 'Mom' };
  store.files = { home: 'user/mom', shared: 'shared', spaces: [] };
  door.status = { on: true, requests: [{ person: 'x', status: 'pending' }] };
  door.madeLinks = { a: 'https://castle.dogs.red/home?k=secret' };
  music.queue = [{ id: 'song', title: 'Lullaby' }];
  heardVitals(store.adapter.url, { host: 'bigbox', uptimeSeconds: 5, memoryTotal: 1, memoryUsed: 1 }, true);
}

function nothingLeft() {
  assert.deepEqual([store.items.length, store.transfers.length, store.jobs.length], [0, 0, 0]);
  assert.deepEqual([store.stats, store.myFolder, store.files], [null, null, null]);
  assert.equal(door.status, null);
  assert.deepEqual(door.madeLinks, {});
  assert.equal(music.queue.length, 0);
  assert.equal(lastContact(`${CASTLE}/home`, { admin: true }), null);
}

test('another account finds nothing of the one before it', () => {
  live();
  const run = store.accountRun;
  store.useAdapter(adapterFor({ session: 'next' })); // the same box, the same address
  nothingLeft();
  assert.ok(store.accountRun > run, 'the app asks again who this is');
});

test('what was still on its way for the old account is not taken in', async () => {
  const held = {};
  const wait = (key) => () => new Promise((done) => (held[key] = done));
  store.useAdapter(adapterFor({ listChildren: wait('items'), stats: wait('stats'), jobs: wait('jobs') }));
  store.places = [{ id: 'People/mom', name: 'My files', mode: 'write' }];
  store.path = [{ id: 'People/mom', name: 'My files' }];
  const late = [store.refresh().catch(() => {}), store.loadStats(), store.loadJobs()];
  await new Promise((done) => setTimeout(done, 20));
  store.useAdapter(adapterFor({ session: 'next' }));
  held.items?.([{ id: 'People/mom/letter.txt', name: 'letter.txt', kind: 'file', modified: 1 }]);
  held.stats({ used: 5, quota: 10 });
  held.jobs([{ id: 'j', state: 'running' }]);
  await Promise.all(late);
  assert.ok(held.items, 'the listing was asked for');
  nothingLeft();
});

test('the rest of an upload never goes on into the next account', async () => {
  let finish;
  const next = [];
  store.useAdapter(adapterFor({ createFolder: async (name) => ({ id: name, name }), upload: () => new Promise((done) => (finish = done)) }));
  const file = (name) => ({ name, size: 1 });
  const sending = store.uploadItems([{ path: 'a/one.txt', file: file('one.txt') }, { path: 'b/two.txt', file: file('two.txt') }]);
  while (!finish) await new Promise((done) => setTimeout(done, 5));
  store.useAdapter(adapterFor({ session: 'next', upload: async (files) => next.push(files) }));
  finish([{ id: 'one' }]);
  await sending;
  assert.deepEqual(next, []);
  assert.equal(store.transfers.length, 0);
});

test('signing out in a browser leaves the page on its way to the Castle account’s sign-out', async () => {
  const adapter = new HttpAdapter({ url: `${CASTLE}/home`, door: true, cookie: true, castle: 'home' });
  store.useAdapter(adapter);
  live();
  await store.signOut();
  assert.deepEqual(went, [['assign', `${CASTLE}/account?out`]], 'and nothing sends it elsewhere');
  nothingLeft();
  assert.equal(sessionStorage.getItem('castle-notice'), null, 'nothing is said to whoever signs in next');
});

test('leaving a castle in a browser goes back to the castles the same way', async () => {
  store.useAdapter(new HttpAdapter({ url: `${CASTLE}/home`, door: true, cookie: true, castle: 'home' }));
  await store.leaveCastle();
  assert.deepEqual(went, [['assign', `${CASTLE}/account`]]);
});

test('signing out in the app starts the page again clean', async () => {
  live();
  await store.signOut();
  assert.deepEqual(went, [['replace', '/home/']]);
  nothingLeft();
  assert.match(sessionStorage.getItem('castle-notice'), /Signed out/);
});

test('only a session that ran out goes back in by itself', () => {
  for (const [why, again] of [[{ expired: true }, 'home'], [{ expired: false }, ''], [undefined, '']]) {
    sessionStorage.clear();
    store.wiping = false;
    tokens.write({ token: 'account', person: { id: 'p', name: 'Mom' } });
    store.useAdapter(adapterFor());
    store.lostSession('Your time in this castle ended. Sign in again.', why);
    assert.equal(takeReenter(), again, JSON.stringify(why));
    assert.equal(!!sessionStorage.getItem('castle-notice'), !again, 'someone who must sign in is told why');
  }
});

test('the app hears from the box itself whether a session ran out', async () => {
  const heard = [];
  whenSignedOut((message, why) => heard.push(why));
  const answer = globalThis.fetch;
  try {
    for (const body of ['{"error":"signed out","expired":true}', '{"error":"signed out"}', 'not json']) {
      const adapter = new HttpAdapter({ url: 'http://127.0.0.1:8787', session: 's' });
      adapter.guarded = true;
      adapter.stillHeld = () => true;
      globalThis.fetch = async () => new Response(body, { status: 401 });
      await assert.rejects(adapter.call('/me'), (err) => err.signedOut && err.status === 401);
    }
  } finally {
    globalThis.fetch = answer;
  }
  assert.deepEqual(heard, [{ expired: true }, { expired: false }, { expired: false }]);
});
