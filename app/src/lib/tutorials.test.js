// node --test src/lib/tutorials.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { Tutorials, tutorialCalls } from './tutorials.js';

/** castle.dogs.red's side, one account: what accounts/lib/tutorials.js keeps. */
function account(kept = { all: false, seen: [] }) {
  const asked = [];
  return {
    asked,
    read: async () => (asked.push('read'), structuredClone(kept)),
    note: async (body) => {
      asked.push(body);
      if (body.all) kept = { all: true, seen: [] };
      else if (!kept.all && !kept.seen.includes(body.section)) kept.seen.push(body.section);
      return structuredClone(kept);
    },
  };
}

test('a tutorial shows once, whatever browser or device comes next', async () => {
  const calls = account();
  const laptop = new Tutorials(calls);
  assert.equal(await laptop.claim('home'), true);
  assert.equal(await laptop.claim('home'), false);
  assert.equal(await new Tutorials(calls).claim('home'), false, 'a new browser');
  assert.equal(await new Tutorials(calls).claim('storage'), true);
});

test('skipping one ends them all, everywhere', async () => {
  const calls = account();
  const laptop = new Tutorials(calls);
  await laptop.claim('home');
  await laptop.endAll();
  assert.equal(await laptop.claim('storage'), false);
  assert.equal(await new Tutorials(calls).claim('storage'), false);
});

test('someone who has had them all is asked about once, and never shown one', async () => {
  const calls = account({ all: true, seen: [] });
  const phone = new Tutorials(calls);
  for (const s of ['home', 'storage', 'theater']) assert.equal(await phone.claim(s), false);
  assert.deepEqual(calls.asked, ['read']);
});

test('when the account does not say, no tutorial shows', async () => {
  const fail = async () => { throw new Error('offline'); };
  assert.equal(await new Tutorials(null).claim('home'), false, 'no account here');
  assert.equal(await new Tutorials({ read: fail, note: fail }).claim('home'), false, 'no internet');
  assert.equal(await new Tutorials({ read: async () => ({ all: false, seen: [] }), note: fail }).claim('home'), false, 'could not be noted');
  assert.equal(await new Tutorials({ read: async () => ({}), note: fail }).claim('home'), false, 'an answer that is not one');
});

test('the website asks by its own cookie; the demo and a box with no account ask nobody', async () => {
  const went = [];
  const fetcher = async (url, init) => (went.push([url, init.credentials]), Response.json({ all: true, seen: [] }));
  const web = tutorialCalls({ isBox: true, cookie: true, door: true }, { fetch: fetcher, origin: 'https://castle.dogs.red' });
  await web.read();
  assert.deepEqual(went, [['https://castle.dogs.red/api/door/tutorials', 'same-origin']]);
  assert.equal(tutorialCalls({}), null);
  assert.equal(tutorialCalls({ isBox: true }), null);
});
