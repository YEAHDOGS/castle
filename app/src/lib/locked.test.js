// node --test src/lib/locked.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { freeName, joinPath, movedPercent, movedWords, passphraseProblem, pinOnly, pinProblem, viewerOf } from './locked.js';

test('a passphrase is long enough and typed the same twice', () => {
  assert.ok(passphraseProblem('short', 'short'));
  assert.ok(passphraseProblem('long enough', 'long enougH'));
  assert.ok(passphraseProblem('x'.repeat(300), 'x'.repeat(300)));
  assert.equal(passphraseProblem('four random words here', 'four random words here'), '');
});

test('a taken name gets a number, before its ending', () => {
  const taken = new Set(['will.pdf', 'will (2).pdf', 'Papers', '.env']);
  assert.equal(freeName('new.pdf', taken), 'new.pdf');
  assert.equal(freeName('will.pdf', taken), 'will (3).pdf');
  assert.equal(freeName('Papers', taken), 'Papers (2)');
  assert.equal(freeName('.env', taken), '.env (2)');
  assert.equal(joinPath('', 'Papers', 'will.pdf'), 'Papers/will.pdf');
});

test('only what is safe and small enough is shown in place', () => {
  assert.equal(viewerOf({ mime: 'image/png', size: 10 }), 'image');
  assert.equal(viewerOf({ mime: 'text/plain; charset=utf-8', size: 10 }), 'text');
  assert.equal(viewerOf({ mime: 'image/svg+xml', size: 10 }), '');
  assert.equal(viewerOf({ mime: 'application/pdf', size: 10 }), '');
  assert.equal(viewerOf({ mime: 'video/mp4', size: 4 * 1024 ** 3 }), '');
});

test('a PIN is four to eight digits, typed the same twice', () => {
  assert.equal(pinProblem('0042', '0042'), '');
  assert.equal(pinProblem('12345678', '12345678'), '');
  for (const wrong of ['', '123', '123456789', '12a4']) assert.ok(pinProblem(wrong, wrong), wrong);
  assert.ok(pinProblem('0042', '0043'));
  assert.equal(pinOnly('12 34-a5'), '12345');
  assert.equal(pinOnly('1234567890'), '12345678');
});

test('a move says how far it is and how it went', () => {
  assert.equal(movedPercent({ bytes: 200, bytesDone: 50 }), 25);
  assert.equal(movedPercent({ files: 4, filesDone: 1 }), 25);
  assert.equal(movedPercent(), 0);
  assert.match(movedWords({ filesDone: 445 }), /^445 files moved into Locked\. The originals are wiped and gone\.$/);
  assert.match(movedWords({ filesDone: 1, leftCount: 1 }), /1 file moved.*1 thing stayed where it was:$/);
  assert.match(movedWords({ stopped: 'storage error: nothing was changed' }), /^Storage error: nothing was changed\.$/);
  assert.ok(movedWords({}));
});
