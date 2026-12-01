// node --test src/lib/transfers.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { addTransfers, updateTransfer, clearEnded, countTransfers, jobPercent, transferWord, KEEP_ENDED, isEnded } from './transfers.js';

test('new transfers go on top, waiting, with when they started', () => {
  const one = addTransfers([], [{ id: 'a', kind: 'upload', name: 'a.jpg', size: 10 }], 100);
  const two = addTransfers(one, [{ id: 'b', kind: 'upload', name: 'b.jpg' }], 200);
  assert.deepEqual(two.map((t) => t.id), ['b', 'a']);
  assert.equal(two[0].state, 'waiting');
  assert.equal(two[0].started, 200);
  assert.equal(two[0].size, 0);
  assert.equal(two[0].ended, 0);
});

test('a download handed to the browser has already ended', () => {
  const [t] = addTransfers([], [{ id: 'd', kind: 'download', name: 'film.mkv', state: 'handed' }], 50);
  assert.equal(t.ended, 50);
  assert.ok(isEnded(t));
  assert.equal(transferWord(t), 'To the browser');
});

test('an update changes only that transfer, and an ending stamps the time', () => {
  let list = addTransfers([], [{ id: 'a', kind: 'upload', name: 'a' }, { id: 'b', kind: 'upload', name: 'b' }], 1);
  list = updateTransfer(list, 'a', { state: 'running' }, 5);
  assert.equal(list.find((t) => t.id === 'a').ended, 0);
  list = updateTransfer(list, 'a', { state: 'failed', error: 'The box is full' }, 9);
  const a = list.find((t) => t.id === 'a');
  assert.equal(a.ended, 9);
  assert.equal(a.error, 'The box is full');
  assert.equal(list.find((t) => t.id === 'b').state, 'waiting');
});

test('only so many ended transfers are kept, and running ones never drop', () => {
  let list = addTransfers([], [{ id: 'live', kind: 'upload', name: 'big.mov', state: 'running' }], 0);
  const old = Array.from({ length: KEEP_ENDED + 5 }, (_, i) => ({ id: `e${i}`, kind: 'download', name: `f${i}`, state: 'done' }));
  list = addTransfers(list, old, 1);
  assert.equal(list.filter(isEnded).length, KEEP_ENDED);
  assert.ok(list.some((t) => t.id === 'live'));
  // the newest ended ones stay
  assert.ok(list.some((t) => t.id === 'e0'));
  assert.ok(!list.some((t) => t.id === `e${KEEP_ENDED + 4}`));
});

test('clearing keeps only what is still going', () => {
  let list = addTransfers([], [{ id: 'a', kind: 'upload', name: 'a' }, { id: 'b', kind: 'upload', name: 'b', state: 'done' }]);
  list = clearEnded(list);
  assert.deepEqual(list.map((t) => t.id), ['a']);
});

test('the header counts what is going and what failed', () => {
  const list = [
    { state: 'waiting' }, { state: 'running' }, { state: 'failed' }, { state: 'done' }, { state: 'handed' }, { state: 'stopped' },
  ];
  assert.deepEqual(countTransfers(list), { active: 2, failed: 1 });
});

test('a box job reads as a share when it knows its total', () => {
  assert.equal(jobPercent({ bytes: 0, bytesTotal: 0 }), null);
  assert.equal(jobPercent({ bytes: 50, bytesTotal: 200 }), 25);
  assert.equal(jobPercent({ bytes: 300, bytesTotal: 200 }), 100);
  assert.equal(jobPercent(null), null);
});

test('words for each state, downloads in their own words', () => {
  assert.equal(transferWord({ kind: 'upload', state: 'running' }), 'Sending');
  assert.equal(transferWord({ kind: 'download', state: 'running' }), 'Saving');
  assert.equal(transferWord({ kind: 'download', state: 'done' }), 'Saved');
  assert.equal(transferWord({ kind: 'upload', state: 'stopped' }), 'Not sent');
});
