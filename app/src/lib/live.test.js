import { test } from 'node:test';
import assert from 'node:assert/strict';
import { liveOff } from './live.js';

test('only a 409 that says live is off switches to asking now and then', () => {
  assert.equal(liveOff(new Response('{}', { status: 409, headers: { 'X-Castle-Live': 'off' } })), true);
  assert.equal(liveOff(new Response('{}', { status: 409 })), false);
  assert.equal(liveOff(new Response('{}', { status: 200, headers: { 'X-Castle-Live': 'off' } })), false);
  assert.equal(liveOff(null), false);
});
