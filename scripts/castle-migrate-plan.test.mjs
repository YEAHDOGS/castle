// scripts/castle-migrate-plan.mjs, on folders made for the test and removed after it: nothing
// here reads or writes anywhere else. Run with: node --test scripts/castle-migrate-plan.test.mjs

import { test, after } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { META_DIR, MigrateError, PARTIAL, apply, fingerprintOf, hashFile, inside, itemId, main, overlaps, parseArgs, readManifest, report, rollback, scan, unsafeName } from './castle-migrate-plan.mjs';

const SCRIPT = fileURLToPath(new URL('./castle-migrate-plan.mjs', import.meta.url));
const made = [];
after(async () => {
  for (const dir of made) await fs.rm(dir, { recursive: true, force: true });
});

const sha = (data) => createHash('sha256').update(data).digest('hex');

/** A new folder for one test, with `src`, `dst` and whatever else it makes inside. */
async function base() {
  const dir = await fs.realpath(await fs.mkdtemp(path.join(os.tmpdir(), 'castle-migrate-test-')));
  made.push(dir);
  return dir;
}

/** Makes files (and folders, for names ending in /) under `root`. */
async function tree(root, spec) {
  await fs.mkdir(root, { recursive: true });
  for (const [rel, data] of Object.entries(spec)) {
    const abs = path.join(root, ...rel.split('/').filter(Boolean));
    if (rel.endsWith('/')) await fs.mkdir(abs, { recursive: true });
    else {
      await fs.mkdir(path.dirname(abs), { recursive: true });
      await fs.writeFile(abs, data);
    }
  }
  return root;
}

/** Everything under `root`: { 'a/b.txt': sha256, 'a/': 'dir', 'l': 'link' }. With `times`, files carry their modified time too. */
async function snapshot(root, { times = false } = {}) {
  const found = {};
  const todo = [''];
  while (todo.length) {
    const rel = todo.pop();
    for (const name of (await fs.readdir(path.join(root, rel))).sort()) {
      const at = rel ? `${rel}/${name}` : name;
      const stat = await fs.lstat(path.join(root, at));
      if (stat.isSymbolicLink()) found[at] = 'link';
      else if (stat.isDirectory()) {
        found[`${at}/`] = 'dir';
        todo.push(at);
      } else found[at] = sha(await fs.readFile(path.join(root, at))) + (times ? `@${stat.mtimeMs}` : '');
    }
  }
  return found;
}

const filesOf = (snap) => Object.keys(snap).filter((k) => !k.endsWith('/')).sort();

async function run(args, hooks = {}) {
  const out = [];
  const err = [];
  const code = await main(args, { out: (line) => out.push(line), err: (line) => err.push(line) }, hooks);
  return { code, out, err, text: [...out, ...err].join('\n') };
}

const PHOTOS = {
  'Trips/2026/beach.jpg': Buffer.from([0xff, 0xd8, 0xff, 0x00, 0x0a, 0x0d, 0x1a]),
  'Trips/2026/notes.txt': 'sand everywhere\n',
  'Trips/empty-album/': null,
  'cover.png': Buffer.alloc(70_000, 7),
  'zero.bin': Buffer.alloc(0),
  'Ünïcode ñame 文件.txt': 'names in other alphabets',
};

/** A source with files, an empty folder and a destination folder that already holds something. */
async function world() {
  const dir = await base();
  const src = await tree(path.join(dir, 'Photos'), PHOTOS);
  const dst = await tree(path.join(dir, 'Vault'), { 'already-here.txt': 'the destination is a real, mounted place' });
  return { dir, src, dst };
}

// ---- reading only --------------------------------------------------------------------------

test('a dry run gives every file its size and SHA-256, counts it all, and writes nothing', async () => {
  const { dir, src, dst } = await world();
  const before = await snapshot(dir, { times: true });

  const plan = await scan({ sources: [{ path: src }], dest: dst });
  assert.deepEqual(plan.blockers, []);
  assert.equal(plan.files.length, 5);
  for (const file of plan.files) {
    const data = await fs.readFile(file.src);
    assert.equal(file.sha256, sha(data), file.rel);
    assert.equal(file.size, data.length, file.rel);
    assert.equal(file.destRel, `Photos/${file.rel}`);
    assert.equal(file.dst, path.join(dst, 'Photos', ...file.rel.split('/')));
    assert.equal(file.inDest, 'absent');
  }
  assert.deepEqual(plan.dirs.map((d) => d.rel), ['Trips', 'Trips/2026', 'Trips/empty-album']);
  assert.equal(plan.totals.files, 5);
  assert.equal(plan.totals.dirs, 3);
  assert.equal(plan.totals.bytes, 7 + 16 + 70_000 + 0 + Buffer.byteLength('names in other alphabets'));
  assert.equal(plan.totals.largestFile, 70_000);
  assert.equal(plan.totals.toCopy, 5);
  assert.deepEqual(plan.totals.byExtension, { txt: 2, bin: 1, jpg: 1, png: 1 });
  assert.match(plan.fingerprint, /^[0-9a-f]{64}$/);
  assert.equal(fingerprintOf(plan), plan.fingerprint);

  // The command: the same, said in words, and exit 0.
  const said = await run(['--source', src, '--dest', dst, '--dry-run']);
  assert.equal(said.code, 0);
  assert.match(said.text, /5 files, 3 folders/);
  assert.match(said.text, /dry run: nothing was written/);
  assert.match(said.text, /nothing stands in the way/);
  // No mode named at all is a dry run too, and so is --apply with --dry-run beside it.
  assert.equal((await run(['--source', src, '--dest', dst])).code, 0);
  const both = await run(['--source', src, '--dest', dst, '--apply', '--verify-move', '--dry-run']);
  assert.equal(both.code, 0);
  assert.match(both.text, /dry run: nothing was written/);
  // And as JSON, with the files and their hashes.
  const json = JSON.parse((await run(['--source', src, '--dry-run', '--json'])).out.join(''));
  assert.equal(json.files.length, 5);
  assert.equal(json.files.find((f) => f.rel === 'zero.bin').sha256, sha(''));
  assert.equal(json.dest, null);

  assert.deepEqual(await snapshot(dir, { times: true }), before, 'not one file made, changed or touched');
  assert.equal(await fs.lstat(path.join(dst, META_DIR)).catch(() => null), null, 'no manifest folder either');
});

test('the same sources always make the same fingerprint, and a changed byte makes another', async () => {
  const { src, dst } = await world();
  const one = await scan({ sources: [{ path: src }], dest: dst });
  const two = await scan({ sources: [{ path: src }], dest: dst });
  assert.equal(one.fingerprint, two.fingerprint);
  assert.deepEqual(one.files.map((f) => f.id), two.files.map((f) => f.id));
  await fs.writeFile(path.join(src, 'Trips', '2026', 'notes.txt'), 'sand everywhere!');
  assert.notEqual((await scan({ sources: [{ path: src }], dest: dst })).fingerprint, one.fingerprint);
  assert.notEqual(itemId('source#1', 'a'), itemId('source#2', 'a'));
});

test('a sanitized report never names a file, a folder or a root', async () => {
  const dir = await base();
  const PRIVATE = ['Brando-Taxes', 'passport-scan', 'secret diary', 'Medical', 'ex-letters', 'OffshoreVault', 'hidden-album', 'Sensitive'];
  const src = await tree(path.join(dir, 'Brando-Taxes'), {
    'Medical/passport-scan.jpg': 'jpg',
    'Medical/secret diary.txt': 'dear diary',
    'hidden-album/ex-letters.txt': 'kept',
  });
  // In another source: a folder that differs only by case, and a file of the very same name.
  const other = await tree(path.join(dir, 'Sensitive', 'ex-letters'), { 'medical/Passport-Scan.JPG': 'another', 'hidden-album/ex-letters.txt': 'two files, one place' });
  const dst = await tree(path.join(dir, 'OffshoreVault'), { 'keep.txt': 'x' });
  const clean = (text) => {
    for (const word of PRIVATE) assert.ok(!text.toLowerCase().includes(word.toLowerCase()), `"${word}" is in: ${text}`);
    assert.ok(!text.includes(dir), 'no path at all');
  };

  // A clean plan.
  const ok = await run(['--source', src, '--dest', dst, '--dry-run', '--sanitized']);
  assert.equal(ok.code, 0);
  clean(ok.text);
  assert.match(ok.text, /source#1: 3 files, 2 folders/);
  assert.match(ok.text, /\(sanitized\)/);
  const json = JSON.parse((await run(['--source', src, '--dest', dst, '--dry-run', '--sanitized', '--json'])).out.join(''));
  clean(JSON.stringify(json));
  assert.equal(json.files, undefined, 'no list of files');
  assert.equal(json.dest, 'dest');
  assert.deepEqual(json.sources, [{ id: 'source#1' }]);
  assert.equal(json.totals.files, 3);

  // A plan with things in the way: they are counted and given ids, never named.
  const blocked = await run(['--source', src, '--as', 'x', '--source', other, '--as', 'x', '--dest', dst, '--sanitized']);
  assert.equal(blocked.code, 1);
  clean(blocked.text);
  assert.match(blocked.text, /case-collision/);
  assert.match(blocked.text, /duplicate/);
  assert.match(blocked.text, /item-[0-9a-f]{12}/);
  // Roots that are not there, and flags that make no sense.
  const gone = await run(['--source', path.join(dir, 'Brando-Taxes', 'not-mounted'), '--dest', path.join(dir, 'OffshoreVault', 'nor-this'), '--sanitized', '--apply']);
  assert.equal(gone.code, 1);
  clean(gone.text);
  assert.match(gone.text, /source-missing/);
  assert.match(gone.text, /dest-missing/);
  const usage = await run(['--source', src, path.join(dir, 'Brando-Taxes'), '--sanitized']);
  assert.equal(usage.code, 2);
  clean(usage.text.replace(/usage:[\s\S]*/, ''));

  // A real move, sanitized: what it says while it works and when it is done.
  const moved = await run(['--source', src, '--dest', dst, '--apply', '--verify-move', '--sanitized']);
  assert.equal(moved.code, 0);
  clean(moved.text);
  assert.match(moved.text, /3 source files removed/);
  const stopped = await run(['--source', other, '--dest', dst, '--apply', '--sanitized'], {
    afterCopy: async (file) => fs.appendFile(file.src, 'changed'),
  });
  assert.equal(stopped.code, 3);
  clean(stopped.text);
  assert.match(stopped.text, /source-changed item-[0-9a-f]{12}/);

  // The report function itself: the unsanitized one has the paths, the sanitized one has none.
  const plan = await scan({ sources: [{ path: other }], dest: dst });
  assert.ok(JSON.stringify(report(plan)).includes('ex-letters'));
  clean(JSON.stringify(report(plan, { sanitized: true })));
});

test('the real command, run as a program, says the same and keeps to its exit codes', async () => {
  const { src, dst } = await world();
  const ok = spawnSync(process.execPath, [SCRIPT, '--source', src, '--dest', dst, '--dry-run', '--sanitized'], { encoding: 'utf8' });
  assert.equal(ok.status, 0, ok.stderr);
  assert.match(ok.stdout, /source#1: 5 files, 3 folders/);
  assert.ok(!ok.stdout.includes('beach') && !ok.stdout.includes('Photos') && !ok.stderr.includes('Photos'));
  const refused = spawnSync(process.execPath, [SCRIPT, '--source', path.join(src, 'nope'), '--sanitized'], { encoding: 'utf8' });
  assert.equal(refused.status, 1);
  assert.match(refused.stderr, /refused\. Nothing was changed/);
  assert.equal(spawnSync(process.execPath, [SCRIPT, '--what'], { encoding: 'utf8' }).status, 2);
  assert.equal(spawnSync(process.execPath, [SCRIPT, '--help'], { encoding: 'utf8' }).status, 0);
});

// ---- what stands in the way ----------------------------------------------------------------

test('names that differ only by case, or are the same, never share a place', async () => {
  const dir = await base();
  const a = await tree(path.join(dir, 'a'), { 'Docs/Report.txt': 'one', 'Same/same.txt': 'mine', 'Mix/thing': 'a file' });
  const b = await tree(path.join(dir, 'b'), { 'docs/report.TXT': 'two', 'Same/same.txt': 'yours', 'Mix/thing/inner.txt': 'a folder of that name' });
  const dst = await tree(path.join(dir, 'dst'), { 'keep.txt': 'x' });
  const c = await tree(path.join(dir, 'c'), { 'Docs/other.txt': 'three' });
  const before = await snapshot(dir);

  const plan = await scan({ sources: [{ path: a, as: '.' }, { path: b, as: '.' }], dest: dst });
  const codes = plan.blockers.map((b2) => b2.code).sort();
  assert.ok(codes.includes('case-collision'), codes.join());
  assert.ok(codes.includes('duplicate'));
  assert.ok(codes.includes('kind-clash'));
  assert.equal(plan.totals.blockers['case-collision'] >= 1, true);
  // Two sources named alike but for case collide at their own folder.
  const tops = await scan({ sources: [{ path: a, as: 'Archive' }, { path: b, as: 'archive' }], dest: dst });
  assert.ok(tops.blockers.some((x) => x.code === 'case-collision' && x.where === 'source#2'));
  // Two sources may fill one folder when nothing in them shares a name.
  const merged = await scan({ sources: [{ path: a, as: 'All' }, { path: c, as: 'All' }], dest: dst });
  assert.deepEqual(merged.blockers, []);
  assert.deepEqual(merged.files.map((f) => f.destRel).sort(), ['All/Docs/Report.txt', 'All/Docs/other.txt', 'All/Mix/thing', 'All/Same/same.txt']);

  // Refused before anything is written, whatever was asked.
  const said = await run(['--source', a, '--as', '.', '--source', b, '--as', '.', '--dest', dst, '--apply', '--verify-move']);
  assert.equal(said.code, 1);
  assert.match(said.text, /two names that differ only by case/);
  assert.deepEqual(await snapshot(dir), before);
});

test('what the destination already holds is never overwritten, and a name in another case is in the way', async () => {
  const dir = await base();
  const src = await tree(path.join(dir, 'src'), { 'Docs/report.txt': 'the source report', 'Docs/same.txt': 'identical', 'top.txt': 'top' });
  const dst = await tree(path.join(dir, 'dst'), { 'src/Docs/report.txt': 'A DIFFERENT REPORT', 'src/Docs/same.txt': 'identical' });
  const before = await snapshot(dir);
  const plan = await scan({ sources: [{ path: src }], dest: dst });
  assert.deepEqual(plan.blockers.map((b) => b.code), ['dest-conflict']);
  assert.equal(plan.files.find((f) => f.rel === 'Docs/same.txt').inDest, 'same');
  assert.equal(plan.totals.alreadyInDest, 1);
  const said = await run(['--source', src, '--dest', dst, '--apply', '--verify-move']);
  assert.equal(said.code, 1);
  assert.match(said.text, /never overwritten/);
  assert.deepEqual(await snapshot(dir), before, 'the different file in the destination is as it was, and so is every source');

  // The destination has the folder under another case, and a file where a folder would go.
  const dst2 = await tree(path.join(dir, 'dst2'), { 'src/DOCS/else.txt': 'x' });
  assert.ok((await scan({ sources: [{ path: src }], dest: dst2 })).blockers.some((b) => b.code === 'dest-case-collision'));
  const dst3 = await tree(path.join(dir, 'dst3'), { 'src/Docs': 'a file named like the folder' });
  assert.ok((await scan({ sources: [{ path: src }], dest: dst3 })).blockers.some((b) => b.code === 'dest-not-folder'));
  const dst4 = await tree(path.join(dir, 'dst4'), { 'src/top.txt/': null });
  assert.ok((await scan({ sources: [{ path: src }], dest: dst4 })).blockers.some((b) => b.code === 'dest-not-file'));
});

test('a source or a destination that is missing or empty refuses the run: it may be a drive that is not mounted', async () => {
  const { dir, src, dst } = await world();
  const empty = await tree(path.join(dir, 'unmounted'), {});
  const file = path.join(src, 'cover.png');
  const missing = path.join(dir, 'Z-drive', 'not-plugged-in');
  const before = await snapshot(dir);

  const codes = async (options) => (await scan(options)).blockers.map((b) => b.code);
  assert.deepEqual(await codes({ sources: [{ path: missing }] }), ['source-missing']);
  assert.deepEqual(await codes({ sources: [{ path: empty }] }), ['source-empty']);
  assert.deepEqual(await codes({ sources: [{ path: file }] }), ['source-not-folder']);
  assert.deepEqual(await codes({ sources: [{ path: src }], dest: missing }), ['dest-missing']);
  assert.deepEqual(await codes({ sources: [{ path: src }], dest: empty }), ['dest-empty']);
  assert.deepEqual(await codes({ sources: [{ path: src }], dest: file }), ['dest-not-folder']);
  // One good source does not excuse a missing one.
  assert.deepEqual(await codes({ sources: [{ path: src }, { path: missing }], dest: dst }), ['source-missing']);
  // A new, empty destination is taken only when it is said to be one.
  assert.deepEqual(await codes({ sources: [{ path: src }], dest: empty, newDest: true }), []);

  for (const args of [
    ['--source', missing, '--dest', dst, '--apply', '--verify-move'],
    ['--source', empty, '--dest', dst, '--apply', '--verify-move'],
    ['--source', src, '--dest', missing, '--apply', '--verify-move'],
    ['--source', src, '--dest', empty, '--apply', '--verify-move'],
    ['--source', src, '--source', missing, '--dest', dst, '--apply'],
  ]) {
    const said = await run(args);
    assert.equal(said.code, 1, args.join(' '));
    assert.match(said.text, /refused\. Nothing was changed/);
  }
  assert.deepEqual(await snapshot(dir), before, 'nothing copied, nothing removed');
  assert.equal(await fs.lstat(missing).catch(() => null), null, 'a missing destination is never made');
  assert.equal((await fs.readdir(empty)).length, 0, 'nothing was put in the empty one');
});

test('sources and a destination inside one another are refused', async () => {
  const { dir, src, dst } = await world();
  const inner = path.join(src, 'Trips');
  const overlapped = async (options) => (await scan(options)).blockers.some((b) => b.code === 'overlap');
  assert.ok(await overlapped({ sources: [{ path: src }], dest: inner }), 'the destination is in the source');
  assert.ok(await overlapped({ sources: [{ path: inner }], dest: src }), 'the source is in the destination');
  assert.ok(await overlapped({ sources: [{ path: src }, { path: inner }], dest: dst }), 'a source is in another');
  assert.ok(await overlapped({ sources: [{ path: src }, { path: src }], dest: dst }), 'the same source twice');
  assert.ok(await overlapped({ sources: [{ path: src }], dest: src }), 'the source is the destination');
  assert.ok(await overlapped({ sources: [{ path: src }], dest: dst, reserved: [path.join(src, 'plan.json')] }), 'a plan kept in the source');
  assert.equal(await overlapped({ sources: [{ path: src }], dest: dst }), false);
  // Beside each other, with names that start alike, is not inside.
  const beside = await tree(path.join(dir, 'Photos-2'), { 'a.txt': 'a' });
  assert.equal(await overlapped({ sources: [{ path: src }, { path: beside }], dest: dst }), false);

  assert.equal(overlaps('/a/b', '/a/b/c'), true);
  assert.equal(overlaps('/a/B', '/A/b'), true, 'case is ignored: the careful side');
  assert.equal(overlaps('/a/b', '/a/bc'), false);
  assert.equal(inside('/a/b/c', '/a/b'), true);
  assert.equal(inside('/a/b', '/a/b/c'), false);

  const before = await snapshot(dir);
  const said = await run(['--source', src, '--dest', inner, '--apply', '--verify-move']);
  assert.equal(said.code, 1);
  assert.match(said.text, /overlap/);
  assert.deepEqual(await snapshot(dir), before);
});

test('links are never followed, and are in the way unless they are to be left', async (t) => {
  const { dir, src, dst } = await world();
  const outside = await tree(path.join(dir, 'outside'), { 'private.txt': 'not part of the move' });
  try {
    // A junction on Windows needs no special permission; elsewhere this is a plain symlink.
    await fs.symlink(outside, path.join(src, 'Trips', 'link-out'), 'junction');
  } catch (err) {
    t.skip(`links cannot be made here (${err.code})`);
    return;
  }
  const plan = await scan({ sources: [{ path: src }], dest: dst });
  assert.deepEqual(plan.blockers.map((b) => b.code), ['link']);
  assert.equal(plan.links.length, 1);
  assert.equal(plan.totals.links, 1);
  assert.ok(!plan.files.some((f) => f.rel.includes('private.txt')), 'what the link names is not read');
  assert.equal((await run(['--source', src, '--dest', dst, '--apply', '--verify-move'])).code, 1);
  assert.equal(await fs.readFile(path.join(outside, 'private.txt'), 'utf8'), 'not part of the move');

  // Left where it is: everything else moves, the link and what it names stay, and that is said.
  const said = await run(['--source', src, '--dest', dst, '--apply', '--verify-move', '--skip-links']);
  assert.equal(said.code, 4, said.text);
  assert.match(said.text, /still hold something/);
  assert.equal(await fs.readFile(path.join(outside, 'private.txt'), 'utf8'), 'not part of the move');
  assert.equal((await fs.lstat(path.join(src, 'Trips', 'link-out'))).isSymbolicLink(), true);
  assert.equal(await fs.lstat(path.join(dst, 'Photos', 'Trips', 'link-out')).catch(() => null), null, 'no link, and nothing it names, in the destination');
  assert.deepEqual(filesOf(await snapshot(src)), ['Trips/link-out']);
  assert.deepEqual(filesOf(await snapshot(path.join(dst, 'Photos'))).length, 5);
});

test('names the destination could not keep are in the way', () => {
  assert.equal(unsafeName('linux', 'report: final?.txt'), '');
  assert.notEqual(unsafeName('win32', 'report: final?.txt'), '');
  assert.notEqual(unsafeName('win32', 'trailing dot.'), '');
  assert.notEqual(unsafeName('win32', 'trailing space '), '');
  assert.notEqual(unsafeName('win32', 'NUL.txt'), '');
  assert.notEqual(unsafeName('win32', 'com1'), '');
  assert.equal(unsafeName('win32', 'ordinary name (2).txt'), '');
  for (const platform of ['linux', 'win32', 'darwin']) {
    assert.notEqual(unsafeName(platform, '..'), '');
    assert.notEqual(unsafeName(platform, ''), '');
    assert.notEqual(unsafeName(platform, `movie.mkv${PARTIAL}`), '', 'the name this tool writes under');
  }
});

// ---- copying -------------------------------------------------------------------------------

test('--apply copies everything, proves it, and leaves the sources alone', async () => {
  const { dir, src, dst } = await world();
  const before = await snapshot(src, { times: true });
  const said = await run(['--source', src, '--dest', dst, '--apply']);
  assert.equal(said.code, 0, said.text);
  assert.match(said.text, /5 copied, 0 already there, 5 of 5 proven by SHA-256/);
  assert.match(said.text, /the sources were not touched/);
  assert.deepEqual(await snapshot(src, { times: true }), before, 'every source file, byte and time');
  const copied = await snapshot(path.join(dst, 'Photos'));
  assert.deepEqual(copied, await snapshot(src), 'the same files, folders (the empty one too) and bytes');
  assert.equal(await fs.readFile(path.join(dst, 'already-here.txt'), 'utf8'), 'the destination is a real, mounted place');
  // Each file keeps the time it was last changed.
  const was = await fs.stat(path.join(src, 'cover.png'));
  const is = await fs.stat(path.join(dst, 'Photos', 'cover.png'));
  assert.ok(Math.abs(was.mtimeMs - is.mtimeMs) < 2000);
  // No half-written file is left, and the manifest says what was done.
  assert.ok(!Object.keys(await snapshot(dst)).some((name) => name.endsWith(PARTIAL)));
  const [name] = await fs.readdir(path.join(dst, META_DIR));
  const lines = await readManifest(path.join(dst, META_DIR, name));
  assert.equal(lines[0].type, 'header');
  assert.equal(lines[0].cut, false);
  const files = lines.filter((l) => l.type === 'file');
  assert.equal(files.length, 5);
  for (const line of files) {
    assert.equal(line.how, 'copied');
    assert.equal(line.sha256, sha(await fs.readFile(line.dst)));
    assert.equal(line.sha256, sha(await fs.readFile(line.src)));
  }
  assert.equal(lines.at(-1).type, 'done');
  assert.equal(lines.some((l) => l.type === 'cut'), false);
});

test('a run that stopped half way is simply run again: what is proven is not copied twice', async () => {
  const { src, dst } = await world();
  // The first run stops after two files (the third changes under it).
  let seen = 0;
  const first = await run(['--source', src, '--dest', dst, '--apply'], {
    beforeCopy: async (file) => {
      seen += 1;
      if (seen === 3) await fs.appendFile(file.src, 'x');
    },
  });
  assert.equal(first.code, 3);
  assert.match(first.text, /2 copied and proven/);
  // A half-written file from a run that died is lying about, too.
  const stale = path.join(dst, 'Photos', `cover.png${PARTIAL}`);
  await fs.writeFile(stale, 'half of a file');

  const again = await run(['--source', src, '--dest', dst, '--apply']);
  assert.equal(again.code, 0, again.text);
  assert.match(again.text, /dest.*2 already there and the same, 3 to copy/);
  assert.match(again.text, /3 copied, 2 already there, 5 of 5 proven/);
  assert.deepEqual(await snapshot(path.join(dst, 'Photos')), await snapshot(src));
  assert.equal(await fs.lstat(stale).catch(() => null), null, 'the half-written file is gone');
  // A third time: nothing left to copy.
  const third = await run(['--source', src, '--dest', dst, '--apply']);
  assert.match(third.text, /0 copied, 5 already there/);
  assert.equal((await fs.readdir(path.join(dst, META_DIR))).length, 3, 'each run has its own manifest');
});

// ---- the cut -------------------------------------------------------------------------------

test('--apply --verify-move leaves zero copies in the source, and every byte in the destination', async () => {
  const { dir, src, dst } = await world();
  const more = await tree(path.join(dir, 'Documents'), { 'taxes/2026.pdf': Buffer.alloc(5000, 3), 'readme.md': '# hi' });
  const expected = { ...Object.fromEntries(Object.entries(await snapshot(src)).map(([k, v]) => [`Photos/${k}`, v])), ...Object.fromEntries(Object.entries(await snapshot(more)).map(([k, v]) => [`Docs/${k}`, v])) };

  const said = await run(['--source', src, '--source', more, '--as', 'Docs', '--dest', dst, '--apply', '--verify-move']);
  assert.equal(said.code, 0, said.text);
  assert.match(said.text, /7 copied, 0 already there, 7 of 7 proven by SHA-256/);
  assert.match(said.text, /7 source files removed, 4 empty source folders removed\. Left in the sources: 0 files or links, 0 folders/);

  // The sources: the two folders themselves, with nothing in them.
  assert.deepEqual(await fs.readdir(src), []);
  assert.deepEqual(await fs.readdir(more), []);
  // The destination: everything, byte for byte, beside what it held before.
  const got = await snapshot(dst);
  for (const [name, hash] of Object.entries(expected)) assert.equal(got[name], hash, name);
  assert.equal(got['already-here.txt'], sha('the destination is a real, mounted place'));
  assert.deepEqual(Object.keys(got).filter((k) => !k.startsWith(META_DIR)).sort(), ['Docs/', 'Photos/', 'already-here.txt', ...Object.keys(expected)].sort());

  const [name] = await fs.readdir(path.join(dst, META_DIR));
  const lines = await readManifest(path.join(dst, META_DIR, name));
  assert.equal(lines[0].cut, true);
  const order = lines.map((l) => l.type);
  assert.ok(order.lastIndexOf('file') < order.indexOf('verified') && order.indexOf('verified') < order.indexOf('cut'), 'nothing is removed until all of it is proven');
  assert.equal(lines.filter((l) => l.type === 'cut').length, 7);
  const done = lines.at(-1);
  assert.equal(done.type, 'done');
  assert.equal(done.result.zeroLeftover, true);
  assert.deepEqual(done.result.leftovers, { files: 0, dirs: 0, unreadable: 0 });

  // --cut is the same word.
  const again = await world();
  const cut = await run(['--source', again.src, '--dest', again.dst, '--apply', '--cut', '--json']);
  assert.equal(cut.code, 0);
  assert.equal(JSON.parse(cut.out.join('')).result.zeroLeftover, true);
  assert.deepEqual(await fs.readdir(again.src), []);
});

test('a move that stopped after copying is finished by running it again, and then nothing is left', async () => {
  const { src, dst } = await world();
  assert.equal((await run(['--source', src, '--dest', dst, '--apply'])).code, 0);
  const said = await run(['--source', src, '--dest', dst, '--apply', '--verify-move']);
  assert.equal(said.code, 0, said.text);
  assert.match(said.text, /0 copied, 5 already there, 5 of 5 proven/);
  assert.match(said.text, /5 source files removed/);
  assert.deepEqual(await fs.readdir(src), []);
  assert.equal(filesOf(await snapshot(path.join(dst, 'Photos'))).length, 5);
});

test('removing the sources is only ever asked for outright', async () => {
  const { src, dst } = await world();
  const bad = (args) => assert.throws(() => parseArgs(args), (err) => err instanceof MigrateError && err.code === 'usage', args.join(' '));
  bad(['--source', src, '--dest', dst, '--cut']);
  bad(['--source', src, '--dest', dst, '--verify-move']);
  bad(['--source', src, '--dest', dst, '--plan', 'p.json', '--cut']);
  bad(['--source', src, '--apply']);
  bad(['--dest', dst, '--apply']);
  bad(['--source']);
  bad(['--as', 'x', '--source', src]);
  bad(['--source', src, '--as', 'a', '--as', 'b']);
  bad(['--source', src, '--delete-sources']);
  bad(['--source', src, '--manifest', 'm.jsonl']);
  bad(['--rollback', 'm.jsonl', '--apply']);
  assert.equal(parseArgs(['--source', src, '--dest', dst, '--apply']).cut, false);
  assert.equal(parseArgs(['--source', src, '--dest', dst, '--apply', '--verify-move']).cut, true);
  assert.equal(parseArgs(['--source', src, '--dest', dst, '--apply', '--cut']).cut, true);
  assert.equal((await run(['--source', src, '--dest', dst, '--cut'])).code, 2);
  // And the library does not cut unless told: the default is a copy.
  const plan = await scan({ sources: [{ path: src }], dest: dst });
  const done = await apply(plan);
  assert.equal(done.cut, false);
  assert.equal(done.removedFiles, 0);
  assert.equal(filesOf(await snapshot(src)).length, 5);
});

test('a source that changes mid-copy stops the run, and every source file is still there', async () => {
  const changes = {
    'it grew while it was being copied': (file) => fs.appendFile(file.src, 'more'),
    'its bytes changed and its size did not': async (file) => fs.writeFile(file.src, Buffer.alloc(file.size, 9)),
    'it was swapped for another file': async (file) => {
      await fs.rm(file.src);
      await fs.writeFile(file.src, Buffer.alloc(file.size, 1));
    },
  };
  for (const [what, change] of Object.entries(changes)) {
    for (const when of ['beforeCopy', 'afterCopy']) {
      const { src, dst } = await world();
      const names = filesOf(await snapshot(src));
      const others = await snapshot(src);
      const said = await run(['--source', src, '--dest', dst, '--apply', '--verify-move'], {
        [when]: async (file) => {
          if (file.rel === 'cover.png') {
            // A later time than the plan saw, as any real change has.
            await change(file);
            await fs.utimes(file.src, new Date(), new Date(Date.now() + 5000));
          }
        },
      });
      const label = `${what}, ${when}`;
      assert.equal(said.code, 3, `${label}: ${said.text}`);
      assert.match(said.text, /source-changed/, label);
      assert.match(said.text, /0 source files removed/, label);
      // Every source file is where it was; all but the one that changed, byte for byte.
      const now = await snapshot(src);
      assert.deepEqual(filesOf(now), names, label);
      for (const name of names.filter((n) => n !== 'cover.png')) assert.equal(now[name], others[name], `${label}: ${name}`);
      // The file that changed has no copy under its name, and no half-written one either.
      const got = await snapshot(dst);
      assert.equal(got['Photos/cover.png'], undefined, label);
      assert.ok(!Object.keys(got).some((n) => n.endsWith(PARTIAL)), label);
      const [name] = await fs.readdir(path.join(dst, META_DIR));
      const lines = await readManifest(path.join(dst, META_DIR, name));
      assert.equal(lines.at(-1).type, 'stopped', label);
      assert.equal(lines.some((l) => l.type === 'cut' || l.type === 'verified'), false, label);
    }
  }
});

test('a change the clock does not show is still caught: the bytes are what is compared', async () => {
  const { src, dst } = await world();
  const plan = await scan({ sources: [{ path: src }], dest: dst });
  const target = plan.files.find((f) => f.rel === 'cover.png');
  const stat = await fs.stat(target.src);
  // Same size, same time, other bytes.
  await fs.writeFile(target.src, Buffer.alloc(target.size, 9));
  await fs.utimes(target.src, stat.atime, stat.mtime);
  await assert.rejects(apply(plan, { cut: true }), (err) => err instanceof MigrateError && err.code === 'source-changed');
  assert.equal(filesOf(await snapshot(src)).length, 5);
  assert.equal(await fs.lstat(target.dst).catch(() => null), null);
});

test('a copy that reads back wrong, or a source that changes before the cut, removes nothing', async () => {
  // The destination is spoiled after the copies and before the last reading of it all.
  {
    const { src, dst } = await world();
    const before = await snapshot(src);
    const said = await run(['--source', src, '--dest', dst, '--apply', '--verify-move'], {
      beforeVerify: async (plan) => fs.writeFile(plan.files[1].dst, 'bit rot'),
    });
    assert.equal(said.code, 3, said.text);
    assert.match(said.text, /verify-failed/);
    assert.match(said.text, /0 source files removed/);
    assert.deepEqual(await snapshot(src), before, 'all five, untouched');
  }
  // A source changes after everything was proven, before anything is removed.
  {
    const { src, dst } = await world();
    const said = await run(['--source', src, '--dest', dst, '--apply', '--verify-move'], {
      beforeCut: async (plan) => fs.appendFile(plan.files.at(-1).src, 'a late edit'),
    });
    assert.equal(said.code, 3, said.text);
    assert.match(said.text, /source-changed/);
    assert.match(said.text, /0 source files removed/);
    assert.equal(filesOf(await snapshot(src)).length, 5, 'not one was removed: the late edit is not lost');
  }
  // A source changes while the others are being removed: that one stays, with its edit.
  {
    const { src, dst } = await world();
    let n = 0;
    const said = await run(['--source', src, '--dest', dst, '--apply', '--verify-move'], {
      beforeRemove: async (file) => {
        n += 1;
        if (n === 3) await fs.appendFile(file.src, 'edited as the cut ran');
      },
    });
    assert.equal(said.code, 3, said.text);
    assert.match(said.text, /2 source files removed/);
    const left = await snapshot(src);
    assert.equal(filesOf(left).length, 3, 'the edited one and those after it are still there');
    // Each one that was removed is in the destination, proven.
    for (const name of Object.keys(PHOTOS).filter((k) => !k.endsWith('/'))) {
      if (!left[name]) assert.equal((await hashFile(path.join(dst, 'Photos', ...name.split('/')))).sha256, sha(PHOTOS[name]), name);
    }
  }
});

test('a file that appears in a source after the plan is left alone, and the move says the source is not empty', async () => {
  const { src, dst } = await world();
  const said = await run(['--source', src, '--dest', dst, '--apply', '--verify-move'], {
    beforeCut: async () => fs.writeFile(path.join(src, 'Trips', 'arrived-late.txt'), 'new'),
  });
  assert.equal(said.code, 4, said.text);
  assert.match(said.text, /5 source files removed/);
  assert.match(said.text, /Left in the sources: 1 files or links, 1 folders/);
  assert.deepEqual(await snapshot(src), { 'Trips/': 'dir', 'Trips/arrived-late.txt': sha('new') }, 'never removed: it was never copied');
});

test('a plan that was looked over is the plan that is carried out, or nothing is', async () => {
  const { dir, src, dst } = await world();
  const planFile = path.join(dir, 'plan.json');
  const wrote = await run(['--source', src, '--dest', dst, '--plan', planFile]);
  assert.equal(wrote.code, 0, wrote.text);
  const kept = JSON.parse(await fs.readFile(planFile, 'utf8'));
  assert.equal(kept.files.length, 5);
  assert.equal(kept.files[0].sha256.length, 64);
  assert.deepEqual(await snapshot(dst), { 'already-here.txt': sha('the destination is a real, mounted place') }, 'writing a plan copies nothing');
  // Never written over, never kept in a source, and not written at all on a dry run.
  assert.equal((await run(['--source', src, '--dest', dst, '--plan', planFile])).code, 1);
  assert.equal((await run(['--source', src, '--dest', dst, '--plan', path.join(src, 'plan.json')])).code, 1);
  assert.equal(await fs.lstat(path.join(src, 'plan.json')).catch(() => null), null);
  const dry = path.join(dir, 'dry.json');
  assert.equal((await run(['--source', src, '--dest', dst, '--plan', dry, '--dry-run'])).code, 0);
  assert.equal(await fs.lstat(dry).catch(() => null), null);

  // The sources changed since: refused, nothing copied.
  await fs.writeFile(path.join(src, 'new-since.txt'), 'not in the plan');
  const refused = await run(['--source', src, '--dest', dst, '--apply', '--verify-move', '--plan', planFile]);
  assert.equal(refused.code, 1);
  assert.match(refused.text, /plan-mismatch/);
  assert.deepEqual(Object.keys(await snapshot(dst)), ['already-here.txt']);
  assert.equal(filesOf(await snapshot(src)).length, 6);
  // Not a plan at all.
  await fs.writeFile(path.join(dir, 'junk.json'), '{"tool":"other"}');
  assert.equal((await run(['--source', src, '--dest', dst, '--apply', '--plan', path.join(dir, 'junk.json')])).code, 1);
  assert.equal((await run(['--source', src, '--dest', dst, '--apply', '--plan', path.join(dir, 'no-such.json')])).code, 1);

  // As it was planned: carried out.
  await fs.rm(path.join(src, 'new-since.txt'));
  const done = await run(['--source', src, '--dest', dst, '--apply', '--verify-move', '--plan', planFile]);
  assert.equal(done.code, 0, done.text);
  assert.deepEqual(await fs.readdir(src), []);
});

test('a manifest puts the sources back, checked by SHA-256, without changing the destination', async () => {
  const { dir, src, dst } = await world();
  const original = await snapshot(src);
  const manifest = path.join(dir, 'manifest.jsonl');
  const moved = await run(['--source', src, '--dest', dst, '--apply', '--verify-move', '--manifest', manifest]);
  assert.equal(moved.code, 0, moved.text);
  assert.deepEqual(await fs.readdir(src), []);
  const destBefore = await snapshot(dst, { times: true });
  // Never written over by another run, and never kept in a source.
  assert.equal((await run(['--source', dst, '--dest', src, '--new-dest', '--apply', '--manifest', manifest])).code, 1);

  const dry = await run(['--rollback', manifest, '--dry-run']);
  assert.equal(dry.code, 0);
  assert.match(dry.text, /5 would be put back/);
  assert.deepEqual(await fs.readdir(src), []);

  const back = await run(['--rollback', manifest]);
  assert.equal(back.code, 0, back.text);
  assert.match(back.text, /5 put back/);
  const restored = await snapshot(src);
  for (const name of filesOf(original)) assert.equal(restored[name], original[name], name);
  assert.deepEqual(await snapshot(dst, { times: true }), destBefore, 'the destination was only read');
  // Again: everything is there already, so nothing is written.
  assert.match((await run(['--rollback', manifest])).text, /5 still in the source, 0 put back/);

  // A destination that no longer holds what the manifest says is not put back as if it did.
  await fs.rm(path.join(src, 'cover.png'));
  await fs.writeFile(path.join(dst, 'Photos', 'cover.png'), 'not the file that was moved');
  await assert.rejects(rollback(manifest), (err) => err.code === 'verify-failed');
  assert.equal(await fs.lstat(path.join(src, 'cover.png')).catch(() => null), null);
  // And a file that is not a manifest of this tool's is refused.
  await fs.writeFile(path.join(dir, 'other.jsonl'), '{"type":"header","tool":"something-else"}\n');
  await assert.rejects(rollback(path.join(dir, 'other.jsonl')), (err) => err.code === 'not-a-manifest');
});

test('a destination that is gone, or is another drive, by the time of the copy or the cut removes nothing', async () => {
  // Another drive mounted where the destination was (the plan remembers which drive it saw).
  {
    const { src, dst } = await world();
    const plan = await scan({ sources: [{ path: src }], dest: dst });
    assert.ok(plan.destDev);
    await assert.rejects(apply({ ...plan, destDev: `${plan.destDev}-another` }, { cut: true }), (err) => err.code === 'dest-changed');
    assert.equal(filesOf(await snapshot(src)).length, 5);
    assert.deepEqual(Object.keys(await snapshot(dst)), ['already-here.txt'], 'nothing was copied onto it');
  }
  // Unplugged after the copies, before the last reading of it all.
  {
    const { dir, src, dst } = await world();
    const before = await snapshot(src);
    // The manifest is kept elsewhere, so nothing of this run's is open in the destination.
    const said = await run(['--source', src, '--dest', dst, '--apply', '--verify-move', '--manifest', path.join(dir, 'manifest.jsonl')], {
      beforeVerify: async () => fs.rename(dst, `${dst}-unplugged`),
    });
    assert.equal(said.code, 3, said.text);
    assert.match(said.text, /dest-changed/);
    assert.match(said.text, /0 source files removed/);
    assert.deepEqual(await snapshot(src), before);
  }
});

test('apply itself refuses a plan with anything in the way, or no destination', async () => {
  const { src, dst } = await world();
  await assert.rejects(apply(await scan({ sources: [{ path: src }] })), (err) => err.code === 'no-dest');
  const blocked = await scan({ sources: [{ path: src }, { path: src }], dest: dst });
  await assert.rejects(apply(blocked, { cut: true }), (err) => err.code === 'blocked');
  assert.equal(filesOf(await snapshot(src)).length, 5);
  assert.equal(await fs.lstat(path.join(dst, META_DIR)).catch(() => null), null, 'refused before a manifest is even made');
});
