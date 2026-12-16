// node --test src/lib/tray.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { percentOf, rateWords, sizeWords, nextRates, transferItems, transferReadings, backupItems, backupReadings, arrange, summarize, activityWords, tooltipText, stateWord, demoItems, TOOLTIP_MAX, RECENT } from './tray.js';

const MB = 1024 * 1024;

test('a percent is whole, never 100 before every byte is there, and unknown without a size', () => {
  assert.equal(percentOf(0, 100), 0);
  assert.equal(percentOf(41.9, 100), 41);
  assert.equal(percentOf(99.99, 100), 99);
  assert.equal(percentOf(100, 100), 100);
  assert.equal(percentOf(120, 100), 100);
  assert.equal(percentOf(5, 0), null);
  assert.equal(percentOf(5, null), null);
  assert.equal(percentOf(null, 10), null);
});

test('speeds and sizes in words', () => {
  assert.equal(rateWords(18 * MB), '18.0 MB/s');
  assert.equal(rateWords(0), '');
  assert.equal(sizeWords(512 * MB, 2048 * MB), '512 MB of 2.0 GB');
  assert.equal(sizeWords(3 * MB, 0), '3.0 MB');
});

test('a speed comes from two readings, smoothed, and starts over when the bytes go back', () => {
  const first = nextRates({}, [{ key: 'a', bytes: 0 }], 1000);
  assert.equal(first.a.rate, 0, 'one reading says no speed yet');
  const second = nextRates(first, [{ key: 'a', bytes: 10 * MB }], 2000);
  assert.equal(second.a.rate, 10 * MB);
  const third = nextRates(second, [{ key: 'a', bytes: 30 * MB }], 3000);
  assert.equal(third.a.rate, 15 * MB, 'half the old speed and half the new');
  const back = nextRates(third, [{ key: 'a', bytes: 1 * MB }], 4000);
  assert.equal(back.a.rate, 0);
  const stale = nextRates(second, [{ key: 'a', bytes: 40 * MB }], 60_000);
  assert.equal(stale.a.rate, 0, 'readings too far apart say nothing');
  assert.deepEqual(Object.keys(nextRates(third, [{ key: 'b', bytes: 1 }], 5000)), ['b'], 'what stopped moving is forgotten');
});

const row = (over) => ({ id: 'r', kind: 'upload', person: 'mom', device: 'Chrome on Windows', name: 'a.jpg', place: 'People/mom/Pictures/a.jpg', from: 'a.jpg', bytes: 5, size: 10, batch: '', batchName: '', started: 1000, ...over });

test('only the signed-in person’s own transfers, and none when it is not known who that is', () => {
  const running = [row({ id: '1', person: 'mom' }), row({ id: '2', person: 'dad', name: 'secret.jpg' }), row({ id: '3', person: 'MOM', name: 'b.jpg' })];
  const mine = transferItems({ running, me: 'mom' });
  assert.deepEqual(mine.map((i) => i.name).sort(), ['a.jpg', 'b.jpg']);
  assert.deepEqual(transferItems({ running, me: '' }), []);
  assert.deepEqual(transferItems({ running, me: null }), []);
  assert.deepEqual(transferReadings(running, ''), []);
});

test('a backup job’s files show as the job, not as uploads', () => {
  const running = [row({ id: '1', batch: 'job-1', batchName: 'Setup' }), row({ id: '2', name: 'plain.jpg' })];
  const history = [{ ...row({ id: '3', name: 'fg-01.bin' }), seq: 1, outcome: 'done', at: 2000, mineOnly: true }];
  const items = transferItems({ running, history, me: 'mom', jobIds: new Set(['job-1']) });
  assert.deepEqual(items.map((i) => i.name), ['plain.jpg']);
  assert.deepEqual(transferReadings(running, 'mom', new Set(['job-1'])).length, 1);
});

test('a transfer item has its name, where from and to, size, percent, speed and state', () => {
  const running = [row({ id: '1', kind: 'upload', bytes: 41 * MB, size: 100 * MB })];
  const rates = { 't:one:1:': { rate: 18 * MB } };
  const [up] = transferItems({ running, me: 'mom', rates });
  assert.equal(up.name, 'a.jpg');
  assert.equal(up.from, 'Chrome on Windows');
  assert.equal(up.to, 'People/mom/Pictures/a.jpg');
  assert.equal(up.total, 100 * MB);
  assert.equal(up.percent, 41);
  assert.equal(up.rate, 18 * MB);
  assert.equal(up.state, 'running');
  assert.equal(stateWord(up), 'Uploading');

  const [down] = transferItems({ running: [row({ id: '2', kind: 'download', place: 'People/mom/film.mkv', device: 'Phone' })], me: 'mom' });
  assert.equal(down.from, 'People/mom/film.mkv');
  assert.equal(down.to, 'Phone');
  assert.equal(stateWord(down), 'Downloading');
});

test('files sent together are one item, in their common folder, and an ended one says how it went', () => {
  const history = [
    { ...row({ id: 'a', batch: 'b1', batchName: 'Trip', place: 'Shared/Trip/a.jpg', bytes: 10, size: 10 }), seq: 2, outcome: 'done', at: 3000 },
    { ...row({ id: 'b', batch: 'b1', batchName: 'Trip', place: 'Shared/Trip/day 2/b.jpg', bytes: 4, size: 10, error: 'The box is full' }), seq: 1, outcome: 'failed', at: 2500 },
  ];
  const [trip] = transferItems({ history, me: 'mom' });
  assert.equal(trip.name, 'Trip');
  assert.equal(trip.to, 'Shared/Trip');
  assert.equal(trip.files, 2);
  assert.equal(trip.state, 'failed');
  assert.equal(trip.error, 'The box is full');
  assert.equal(trip.percent, 70);
  assert.equal(trip.ended, 3000);
  assert.ok(trip.rate > 0, 'an ended transfer keeps its average speed');
});

const job = (over) => ({ id: 'j1', name: 'Setup', mode: 'backup', source: 'D:\\Setup', device: 'Castle on DESKTOP', place: 'Backups/Setup', state: 'sending', created: 5000, updated: 6000, filesLanded: 3, filesTotal: 10, bytesLanded: 30 * MB, bytesTotal: 100 * MB, steps: [{ key: 'analyze', step: 'analyze', state: 'done' }, { key: 'send', step: 'send', state: 'running' }], report: '', error: '', verify: null, ...over });

test('a backup job shows its step, how far and where from and to', () => {
  const [item] = backupItems({ jobs: [job()] });
  assert.equal(item.kind, 'backup');
  assert.equal(item.from, 'D:\\Setup');
  assert.equal(item.to, 'Backups/Setup');
  assert.equal(item.step, 'send');
  assert.equal(item.percent, 30);
  assert.equal(item.state, 'running');
  assert.equal(item.steps.length, 2);
});

test('a job this computer sends takes the sender’s numbers, and a paused one says so', () => {
  const local = [{ local: 'abc', job: 'j1', source: 'D:\\Setup', folder: 'Setup', place: 'Backups/Setup', outcome: 'running', error: '', sending: true, last: null }];
  const heard = { abc: { event: 'progress', step: 'send', bytes: 60 * MB, total: 100 * MB, rate: 20 * MB, file: 'fg-07.bin' } };
  const [item] = backupItems({ jobs: [job()], local, heard });
  assert.equal(item.percent, 60);
  assert.equal(item.rate, 20 * MB);
  assert.equal(item.file, 'fg-07.bin');
  assert.equal(item.local, 'abc', 'so it can be paused from the tray');
  const [paused] = backupItems({ jobs: [job()], local: [{ ...local[0], outcome: 'paused', sending: false }] });
  assert.equal(paused.state, 'paused');
  assert.equal(stateWord(paused), 'Paused');
});

test('a job the box is reading back shows the read-back, and an ended one is done or failed', () => {
  const [checking] = backupItems({ jobs: [job({ state: 'verifying', verify: { bytes: 25 * MB, total: 100 * MB, waiting: '' } })] });
  assert.equal(checking.state, 'verifying');
  assert.equal(checking.step, 'verify');
  assert.equal(checking.percent, 25);
  const [done] = backupItems({ jobs: [job({ state: 'verified', report: 'All 10 files match' })] });
  assert.equal(done.state, 'done');
  assert.equal(done.percent, 100);
  assert.equal(done.ended, 6000);
  const [failed] = backupItems({ jobs: [job({ state: 'failed', error: 'A file changed' })] });
  assert.equal(failed.state, 'failed');
  assert.equal(failed.error, 'A file changed');
});

test('a sender on this computer shows only through a job the box says is yours', () => {
  const local = [
    { local: 'new', job: '', source: 'D:\Games\Setup', folder: 'Setup', place: '', outcome: 'waiting', error: '', sending: false, last: null },
    { local: 'theirs', job: 'j-other', source: 'E:\Private', folder: 'Private', place: 'Backups/Private', outcome: 'running', error: '', sending: true, last: null },
  ];
  assert.deepEqual(backupItems({ jobs: [], local }), [], 'whose they are is not known here');
  assert.deepEqual(backupItems({ jobs: [job()], local }).map((i) => i.name), ['Setup']);
  assert.equal(backupItems({ jobs: [job()], local })[0].local, '', 'and none of them can be paused from here');
});

test('box speeds are read for moving jobs that no sender here reports', () => {
  const jobs = [job(), job({ id: 'j2' }), job({ id: 'j3', state: 'verifying', verify: { bytes: 7, total: 9 } }), job({ id: 'j4', state: 'verified' })];
  const local = [{ local: 'x', job: 'j2', sending: true }];
  assert.deepEqual(backupReadings(jobs, local), [{ key: 'b:j1', bytes: 30 * MB }, { key: 'b:j3', bytes: 7 }]);
});

test('moving first, newest first, then a few that ended', () => {
  const items = [
    { key: 'old', state: 'running', started: 1 },
    { key: 'new', state: 'paused', started: 9 },
    ...Array.from({ length: RECENT + 3 }, (_, n) => ({ key: `e${n}`, state: 'done', ended: n })),
  ];
  const { active, recent } = arrange(items);
  assert.deepEqual(active.map((i) => i.key), ['new', 'old']);
  assert.equal(recent.length, RECENT);
  assert.equal(recent[0].key, `e${RECENT + 2}`);
});

test('the tooltip sums up what is moving', () => {
  const items = [
    { kind: 'upload', state: 'running', bytes: 30, total: 100, rate: 10 * MB },
    { kind: 'upload', state: 'running', bytes: 52, total: 100, rate: 8 * MB },
    { kind: 'backup', state: 'paused', bytes: 1, total: 100 },
    { kind: 'download', state: 'done', bytes: 5, total: 5 },
  ];
  const s = summarize(items);
  assert.equal(s.uploading, 2);
  assert.equal(s.paused, 1);
  assert.equal(s.percent, 41);
  assert.equal(s.rate, 18 * MB);
  assert.equal(activityWords(s), '2 uploading, 1 paused');
  assert.equal(tooltipText(s), 'Castle: 2 uploading, 1 paused, 41% · 18.0 MB/s');
});

test('the tooltip says idle, signed out or unreachable, and is never longer than Windows shows', () => {
  assert.equal(tooltipText(summarize([])), 'Castle: idle');
  assert.equal(tooltipText(summarize([{ kind: 'upload', state: 'failed' }])), 'Castle: idle, 1 failed');
  assert.equal(tooltipText(summarize([]), 'signedout'), 'Castle: sign in to see your transfers');
  assert.equal(tooltipText(summarize([]), 'unreachable'), "Castle: can't reach the box");
  const busy = summarize([{ kind: 'download', state: 'running', bytes: 1, total: 0, rate: 0 }]);
  assert.equal(tooltipText(busy), 'Castle: 1 downloading', 'no percent without a size, no speed without one');
  const many = { uploading: 1e100, downloading: 1e100, backingUp: 1e100, verifying: 1e100, paused: 1e100, percent: 50, rate: 1 };
  assert.ok(tooltipText(many).length <= TOOLTIP_MAX);
});

test('the demo has one of each kind, moving and ended', () => {
  const { active, recent } = arrange(demoItems(1_000_000_000));
  assert.ok(active.some((i) => i.kind === 'backup' && i.steps?.length));
  assert.ok(active.some((i) => i.kind === 'download'));
  assert.ok(recent.some((i) => i.state === 'failed'));
});
