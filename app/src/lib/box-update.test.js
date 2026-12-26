import { test } from 'node:test';
import assert from 'node:assert/strict';
import { updateWords, settled } from './box-update.js';

const READY = { tag: 'box-412', signer: 'Castle releases' };

test('the panel says which build runs, what is ready and how it gets installed', () => {
  const box = updateWords({ current: 'box-411', installs: 'window', ready: READY, last: { at: '2026-12-26 06:21', result: 'ok', text: 'updated' } });
  assert.equal(box.current, 'box-411');
  assert.equal(box.ready, 'box-412 is ready, signed by Castle releases');
  assert.match(box.how, /06:20 window, or now/);
  assert.equal(box.last, '2026-12-26 06:21 · updated');
  assert.equal(box.lastTone, 'text-live');
  assert.equal(box.canAsk, true);
});

test('only a box with the update window can be asked to update now', () => {
  for (const installs of ['hand', 'nightly', 'service']) assert.equal(updateWords({ installs }).canAsk, false, installs);
  assert.equal(updateWords(null).canAsk, false);
  assert.match(updateWords({ installs: 'something new' }).how, /by hand/);
});

test('a box with no news says so, and a problem is shown in its place', () => {
  const quiet = updateWords({ current: null, installs: 'hand', ready: null, problem: null, last: null });
  assert.equal(quiet.current, 'A build made by hand');
  assert.match(quiet.ready, /Nothing newer/);
  assert.equal(quiet.last, '');
  assert.equal(updateWords({ problem: 'GitHub could not be reached' }).ready, 'GitHub could not be reached');
  assert.equal(updateWords({ problem: 'box-9: not signed. It will not be installed.' }).ready, 'box-9: not signed. It will not be installed', 'the panel adds the full stop');
  assert.equal(updateWords({ ready: { tag: 'box-9' } }).ready, 'box-9 is ready, signed by Castle releases');
  assert.equal(updateWords({ last: { at: 'x', result: 'rolled-back', text: 'y' } }).lastTone, 'text-chiral');
});

test('an asked-for update is over when the box reports a new result or a new build', () => {
  const before = { current: 'box-411', last: { at: '2026-12-26 06:21', text: 'updated' } };
  assert.equal(settled(before, null), false, 'the box is restarting');
  assert.equal(settled(before, { ...before }), false);
  assert.equal(settled(before, { current: 'box-412', last: before.last }), true);
  assert.equal(settled(before, { current: 'box-411', last: { at: '2026-12-26 10:04', text: 'Castle: nothing newer to install' } }), true);
  assert.equal(settled(before, { current: 'box-411', last: { at: '2026-12-26 06:21', text: 'Castle: nothing newer to install' } }), true, 'the same minute, another result');
  assert.equal(settled({ current: 'box-411', last: { at: '2026-12-26 10:04:07', text: 'Castle: nothing newer to install' } }, { current: 'box-411', last: { at: '2026-12-26 10:04:31', text: 'Castle: nothing newer to install' } }), true, 'the same result again, seconds later');
  assert.equal(settled({ current: null, last: null }, { current: null, last: null }), false);
});
