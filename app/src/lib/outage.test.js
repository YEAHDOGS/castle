import { test } from 'node:test';
import assert from 'node:assert/strict';
import { boxName, whyDown } from './outage.js';

test('a box is named from its address, or its host where the address is a number', () => {
  assert.equal(boxName('https://castle.dogs.red', ''), 'Castle dogs');
  assert.equal(boxName('http://100.126.21.33:8787', 'wellacruz-linux'), 'Wellacruz-linux');
  assert.equal(boxName('http://127.0.0.1:8787', ''), 'Castle');
});

test('the reason is the box’s last words only when it said them as it went', () => {
  const at = 1_000_000_000;
  const said = (action, ago) => ({ at, entries: [{ at: at - ago, action, detail: 'x.' }] });
  assert.equal(whyDown(said('box.shutdown', 1000), true).said, true);
  assert.equal(whyDown(said('network.lost', 1000), true).said, true);
  assert.equal(whyDown(said('network.back', 1000), true).said, false);
  assert.equal(whyDown(said('box.shutdown', 60 * 60_000), true).said, false);
  assert.match(whyDown(said('box.shutdown', 1000), false).text, /This device is offline/);
});
