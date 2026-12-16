import test from 'node:test';
import assert from 'node:assert/strict';
import { boxWords, notMadeYet } from './box-words.js';

test('a bare "not found" is never shown to anyone', () => {
  for (const said of ['not found', 'Not found', ' NOT FOUND. ', '', undefined, null]) {
    assert.equal(boxWords(404, said), 'That is not there any more.');
  }
  assert.equal(boxWords(500, 'not found'), 'That is not there any more.');
});

test('words that say something are kept as the box said them', () => {
  assert.equal(boxWords(404, 'that phone is not plugged in'), 'that phone is not plugged in');
  assert.equal(boxWords(409, 'that name is already taken'), 'that name is already taken');
  assert.equal(boxWords(502, ''), 'Box error 502');
  assert.equal(boxWords(502, { odd: true }), 'Box error 502');
});

test('only the person\'s own folder, and only when it is missing, counts as empty', () => {
  const mine = { id: 'People/owner', name: 'Brando' };
  assert.equal(notMadeYet({ status: 404 }, 'People/owner', mine), true);
  assert.equal(notMadeYet({ status: 403 }, 'People/owner', mine), false);
  assert.equal(notMadeYet({ unreachable: true }, 'People/owner', mine), false);
  assert.equal(notMadeYet({ status: 404 }, 'People/owner/Photos', mine), false);
  assert.equal(notMadeYet({ status: 404 }, 'People/owner', null), false);
});
