// node --test src/lib/backup.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { parseList, resolveListPath, listKind, planSample, analyzeItems, validName, savedWords, againstAdvice, defaultParent, sendFromBrowser, isAway, sameFolder, SLICE, SMALL_BUDGET } from './backup.js';
import { Md5 } from './hashing.js';

const GB = 1024 ** 3;

test('an MD5 list kept one folder down, pointing up, is read', () => {
  const text = '\uFEFF; FitGirl\r\n\r\nB8E1C0F2D0A4E6B97F2C4E1A3B5D7F90 *..\\fg-01.bin\r\n0cc175b9c0f1b6a831c399e269772661 *..\\Redist\\a.txt\r\nnot a line\r\n';
  const lines = parseList('md5', text);
  assert.deepEqual(lines[0], { line: 3, name: '..\\fg-01.bin', want: 'b8e1c0f2d0a4e6b97f2c4e1a3b5d7f90' });
  assert.equal(resolveListPath('MD5/fitgirl-bins.md5', lines[0].name), 'fg-01.bin');
  assert.equal(resolveListPath('MD5/fitgirl-bins.md5', lines[1].name), 'Redist/a.txt');
  assert.equal(resolveListPath('fitgirl-bins.md5', '..\\outside.bin'), '');
  assert.equal(resolveListPath('a.md5', 'C:\\Windows\\x'), '');
});

test('SHA256SUMS in both styles and an .sfv are read', () => {
  const sha = `${'a'.repeat(64)}  film part 1.mkv\n${'B'.repeat(64)} *bin/data.bin\nSHA256 (notes (1).txt) = ${'c'.repeat(64)}\n# comment\n`;
  assert.deepEqual(parseList('sha256', sha).map((l) => l.name), ['film part 1.mkv', 'bin/data.bin', 'notes (1).txt']);
  const sfv = '; sfv\r\nsetup-1.bin CBF43926\r\nsub dir\\two words.bin  0000ffff\r\nbroken\r\n';
  assert.deepEqual(parseList('crc32', sfv).map((l) => [l.name, l.want]), [['setup-1.bin', 'cbf43926'], ['sub dir\\two words.bin', '0000ffff']]);
  assert.equal(listKind('MD5SUMS'), 'md5');
  assert.equal(listKind('x.sfv'), 'crc32');
  assert.equal(listKind('SHA256SUMS'), 'sha256');
  assert.equal(listKind('x.bin'), '');
});

test('the sample plan is the box\'s: slices of the biggest, a spread of the rest', () => {
  const files = [{ path: 'fg-01.bin', size: 4 * GB }, { path: 'fg-02.bin', size: 4 * GB }, { path: 'fg-03.bin', size: 2 * GB }];
  for (let i = 0; i < 100; i++) files.push({ path: `Redist/${String(i).padStart(3, '0')}.dll`, size: 200 * 1024 });
  const p = planSample(files);
  const big = p.slices.filter((s) => s.group === 'big');
  assert.equal(big.length, 3);
  assert.equal(big[0].offset, Math.floor((4 * GB - SLICE) / 2));
  assert.equal(p.bigTotal, 10 * GB);
  const rest = p.slices.filter((s) => s.group === 'rest');
  assert.ok(rest.reduce((n, s) => n + s.len, 0) <= SMALL_BUDGET);
  const one = planSample([{ path: 'one.iso', size: 10 * GB }]);
  assert.deepEqual(one.slices.map((s) => s.offset), [0, Math.floor((10 * GB - SLICE) / 2), 10 * GB - SLICE]);
});

test('names the box will not take are left out, with what is inside them', () => {
  assert.equal(validName('fg-01.bin'), true);
  assert.equal(validName('.hidden'), false);
  assert.equal(validName('CON.txt'), false);
  assert.equal(validName('a?b'), false);
  const file = (size) => ({ size });
  const a = analyzeItems([
    { file: file(10), path: 'Trip/a.jpg' },
    { file: file(5), path: 'Trip/.git/config' },
    { file: file(7), path: 'Trip/day 1/b.jpg' },
    { file: null, path: 'Trip/empty' },
    { file: file(1), path: 'Trip/MD5/list.md5' },
  ]);
  assert.equal(a.name, 'Trip');
  assert.deepEqual(a.files.map((f) => f.path), ['MD5/list.md5', 'a.jpg', 'day 1/b.jpg']);
  assert.deepEqual(a.folders, ['MD5', 'day 1', 'empty']);
  assert.deepEqual(a.leftOut, ['.git']);
  assert.deepEqual(a.lists, ['MD5/list.md5']);
  assert.equal(a.total, 18);
});

test('words for the sample and the default place', () => {
  assert.equal(savedWords(-0.0003), '0.03% bigger');
  assert.equal(savedWords(0.41), 'saves 41%');
  assert.equal(againstAdvice({ warning: 'already compressed' }, 'zstd-max'), true);
  assert.equal(againstAdvice({ warning: 'already compressed' }, 'store'), false);
  assert.equal(againstAdvice({ warning: '' }, 'zstd-max'), false);
  // Always somewhere of your own: your Backups folder under the storage root, else your own
  // folder in the vault; never the vault's top or Shared, Master or not.
  assert.equal(defaultParent({ backups: 'user/mom/Backups', myFolder: null }), 'user/mom/Backups');
  assert.equal(defaultParent({ myFolder: 'People/mom' }), 'People/mom/backups');
  assert.equal(defaultParent({}), '', 'nothing of your own known: the dialog asks where');
});

test('a folder whose own MD5 list says it is damaged is stopped before anything is sent', async () => {
  const bin = new Blob([new Uint8Array(1000).fill(7)]);
  const md5 = new Md5();
  md5.update(new Uint8Array(1000).fill(7));
  const good = md5.hex();
  const list = (want) => new Blob([`${want} *..\\fg-01.bin\r\n`]);
  const run = async (want) => {
    const calls = [];
    let sending = '';
    let verifying = false;
    const call = async (path, init = {}) => {
      calls.push(path);
      if (path === '/upload/parts/start') sending = JSON.parse(init.body).name;
      if (path === '/backups/j1/verify') verifying = true;
      const body = path === '/backups/new' ? { id: 'j1', place: 'backups/Repack' } : path === '/backups/j1' ? { state: verifying ? 'verified' : 'sending' } : path === '/upload/parts/start' ? { id: 'u1', got: 0 } : path.startsWith('/upload/parts/u1') ? { done: true, node: { name: sending } } : {};
      return { ok: true, json: async () => body };
    };
    const analysis = analyzeItems([{ file: bin, path: 'Repack/fg-01.bin' }, { file: list(want), path: 'Repack/MD5/fitgirl.md5' }]);
    const said = [];
    try {
      await sendFromBrowser({ call, analysis, job: { mode: 'backup', parent: 'backups', folder: 'Repack', compression: 'store' }, say: (e) => said.push(e), pause: async () => {} });
      return { calls, said, error: null };
    } catch (err) {
      return { calls, said, error: err.message };
    }
  };
  const bad = await run('0'.repeat(32));
  assert.equal(bad.error, 'fg-01.bin does not match its MD5: the source is damaged');
  assert.ok(!bad.calls.some((c) => c.startsWith('/upload')), 'nothing was sent');
  const ok = await run(good);
  assert.equal(ok.error, null);
  assert.ok(ok.calls.includes('/backups/j1/file'));
  assert.ok(ok.calls.includes('/backups/j1/verify'));
});

/** A box in memory for the browser's sender: the job's files, what landed, and a switch for going away. */
function fakeBox({ landed = [], away = () => false } = {}) {
  const box = { calls: [], landed: new Set(landed), told: new Set(landed), state: 'sending', steps: [] };
  let sending = '';
  box.call = async (path, init = {}) => {
    box.calls.push(path);
    if (away(path)) throw Object.assign(new Error("Can't reach the box"), { unreachable: true });
    const body = init.body && typeof init.body === 'string' ? JSON.parse(init.body) : null;
    let answer = {};
    if (path === '/backups/new') answer = { id: 'j1', place: 'user/mom/Backups/Trip' };
    else if (path === '/backups/j1/step') box.steps.push(body);
    else if (path === '/backups/j1/file') {
      if (!box.landed.has(body.path)) throw Object.assign(new Error('that file is not on the box'), { status: 404 });
      box.told.add(body.path);
    } else if (path === '/backups/j1/verify') box.state = 'verified';
    else if (path === '/backups/j1') answer = { state: box.state };
    else if (path === '/upload/parts/start') {
      sending = body.parent.replace('user/mom/Backups/Trip', '').replace(/^\//, '');
      sending = sending ? `${sending}/${body.name}` : body.name;
      answer = { id: 'u1', got: 0 };
    } else if (path.startsWith('/upload/parts/u1')) {
      box.landed.add(sending);
      answer = { done: true, node: { name: sending.split('/').pop() } };
    }
    return { ok: true, json: async () => answer };
  };
  return box;
}

const trip = () =>
  analyzeItems([
    { file: new Blob(['aaaa']), path: 'Trip/a.jpg' },
    { file: new Blob(['bbbbbb']), path: 'Trip/b.jpg' },
    { file: new Blob(['cc']), path: 'Trip/day 1/c.jpg' },
  ]);

test('a box that goes away stops the send without failing the job, and it carries on later', async () => {
  // The box stops answering after the first file is told.
  let told = 0;
  const box = fakeBox({ away: (path) => told > 0 || (path === '/backups/j1/file' && (told += 1) && false) });
  const job = { mode: 'backup', parent: 'user/mom/Backups', folder: 'Trip', compression: 'store' };
  const err = await sendFromBrowser({ call: box.call, analysis: trip(), job, pause: async () => {} }).catch((e) => e);
  assert.equal(err.away, true);
  assert.equal(err.job, 'j1');
  assert.ok(isAway(err));
  assert.ok(!box.steps.some((s) => s.state === 'failed'), 'nothing was marked failed');

  // Picked again after a reload: what landed is not sent again; one that landed without the
  // box being told is told, not sent twice.
  box.landed.add('b.jpg');
  const view = { id: 'j1', place: 'user/mom/Backups/Trip', source: 'Trip', filesTotal: 3, bytesTotal: 12, landed: ['a.jpg'], steps: [{ step: 'source-check', state: 'skipped' }] };
  assert.equal(sameFolder(view, trip()), '');
  const again = fakeBox({ landed: [...box.landed] });
  const seen = await sendFromBrowser({ call: again.call, analysis: trip(), job: { route: 'vault', folder: 'Trip' }, resume: view, pause: async () => {} });
  assert.equal(seen.state, 'verified');
  assert.ok(!again.calls.includes('/backups/new'), 'the same job carried on');
  assert.equal(again.calls.filter((c) => c === '/upload/parts/start').length, 1, 'only day 1/c.jpg was sent');
  assert.deepEqual([...again.told].sort(), ['a.jpg', 'b.jpg', 'day 1/c.jpg']);
});

test('a different or changed folder is not taken to carry a job on', () => {
  const view = { source: 'Trip', filesTotal: 3, bytesTotal: 12 };
  assert.match(sameFolder({ ...view, source: 'Holiday' }, trip()), /not Holiday/);
  assert.match(sameFolder({ ...view, filesTotal: 4 }, trip()), /has changed/);
  assert.equal(isAway(Object.assign(new Error('everyone\'s files are being moved to their new place'), { status: 409 })), true);
  assert.equal(isAway(Object.assign(new Error('this job is past sending'), { status: 409 })), false);
  assert.equal(isAway(Object.assign(new Error('nope'), { status: 422 })), false);
  assert.equal(isAway(new Error('fg-01.bin landed as fg-01 (2).bin')), false);
});

test('a paused send stops between files, marks nothing failed, and resumes where it was', async () => {
  const box = fakeBox();
  let pause = false;
  const job = { mode: 'backup', parent: 'user/mom/Backups', folder: 'Trip', compression: 'store' };
  const say = (e) => {
    if (e.event === 'progress' && e.step === 'send') pause = true;
  };
  const err = await sendFromBrowser({ call: box.call, analysis: trip(), job, say, stopped: () => pause, pause: async () => {} }).catch((e) => e);
  assert.equal(err.stopped, true);
  assert.equal(box.landed.size, 1, 'the file under way went in, then it stopped');
  assert.ok(!box.steps.some((s) => s.state === 'failed'));
  const view = { id: 'j1', place: 'user/mom/Backups/Trip', source: 'Trip', filesTotal: 3, bytesTotal: 12, landed: [...box.landed], steps: [{ step: 'source-check', state: 'skipped' }] };
  const seen = await sendFromBrowser({ call: box.call, analysis: trip(), job, resume: view, pause: async () => {} });
  assert.equal(seen.state, 'verified');
  assert.equal(box.landed.size, 3);
});
