import { test } from 'node:test';
import assert from 'node:assert/strict';
import { whichLink, doorOf, nextReset, linkWords } from './outage.js';

const fake = (answers) => async (url) => {
  for (const [part, value] of Object.entries(answers)) if (url.includes(part)) return value;
  return null;
};

test('a door address names its castle; others are not doors', () => {
  assert.deepEqual(doorOf('https://castle.dogs.red/dogs'), { site: 'https://castle.dogs.red', castle: 'dogs' });
  assert.deepEqual(doorOf('https://dogs.box.dogs.red/dogs'), { site: 'https://castle.dogs.red', castle: 'dogs' });
  assert.equal(doorOf('https://other.box.dogs.red/dogs'), null);
  assert.equal(doorOf('https://castle.tail4d7038.ts.net'), null);
  assert.equal(doorOf('https://castle.dogs.red/'), null);
});

test('which link is broken', async () => {
  const url = 'https://castle.dogs.red/dogs';
  assert.equal(await whichLink(url, false, fake({})), 'device');
  assert.equal(await whichLink(url, true, fake({})), 'gone', 'online, but not even the static file');
  assert.equal(await whichLink(url, true, fake({ 'alive.txt': true })), 'site', 'static answers, code does not');
  assert.equal(await whichLink(url, true, fake({ 'alive.txt': true, reach: { site: true, box: false } })), 'box');
  assert.equal(await whichLink(url, true, fake({ 'alive.txt': true, reach: { site: true, box: true } })), 'up');
  assert.equal(await whichLink('https://castle.tail4d7038.ts.net', true, fake({})), 'unknown');
});

test('the limits start over at the next midnight UTC', () => {
  assert.equal(nextReset(Date.UTC(2026, 11, 14, 14, 5)), Date.UTC(2026, 11, 15));
  assert.equal(nextReset(Date.UTC(2026, 11, 14, 23, 59)), Date.UTC(2026, 11, 15));
  assert.ok(linkWords('site').text.includes('fine'));
  assert.equal(linkWords('unknown'), null);
});
