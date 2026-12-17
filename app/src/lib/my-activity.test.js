// My Activity on the device: one account's feed, never carried over to the next account, and
// only the fields Home shows (lib/my-activity.js).

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { DEFAULT_LIMIT, FRESH_MS, MAX_LIMIT, accountKey, activityTone, activityWords, clampLimit, cleanFeed, cleanItem, createMyActivity } from './my-activity.js';

const BOX = 'https://castle.dogs.red/home';

const item = (over = {}) => ({ id: 't1', source: 'transfer', kind: 'upload', status: 'done', title: 'beach.jpg', place: 'Photos', device: 'Phone', bytes: 50, totalBytes: 100, at: 2000, started: 1000, ...over });

/** A box that answers each account its own feed and notes what it was asked. */
function fakeBox(feeds) {
  const asked = [];
  const waiting = [];
  const box = {
    asked,
    who: 'p_sam',
    hold: false,
    release() {
      for (const go of waiting.splice(0)) go();
    },
    async call(path, init = {}) {
      asked.push({ path, who: box.who, init });
      const answer = feeds[box.who] || [];
      if (box.hold) await new Promise((go) => waiting.push(go));
      return { json: async () => answer };
    },
  };
  return box;
}

function world(feeds = { p_sam: [item()], p_alex: [item({ id: 'a1', title: 'alex-taxes.pdf', place: 'Documents' })] }) {
  const box = fakeBox(feeds);
  const state = { who: { boxUrl: BOX, personId: 'p_sam' }, time: 1_000_000 };
  const activity = createMyActivity({ box, account: () => state.who, now: () => state.time });
  const signIn = (personId, boxUrl = BOX) => {
    state.who = personId ? { boxUrl, personId } : null;
    box.who = personId;
  };
  return { box, state, activity, signIn };
}

test('the limit asked for is a whole number the box takes', () => {
  assert.equal(clampLimit(undefined), DEFAULT_LIMIT);
  assert.equal(clampLimit('abc'), DEFAULT_LIMIT);
  assert.equal(clampLimit(NaN), DEFAULT_LIMIT);
  assert.equal(clampLimit(0), 1);
  assert.equal(clampLimit(-5), 1);
  assert.equal(clampLimit(12.9), 12);
  assert.equal(clampLimit('25'), 25);
  assert.equal(clampLimit(1e9), MAX_LIMIT);
  assert.equal(clampLimit(Infinity), DEFAULT_LIMIT);
});

test('the box is asked for my activity, with the limit, and nothing else', async () => {
  const { box, activity } = world();
  const feed = await activity.load({ limit: 20 });
  assert.equal(box.asked.length, 1);
  assert.equal(box.asked[0].path, '/my-activity?limit=20');
  assert.deepEqual(Object.keys(box.asked[0].init), [], 'no body, no person, no filter: the box knows who asks');
  assert.equal(feed.length, 1);
  assert.equal(feed[0].title, 'beach.jpg');
  await activity.load({ limit: 'x; DROP', force: true });
  assert.equal(box.asked[1].path, `/my-activity?limit=${DEFAULT_LIMIT}`);
  await activity.load({ limit: 99999, force: true });
  assert.equal(box.asked[2].path, `/my-activity?limit=${MAX_LIMIT}`);
});

test('a fresh feed is shown again without asking, an old one is asked for', async () => {
  const { box, state, activity } = world();
  await activity.load({ limit: 50 });
  await activity.load({ limit: 50 });
  await activity.load({ limit: 10 });
  assert.equal(box.asked.length, 1, 'kept, and a smaller limit is part of it');
  assert.equal((await activity.load({ limit: 10 })).length, 1);
  await activity.load({ limit: 200 });
  assert.equal(box.asked.length, 2, 'more than was kept: asked');
  state.time += FRESH_MS + 1;
  await activity.load({ limit: 50 });
  assert.equal(box.asked.length, 3, 'too old: asked');
  await activity.load({ limit: 50, force: true });
  assert.equal(box.asked.length, 4);
  // What is handed out is a copy: changing it changes nothing kept.
  const mine = await activity.load({ limit: 50 });
  mine.length = 0;
  assert.equal((await activity.load({ limit: 50 })).length, 1);
  assert.equal(activity.cached().items.length, 1);
});

test('two asks at once are one call', async () => {
  const { box, activity } = world();
  box.hold = true;
  const both = [activity.load(), activity.load()];
  await Promise.resolve();
  box.release();
  const [a, b] = await Promise.all(both);
  assert.equal(box.asked.length, 1);
  assert.deepEqual(a, b);
  assert.notEqual(a, b, 'each caller has its own list');
});

test("the next account never sees the last account's feed", async () => {
  const { box, activity, signIn } = world();
  assert.equal((await activity.load())[0].title, 'beach.jpg');
  assert.equal(activity.cached().items[0].title, 'beach.jpg');

  // Alex signs in on the same device. Nothing of Sam's is answered, even before any reset.
  signIn('p_alex');
  assert.equal(activity.cached(), null);
  const alex = await activity.load();
  assert.equal(box.asked.length, 2, 'asked again: nothing kept is another account\'s');
  assert.deepEqual(alex.map((i) => i.title), ['alex-taxes.pdf']);

  // Back to Sam: Alex's is gone too.
  signIn('p_sam');
  assert.equal(activity.cached(), null);
  assert.deepEqual((await activity.load()).map((i) => i.title), ['beach.jpg']);

  // The same person on another castle is another account.
  signIn('p_sam', 'https://castle.dogs.red/other');
  assert.equal(activity.cached(), null);
  await activity.load();
  assert.equal(box.asked.length, 4);
});

test('signed out: an empty feed, the box is not asked, and nothing is kept', async () => {
  const { box, activity, signIn } = world();
  await activity.load();
  signIn(null);
  assert.equal(activity.cached(), null);
  assert.deepEqual(await activity.load(), []);
  assert.deepEqual(await activity.load({ force: true }), []);
  assert.equal(box.asked.length, 1);
  // Signing in again starts from nothing.
  signIn('p_sam');
  assert.equal(activity.cached(), null);
  for (const nobody of [{ boxUrl: BOX }, { personId: 'p_sam' }, { boxUrl: '', personId: 'p_sam' }, { boxUrl: BOX, personId: 7 }, undefined]) {
    assert.equal(accountKey(nobody?.boxUrl, nobody?.personId), '');
  }
  assert.notEqual(accountKey(BOX, 'p_sam'), accountKey(BOX, 'p_alex'));
  assert.equal(accountKey(`${BOX}/`, 'p_sam'), accountKey(BOX, 'p_sam'));
});

test('an answer that arrives after the account changed is thrown away', async () => {
  const { box, activity, signIn } = world();
  box.hold = true;
  const sams = activity.load();
  await Promise.resolve();
  // Sam signs out and Alex signs in while the box is still answering Sam.
  signIn('p_alex');
  activity.reset();
  box.release();
  assert.deepEqual(await sams, [], 'not shown to anyone');
  assert.equal(activity.cached(), null, 'and not kept for Alex');
  box.hold = false;
  assert.deepEqual((await activity.load()).map((i) => i.title), ['alex-taxes.pdf']);

  // The same without a reset: the account is asked again when the answer lands.
  box.hold = true;
  const alexs = activity.load({ force: true });
  await Promise.resolve();
  signIn('p_sam');
  box.release();
  assert.deepEqual(await alexs, []);
  assert.equal(activity.cached(), null);
});

test('an aborted Home read cannot refill the cache even if the adapter still answers', async () => {
  const { box, activity } = world();
  const controller = new AbortController();
  box.hold = true;
  const pending = activity.load({ signal: controller.signal });
  controller.abort();
  box.release();
  assert.deepEqual(await pending, []);
  assert.equal(activity.cached(), null);
  assert.deepEqual(await activity.load({ signal: controller.signal }), []);
  assert.equal(box.asked.length, 1);
});

test('reset drops everything, at once', async () => {
  const { box, activity } = world();
  await activity.load();
  activity.reset();
  assert.equal(activity.cached(), null);
  await activity.load();
  assert.equal(box.asked.length, 2);
});

test('nothing is ever written to the device\'s storage', async () => {
  const touched = [];
  const spy = () => new Proxy({}, { get: (_, name) => (...args) => void touched.push([name, ...args]) });
  const had = { local: Object.getOwnPropertyDescriptor(globalThis, 'localStorage'), session: Object.getOwnPropertyDescriptor(globalThis, 'sessionStorage') };
  Object.defineProperty(globalThis, 'localStorage', { value: spy(), configurable: true });
  Object.defineProperty(globalThis, 'sessionStorage', { value: spy(), configurable: true });
  try {
    const { activity, signIn } = world();
    await activity.load();
    activity.cached();
    signIn('p_alex');
    await activity.load({ force: true });
    activity.reset();
  } finally {
    for (const [name, was] of [['localStorage', had.local], ['sessionStorage', had.session]]) {
      if (was) Object.defineProperty(globalThis, name, was);
      else delete globalThis[name];
    }
  }
  assert.deepEqual(touched, []);
});

test('only the fields Home shows are taken from an item', () => {
  const cleaned = cleanItem(item({
    person: 'alex',
    owner: 'p_owner',
    ip: '203.0.113.9',
    disk: 'D:\\Vault\\alex\\Photos',
    from: 'C:\\Users\\alex\\Desktop',
    admin: true,
    session: 'abc',
    __proto__: { polluted: true },
  }));
  assert.deepEqual(Object.keys(cleaned).sort(), ['at', 'bytes', 'device', 'error', 'id', 'kind', 'live', 'place', 'progress', 'source', 'started', 'status', 'title', 'totalBytes']);
  assert.deepEqual(cleaned, { id: 't1', source: 'transfer', kind: 'upload', status: 'done', title: 'beach.jpg', place: 'Photos', device: 'Phone', bytes: 50, totalBytes: 100, at: 2000, started: 1000, error: '', live: false, progress: 0.5 });
  assert.ok(!JSON.stringify(cleaned).includes('203.0.113.9'));
  assert.ok(!JSON.stringify(cleaned).includes('alex'));
});

test('what is not an item is not shown as one', () => {
  for (const bad of [null, undefined, 'x', 7, [], {}, item({ id: '' }), item({ id: 5 }), item({ source: 'audit' }), item({ kind: 'signin' }), item({ status: 'weird' }), item({ kind: undefined })]) {
    assert.equal(cleanItem(bad), null, JSON.stringify(bad));
  }
  // Nothing of Lock, whatever the box sent.
  assert.equal(cleanItem(item({ place: '.castle/lock/blobs' })), null);
  assert.equal(cleanItem(item({ place: 'D:\\Vault\\.castle\\LOCK' })), null);
  assert.equal(cleanItem(item({ title: '/vault/.castle/lock/manifest' })), null);
  assert.ok(cleanItem(item({ place: 'Photos/lock' })), 'a folder that is only called lock is a folder');
  // Numbers that are not numbers, and text that is not text.
  const odd = cleanItem(item({ bytes: -4, totalBytes: 'many', at: 'now', started: NaN, device: 9, error: null, title: 'a\u0000b\u202ec\u0007', place: 'x'.repeat(1000) }));
  assert.equal(odd.bytes, 0);
  assert.equal(odd.totalBytes, null);
  assert.equal(odd.progress, null);
  assert.equal(odd.at, 0);
  assert.equal(odd.started, 0);
  assert.equal(odd.device, '');
  assert.equal(odd.error, '');
  assert.equal(odd.title, 'abc', 'no control or direction-turning characters reach the page');
  assert.equal(odd.place.length, 300);
  assert.equal(cleanItem(item({ bytes: 500, totalBytes: 100 })).progress, 1, 'never more than all of it');
  assert.equal(cleanItem(item({ totalBytes: 0 })).progress, null);
  assert.equal(cleanItem(item({ status: 'running' })).live, true);
  assert.equal(cleanItem(item({ source: 'backup', kind: 'backup', status: 'verifying' })).live, true);
});

test('a feed is newest first, each item once, and no longer than asked', () => {
  const feed = cleanFeed([
    item({ id: 'old', at: 100 }),
    'junk',
    item({ id: 'new', at: 900 }),
    item({ id: 'new', at: 900, title: 'twice' }),
    item({ id: 'mid', at: 500 }),
    item({ id: 'new', source: 'backup', kind: 'backup', status: 'verified', at: 400 }),
    item({ id: 'bad', kind: 'nope', at: 9999 }),
  ]);
  assert.deepEqual(feed.map((i) => `${i.source}:${i.id}`), ['transfer:new', 'transfer:mid', 'backup:new', 'transfer:old']);
  assert.equal(feed[0].title, 'beach.jpg', 'the first of two with one id');
  assert.equal(cleanFeed(Array.from({ length: 30 }, (_, i) => item({ id: `i${i}`, at: i })), 10).length, 10);
  assert.equal(cleanFeed(Array.from({ length: 30 }, (_, i) => item({ id: `i${i}`, at: i })), 10)[0].id, 'i29');
  for (const not of [null, undefined, {}, 'feed', { items: [item()] }]) assert.deepEqual(cleanFeed(not), []);
});

test('what happened, in words', () => {
  assert.equal(activityWords(item()), 'Uploaded');
  assert.equal(activityWords(item({ status: 'running' })), 'Uploading');
  assert.equal(activityWords(item({ kind: 'download', status: 'failed' })), 'Download failed');
  assert.equal(activityWords(item({ kind: 'fetch', status: 'stopped' })), 'Fetch stopped');
  assert.equal(activityWords(item({ kind: 'backup', status: 'verifying' })), 'Checking the backup');
  assert.equal(activityWords(item({ kind: 'copy', status: 'verified' })), 'Copied and checked');
  assert.equal(activityWords(item({ kind: 'upload', status: 'verified' })), '', 'a pair the box never sends has no words');
  assert.equal(activityWords(null), '');
  assert.equal(activityWords({ kind: 'constructor', status: 'name' }), '');
  assert.equal(activityTone(item()), 'ok');
  assert.equal(activityTone(item({ status: 'verified' })), 'ok');
  assert.equal(activityTone(item({ status: 'sending' })), 'live');
  assert.equal(activityTone(item({ status: 'failed' })), 'failed');
  assert.equal(activityTone(item({ status: 'stopped' })), 'stopped');
});

test('a box that cannot be reached says so, and nothing wrong is kept', async () => {
  const { box, activity } = world();
  await activity.load();
  box.call = async () => {
    throw Object.assign(new Error('The box cannot be reached'), { unreachable: true });
  };
  await assert.rejects(activity.load({ force: true }), /cannot be reached/);
  assert.equal(activity.cached().items[0].title, 'beach.jpg', 'what was shown before is still theirs to see');
  // And asking again asks again: a failure is not remembered as an answer.
  box.call = async () => ({ json: async () => [item({ id: 't2', title: 'later.jpg', at: 5000 })] });
  assert.deepEqual((await activity.load({ force: true })).map((i) => i.title), ['later.jpg']);
});
