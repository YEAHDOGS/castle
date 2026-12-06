import { test } from 'node:test';
import assert from 'node:assert/strict';
import { boxName, whyDown, lastDown, noContact, spanWords } from './outage.js';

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

test('the last time off is the newest start and the stop before it', () => {
  const H = 3_600_000;
  const log = [
    { at: 50 * H, action: 'download.finished' },
    { at: 44 * H, action: 'box.started' },
    { at: 44 * H, action: 'castle.started' },
    { at: 0, action: 'box.power-lost' },
    { at: -10 * H, action: 'box.started' },
  ];
  assert.deepEqual(lastDown(log), { from: 0, to: 44 * H, ms: 44 * H, clean: false });
  assert.equal(lastDown([{ at: 5, action: 'box.started' }]), null);
  assert.equal(lastDown([]), null);
  assert.equal(lastDown([{ at: 9, action: 'box.started' }, { at: 1, action: 'box.shutdown' }]).clean, true);
});

test('a box never heard from still gets an outage record, counting from the first try', () => {
  const r = noContact('https://castle.dogs.red', 123);
  assert.equal(r.at, 123);
  assert.equal(r.unknown, true);
  assert.equal(r.name, 'Castle dogs');
});

test('spans read in the biggest two units', () => {
  assert.equal(spanWords(44 * 3_600_000 + 6 * 60_000), '1 d 20 h');
  assert.equal(spanWords(3 * 3_600_000 + 7 * 60_000), '3 h 07 min');
  assert.equal(spanWords(42_000), '42 s');
});
