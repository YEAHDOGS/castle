// node --test src/lib/backup.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { parseList, resolveListPath, listKind, planSample, analyzeItems, validName, savedWords, againstAdvice, defaultParent, sendFromBrowser, SLICE, SMALL_BUDGET } from './backup.js';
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
  assert.equal(defaultParent({ master: true }), 'backups');
  assert.equal(defaultParent({ master: false, myFolder: 'People/mom' }), 'People/mom/backups');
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
    const call = async (path, init = {}) => {
      calls.push(path);
      if (path === '/upload/parts/start') sending = JSON.parse(init.body).name;
      const body = path === '/backups/new' ? { id: 'j1', place: 'backups/Repack' } : path === '/backups/j1' ? { state: 'verified' } : path === '/upload/parts/start' ? { id: 'u1', got: 0 } : path.startsWith('/upload/parts/u1') ? { done: true, node: { name: sending } } : {};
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
