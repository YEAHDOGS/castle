import { test } from 'node:test';
import assert from 'node:assert/strict';
import { ticketOf, nextRate, percentOf, timeLeft, progressLine, readDownload } from './download-progress.js';

const T = '0123456789abcdef0123456789abcdef';

test('a download link gives its ticket, anything else gives none', () => {
  assert.equal(ticketOf(`/api/v1/download/${T}`), T);
  assert.equal(ticketOf(`https://box/api/v1/download/${T}?x=1`), T);
  assert.equal(ticketOf('/api/v1/download/short'), '');
  assert.equal(ticketOf(`/api/v1/download/${T.slice(0, 31)}z`), '');
  assert.equal(ticketOf(undefined), '');
});

test('the speed comes from two readings and is smoothed after that', () => {
  assert.equal(nextRate(null, 100, 1000), 0);
  assert.equal(nextRate({ sent: 0, at: 1000, rate: 0 }, 2_000_000, 3000), 1_000_000);
  const smoothed = nextRate({ sent: 2_000_000, at: 3000, rate: 1_000_000 }, 2_000_000, 4000);
  assert.ok(smoothed > 0 && smoothed < 1_000_000, 'a stalled second slows it, not to nothing');
  assert.equal(nextRate({ sent: 50, at: 1000, rate: 7 }, 10, 2000), 7, 'a restart keeps the old speed');
});

test('the share done stops short of 100 until the box says it is done', () => {
  assert.equal(percentOf({ state: 'sending', sent: 50, size: 100 }), 50);
  assert.equal(percentOf({ state: 'sending', sent: 120, size: 100 }), 99);
  assert.equal(percentOf({ state: 'sending', sent: 1, size: null }), null);
  assert.equal(percentOf({ state: 'done', sent: 3, size: null }), 100);
});

test('the line says how much of how much, how fast and how long', () => {
  const d = { state: 'sending', sent: 1024 * 1024 * 100, size: 1024 ** 3, exact: true, rate: 10 * 1024 * 1024 };
  assert.equal(progressLine(d), '100 MB of 1.0 GB · 10.0 MB/s · 2 min left');
  assert.equal(timeLeft({ ...d, rate: 0 }), '');
  assert.match(progressLine({ ...d, exact: false }), /of about 1\.0 GB/);
  assert.equal(progressLine({ state: 'waiting', sent: 0, size: null }), 'Starting…');
  assert.equal(progressLine({ state: 'done', sent: 2048, size: 2048, started: 1000, ended: 4000 }), 'Saved · 2.0 KB in 3 s');
  assert.match(progressLine({ state: 'stopped', sent: 10, size: 100, exact: true }), /^Stopped at 10 B of 100 B/);
});

test('a reading updates a download; a missing one ends it', () => {
  let d = { ticket: T, state: 'waiting', sent: 0, size: null, rate: 0, at: 0, started: 0 };
  d = readDownload(d, { state: 'sending', sent: 0, size: 1000, exact: true, started: 5, ended: 0 }, 1000);
  assert.equal(d.state, 'sending');
  d = readDownload(d, { state: 'sending', sent: 500, size: 1000, exact: true, started: 5, ended: 0 }, 2000);
  assert.equal(d.rate, 500);
  d = readDownload(d, { state: 'sending', sent: 100, size: 1000, exact: true, started: 9, ended: 0 }, 3000);
  assert.equal(d.rate, 0, 'started over: the speed starts over');
  assert.equal(readDownload(d, null, 4000).state, 'stopped');
  assert.equal(readDownload({ ...d, state: 'waiting' }, null, 4000).state, 'gone');
});
