// node --test src/lib/locked.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { freeName, joinPath, passphraseProblem, viewerOf } from './locked.js';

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
