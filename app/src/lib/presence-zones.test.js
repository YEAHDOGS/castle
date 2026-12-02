import { test } from 'node:test';
import assert from 'node:assert/strict';
import { counts, split, leaveOut, MAX_IGNORE } from './presence-zones.js';

const fan = { x1: 500, y1: 1500, x2: 1500, y2: 2500 };

test('reach and areas decide what counts, edges included', () => {
  assert.ok(counts(0, [], { x: 0, y: 9000 }), 'no reach is the whole range');
  assert.ok(counts(4000, [], { x: 0, y: 4000 }));
  assert.ok(!counts(4000, [], { x: 3000, y: 3000 }), '4.2 m is past a 4 m reach');
  assert.ok(!counts(0, [fan], { x: 500, y: 2500 }), 'a corner of an area is inside it');
  assert.ok(counts(0, [fan], { x: 499, y: 2000 }));
});

test('split keeps the order of each part', () => {
  const r = split(4000, [fan], [{ x: 1000, y: 2000 }, { x: -800, y: 1800 }, { x: 0, y: 5000 }]);
  assert.deepEqual(r.kept, [{ x: -800, y: 1800 }]);
  assert.deepEqual(r.ignored, [{ x: 1000, y: 2000 }, { x: 0, y: 5000 }]);
});

test('leave out what it sees now: squares around blips, never below the sensor, at most four', () => {
  assert.deepEqual(leaveOut([], [{ x: 100, y: 300 }]), [{ x1: -300, y1: 0, x2: 500, y2: 700 }]);
  const many = leaveOut([fan, fan, fan], [{ x: 0, y: 2000 }, { x: 0, y: 3000 }]);
  assert.equal(many.length, MAX_IGNORE);
  assert.deepEqual(many.at(-1), { x1: -400, y1: 2600, x2: 400, y2: 3400 });
});
