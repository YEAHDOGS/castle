#!/usr/bin/env node
// Plans, and then carries out, a move of whole folders into one destination, proving every
// byte on the way. No packages: Node alone.
//
//   node scripts/castle-migrate-plan.mjs --source DIR [--as NAME] [--source DIR ...] [--dest DIR]
//
//   --dry-run          (the default) Reads the sources, and the destination if one is named,
//                      and says what a move would do: files, folders, bytes, a SHA-256 of every
//                      file, and everything that stands in the way. Writes nothing, anywhere.
//   --plan FILE        Writes that plan to FILE (it holds real paths: keep it private). With
//                      --apply, FILE is instead the plan to carry out: the sources must still
//                      be exactly what it says, or nothing is copied.
//   --apply            Copies. Each file is written beside its place under a temporary name,
//                      read back from the destination, and given its name only when its
//                      SHA-256 is the source's, and the source did not change while it was
//                      read. A file already there with the same SHA-256 is not copied again,
//                      so a run that stopped half way is simply run again. A file already
//                      there that differs is never overwritten: the run refuses.
//   --verify-move      (or --cut) With --apply: a cut and paste. After every file is copied,
//                      the whole destination is read once more, and only when all of it
//                      matches are the source files removed, and the source folders that are
//                      then empty. Anything that does not match stops the run with every
//                      source file still where it was.
//   --sanitized        Says nothing that names a file or a folder: counts, sizes and short ids.
//   --json             The report as JSON.
//   --manifest FILE    Where --apply writes what it did, one line per step (default: in the
//                      destination, .castle-migrate/manifest-<time>.jsonl). --rollback reads it.
//   --rollback FILE    Puts back every source file a manifest says was removed, from the
//                      destination, checked by SHA-256. The destination is not changed.
//   --new-dest         The destination is a new, empty folder (else an empty one is refused).
//   --skip-links       Links and special files are left where they are (else they refuse the run).
//
// What refuses a run before anything is written:
//   - a source or the destination that is missing, is not a folder, cannot be read, or is
//     empty: that is what a drive that is not plugged in or not mounted looks like. The
//     destination folder is never made for you.
//   - sources or a destination inside one another.
//   - two files whose names differ only by case (or are the same name) in one place.
//   - links and special files (unless --skip-links), names the destination cannot keep,
//     anything that cannot be read, and a destination file that is not the source's.
//
// What is carried over: every file's bytes and the time it was last changed (and, off Windows,
// its permission bits), and every folder, empty ones too. What is not: owners, access lists,
// extended attributes, alternate data streams, and the folders' own times.
//
// Exit codes: 0 done. 1 refused, nothing was changed. 2 not a command this takes.
// 3 stopped part way: no source file that had not been proven was removed. 4 a move finished
// but the sources still hold something (files that appeared since, or links).

import { createHash, randomBytes } from 'node:crypto';
import { constants as FS } from 'node:fs';
import fsp from 'node:fs/promises';
import path from 'node:path';
import process from 'node:process';
import { pathToFileURL } from 'node:url';

export const TOOL = 'castle-migrate-plan';
export const VERSION = 1;
/** The destination's own folder for manifests: never a source's name there. */
export const META_DIR = '.castle-migrate';
/** A file being written, until it is proven. */
export const PARTIAL = '.castle-partial';

const READ_NOFOLLOW = FS.O_RDONLY | (FS.O_NOFOLLOW || 0);
const WIN_RESERVED = /^(con|prn|aux|nul|com[1-9]|lpt[1-9])(\..*)?$/i;

/** A refusal with a code a report can count. `where` and `detail` may name paths: never printed sanitized. */
export class MigrateError extends Error {
  constructor(code, message, extra = {}) {
    super(message || code);
    this.name = 'MigrateError';
    this.code = code;
    Object.assign(this, extra);
  }
}

// ---- small things ----------------------------------------------------------------------

const lower = (text) => text.normalize('NFC').toLowerCase();
/** How a path is compared with another to find one inside the other: by the folders in it, case aside. */
const parts = (abs) => lower(path.resolve(abs)).split(/[\\/]+/).filter(Boolean);

/** Whether one path is the other or inside it (either way round). Case is ignored: the careful side. */
export function overlaps(a, b) {
  const [x, y] = [parts(a), parts(b)];
  const n = Math.min(x.length, y.length);
  for (let i = 0; i < n; i += 1) if (x[i] !== y[i]) return false;
  return true;
}

/** Whether `inner` is `outer` or inside it. */
export function inside(inner, outer) {
  const [x, y] = [parts(inner), parts(outer)];
  return x.length >= y.length && y.every((part, i) => x[i] === part);
}

/** Why a name could not be kept as it is on this kind of system, or ''. */
export function unsafeName(platform, name) {
  if (name === '' || name === '.' || name === '..' || /[\u0000/]/.test(name)) return 'not a name';
  if (lower(name).endsWith(PARTIAL)) return 'ends like a file this tool is still writing';
  if (platform !== 'win32') return '';
  if (/[<>:"|?*\\\u0001-\u001f]/.test(name)) return 'has a character Windows does not allow';
  if (/[. ]$/.test(name)) return 'ends with a dot or a space, which Windows drops';
  if (WIN_RESERVED.test(name)) return 'is a device name on Windows';
  return '';
}

/** A short id for a path, the same every run: what a sanitized report shows in place of the name. */
export function itemId(source, rel) {
  return `item-${createHash('sha256').update(`${source}\u0000${rel}`).digest('hex').slice(0, 12)}`;
}

/** SHA-256 and length of a file, read to its end. Never through a link. */
export async function hashFile(file) {
  const handle = await fsp.open(file, READ_NOFOLLOW);
  try {
    const hash = createHash('sha256');
    let bytes = 0;
    for await (const chunk of handle.createReadStream({ autoClose: false })) {
      hash.update(chunk);
      bytes += chunk.length;
    }
    return { sha256: hash.digest('hex'), bytes };
  } finally {
    await handle.close();
  }
}

const codeOf = (err) => (typeof err?.code === 'string' ? err.code : 'ERROR');
const sortNames = (a, b) => (a < b ? -1 : a > b ? 1 : 0);
const exists = async (file) => fsp.lstat(file).then(() => true, () => false);
const sameFile = (a, b) => a.size === b.size && a.mtimeMs === b.mtimeMs && (!a.ino || !b.ino || a.ino === b.ino);

// ---- reading the sources (read-only) -----------------------------------------------------

/**
 * A folder that must be there, be a folder, be readable and hold something: or why not.
 * @returns {Promise<{ real: string, entries: number } | { blocker: string, detail: string }>}
 */
async function rootState(given, what) {
  let real;
  try {
    real = await fsp.realpath(given);
  } catch (err) {
    return { blocker: `${what}-missing`, detail: codeOf(err) };
  }
  try {
    if (!(await fsp.stat(real)).isDirectory()) return { blocker: `${what}-not-folder`, detail: '' };
    const names = await fsp.readdir(real);
    return { real, entries: names.length };
  } catch (err) {
    return { blocker: `${what}-unreadable`, detail: codeOf(err) };
  }
}

/** Everything under `root`, links never followed: [{ rel, abs, kind, stat }], folders before what is in them. */
async function walk(root, problems) {
  const found = [];
  const todo = [''];
  while (todo.length) {
    const relDir = todo.pop();
    const absDir = relDir ? path.join(root, relDir) : root;
    let names;
    try {
      names = (await fsp.readdir(absDir)).sort(sortNames);
    } catch (err) {
      problems.push({ rel: relDir, abs: absDir, detail: codeOf(err) });
      continue;
    }
    const folders = [];
    for (const name of names) {
      const rel = relDir ? `${relDir}/${name}` : name;
      const abs = path.join(absDir, name);
      let stat;
      try {
        stat = await fsp.lstat(abs);
      } catch (err) {
        problems.push({ rel, abs, detail: codeOf(err) });
        continue;
      }
      const kind = stat.isSymbolicLink() ? 'link' : stat.isDirectory() ? 'dir' : stat.isFile() ? 'file' : 'special';
      found.push({ rel, abs, name, kind, stat });
      if (kind === 'dir') folders.push(rel);
    }
    // Depth first, in name order.
    for (let i = folders.length - 1; i >= 0; i -= 1) todo.push(folders[i]);
  }
  return found;
}

/**
 * Reads the sources (and looks at the destination) and answers the plan of a move: every file
 * with its size and SHA-256, every folder, and every blocker. Changes nothing.
 *
 * @param {{ sources: Array<{ path: string, as?: string }>, dest?: string, skipLinks?: boolean, newDest?: boolean, platform?: string, reserved?: string[] }} options
 *   `reserved`: other files this run will write (a plan, a manifest), which must not be in a source.
 */
export async function scan({ sources, dest = '', skipLinks = false, newDest = false, platform = process.platform, reserved = [] }) {
  const blockers = [];
  const block = (code, where, extra = {}) => void blockers.push({ code, where, ...extra });
  const plan = { version: VERSION, tool: TOOL, created: new Date().toISOString(), dest: null, destDev: '', sources: [], files: [], dirs: [], links: [], blockers, totals: null, fingerprint: '' };

  // The roots: there, folders, readable, holding something.
  const roots = [];
  for (const [i, given] of sources.entries()) {
    const id = `source#${i + 1}`;
    const state = await rootState(given.path, 'source');
    if (state.blocker) {
      block(state.blocker, id, { path: given.path, detail: state.detail });
      plan.sources.push({ id, path: path.resolve(given.path), as: given.as ?? null, offline: true });
      continue;
    }
    if (state.entries === 0) block('source-empty', id, { path: state.real });
    const as = given.as ?? path.basename(state.real);
    if (!as) block('needs-name', id, { path: state.real });
    else if (as !== '.' && (unsafeName(platform, as) || lower(as) === META_DIR)) block('bad-name', id, { path: as, detail: unsafeName(platform, as) || 'is the name the destination keeps its manifests under' });
    roots.push({ id, real: state.real, as, empty: state.entries === 0 });
    plan.sources.push({ id, path: state.real, as });
  }
  let destReal = '';
  if (dest) {
    const state = await rootState(dest, 'dest');
    if (state.blocker) block(state.blocker, 'dest', { path: dest, detail: state.detail });
    else {
      destReal = state.real;
      plan.dest = destReal;
      // Which drive it is on: a destination that is another drive later is not this destination.
      plan.destDev = String((await fsp.stat(destReal)).dev);
      if (state.entries === 0 && !newDest) block('dest-empty', 'dest', { path: destReal });
    }
  }
  // Nothing inside anything else.
  for (const [i, a] of roots.entries()) {
    for (const b of roots.slice(i + 1)) if (overlaps(a.real, b.real)) block('overlap', a.id, { path: a.real, detail: b.id });
    if (destReal && overlaps(a.real, destReal)) block('overlap', a.id, { path: a.real, detail: 'dest' });
    for (const file of reserved) if (inside(file, a.real)) block('overlap', a.id, { path: file, detail: 'a file this run writes' });
  }

  // Every file and folder, and where each would go. One place takes one file, or one folder
  // (two sources may fill the same folder); names that differ only by case never share one.
  const taken = new Map(); // lower(destRel) -> { destRel, kind, id }
  const claim = (root, destRel, kind, id, abs) => {
    const key = lower(destRel);
    const before = taken.get(key);
    if (!before) {
      taken.set(key, { destRel, kind, id });
      return true;
    }
    if (before.destRel !== destRel) block('case-collision', root.id, { id, path: abs, detail: before.id });
    else if (before.kind !== kind) block('kind-clash', root.id, { id, path: abs, detail: before.id });
    else if (kind === 'file') block('duplicate', root.id, { id, path: abs, detail: before.id });
    else return true;
    return false;
  };
  // A source or a destination inside another: what is under them is not a plan of anything.
  const tangled = blockers.some((b) => b.code === 'overlap');
  for (const root of tangled ? [] : roots) {
    if (root.as && root.as !== '.') claim(root, root.as, 'dir', root.id, root.real);
    const problems = [];
    const entries = await walk(root.real, problems);
    for (const p of problems) block('unreadable', root.id, { id: itemId(root.id, p.rel), path: p.abs, detail: p.detail });
    for (const entry of entries) {
      const id = itemId(root.id, entry.rel);
      if (entry.kind === 'link' || entry.kind === 'special') {
        plan.links.push({ id, source: root.id, rel: entry.rel, src: entry.abs, kind: entry.kind });
        if (!skipLinks) block(entry.kind, root.id, { id, path: entry.abs });
        continue;
      }
      const why = unsafeName(platform, entry.name);
      if (why) block('unsafe-name', root.id, { id, path: entry.abs, detail: why });
      const destRel = root.as === '.' ? entry.rel : `${root.as}/${entry.rel}`;
      if (lower(destRel.split('/')[0]) === META_DIR) block('bad-name', root.id, { id, path: entry.abs, detail: 'is the name the destination keeps its manifests under' });
      if (!claim(root, destRel, entry.kind, id, entry.abs)) continue;
      if (entry.kind === 'dir') {
        plan.dirs.push({ id, source: root.id, rel: entry.rel, destRel, src: entry.abs });
        continue;
      }
      plan.files.push({
        id,
        source: root.id,
        rel: entry.rel,
        destRel,
        src: entry.abs,
        dst: destReal ? path.join(destReal, ...destRel.split('/')) : null,
        size: entry.stat.size,
        mtimeMs: entry.stat.mtimeMs,
        ino: Number(entry.stat.ino) || 0,
        mode: entry.stat.mode & 0o777,
        sha256: '',
        inDest: destReal ? 'absent' : 'unknown',
      });
    }
  }

  // The SHA-256 of every file (the whole of each is read once).
  for (const file of plan.files) {
    try {
      const read = await hashFile(file.src);
      const after = await fsp.lstat(file.src);
      if (read.bytes !== file.size || !sameFile(file, { size: after.size, mtimeMs: after.mtimeMs, ino: Number(after.ino) || 0 })) {
        block('changing', file.source, { id: file.id, path: file.src });
        continue;
      }
      file.sha256 = read.sha256;
    } catch (err) {
      block('unreadable', file.source, { id: file.id, path: file.src, detail: codeOf(err) });
    }
  }

  // What the destination already holds where these would go.
  if (destReal) await lookAtDest(plan, destReal, block);

  plan.totals = totalsOf(plan);
  plan.fingerprint = fingerprintOf(plan);
  return plan;
}

/** What is already in the destination at each planned place: the same file, another one, or a name that differs by case. */
async function lookAtDest(plan, destReal, block) {
  const listings = new Map(); // abs dir -> Map(lower(name) -> name) | null
  const listing = async (dir) => {
    if (!listings.has(dir)) {
      listings.set(dir, await fsp.readdir(dir).then((names) => new Map(names.map((n) => [lower(n), n])), () => null));
    }
    return listings.get(dir);
  };
  // Each part of a planned place, from the top: one that is there under another case, or is
  // there and is not a real folder, is in the way.
  const clashAt = async (destRel, lastIsFile) => {
    const names = destRel.split('/');
    let dir = destReal;
    for (const [i, name] of names.entries()) {
      const there = (await listing(dir))?.get(lower(name));
      if (there === undefined) return '';
      if (there !== name) return 'dest-case-collision';
      const abs = path.join(dir, name);
      const last = i === names.length - 1;
      if (!(last && lastIsFile)) {
        const stat = await fsp.lstat(abs).catch(() => null);
        if (!stat || !stat.isDirectory() || stat.isSymbolicLink()) return 'dest-not-folder';
      }
      dir = abs;
    }
    return 'there';
  };
  for (const dir of plan.dirs) {
    const state = await clashAt(dir.destRel, false);
    if (state && state !== 'there') block(state, dir.source, { id: dir.id, path: dir.src });
  }
  for (const file of plan.files) {
    const state = await clashAt(file.destRel, true);
    if (!state) continue;
    if (state !== 'there') {
      block(state, file.source, { id: file.id, path: file.src });
      continue;
    }
    try {
      const stat = await fsp.lstat(file.dst);
      if (!stat.isFile()) block('dest-not-file', file.source, { id: file.id, path: file.dst });
      else if (stat.size !== file.size || !file.sha256 || (await hashFile(file.dst)).sha256 !== file.sha256) block('dest-conflict', file.source, { id: file.id, path: file.dst });
      else file.inDest = 'same';
    } catch (err) {
      block('dest-unreadable', file.source, { id: file.id, path: file.dst, detail: codeOf(err) });
    }
  }
}

function totalsOf(plan) {
  const perSource = new Map(plan.sources.map((s) => [s.id, { id: s.id, files: 0, dirs: 0, bytes: 0, links: 0 }]));
  const extensions = new Map();
  let largest = 0;
  for (const file of plan.files) {
    const mine = perSource.get(file.source);
    mine.files += 1;
    mine.bytes += file.size;
    largest = Math.max(largest, file.size);
    const ext = /\.([A-Za-z0-9]{1,8})$/.exec(file.rel)?.[1].toLowerCase() || '(other)';
    extensions.set(ext, (extensions.get(ext) || 0) + 1);
  }
  for (const dir of plan.dirs) perSource.get(dir.source).dirs += 1;
  for (const link of plan.links) perSource.get(link.source).links += 1;
  const sources = [...perSource.values()];
  const sum = (name) => sources.reduce((n, s) => n + s[name], 0);
  const blockers = {};
  for (const b of plan.blockers) blockers[b.code] = (blockers[b.code] || 0) + 1;
  return {
    sources,
    files: sum('files'),
    dirs: sum('dirs'),
    bytes: sum('bytes'),
    links: sum('links'),
    largestFile: largest,
    alreadyInDest: plan.files.filter((f) => f.inDest === 'same').length,
    toCopy: plan.files.filter((f) => f.inDest !== 'same').length,
    byExtension: Object.fromEntries([...extensions].sort((a, b) => b[1] - a[1] || sortNames(a[0], b[0])).slice(0, 12)),
    blockers,
  };
}

/** One SHA-256 over every planned place, size and file hash: two plans with one fingerprint move the same bytes to the same places. */
export function fingerprintOf(plan) {
  const hash = createHash('sha256');
  for (const dir of [...plan.dirs].sort((a, b) => sortNames(a.destRel, b.destRel))) hash.update(`d\t${dir.destRel}\n`);
  for (const file of [...plan.files].sort((a, b) => sortNames(a.destRel, b.destRel))) hash.update(`f\t${file.destRel}\t${file.size}\t${file.sha256}\n`);
  return hash.digest('hex');
}

// ---- carrying a plan out -----------------------------------------------------------------

/** Makes a folder of the plan in the destination, part by part: an existing part must be a real folder. */
async function ensureDir(destReal, destRel, made) {
  let dir = destReal;
  for (const name of destRel ? destRel.split('/') : []) {
    dir = path.join(dir, name);
    if (made.has(dir)) continue;
    let stat = await fsp.lstat(dir).catch(() => null);
    if (!stat) {
      await fsp.mkdir(dir);
      stat = await fsp.lstat(dir);
    }
    if (!stat.isDirectory() || stat.isSymbolicLink()) throw new MigrateError('dest-not-folder', 'a folder of the destination is not a folder', { where: dir });
    made.add(dir);
  }
  return dir;
}

/**
 * Copies one file and proves the copy: read from the source (hashed as it is read), written
 * under a temporary name, flushed, read back from the destination, and named only when both
 * hashes are the plan's and the source's size, time and identity did not move meanwhile.
 */
async function copyProven(file, hooks) {
  const tmp = `${file.dst}${PARTIAL}`;
  await fsp.rm(tmp, { force: true }); // what a run that stopped left
  const changed = (why) => new MigrateError('source-changed', `a source file changed ${why}`, { where: file.src, id: file.id });
  let wrote = false;
  try {
    const from = await fsp.open(file.src, READ_NOFOLLOW);
    try {
      const before = await from.stat();
      if (!before.isFile() || !sameFile(file, { size: before.size, mtimeMs: before.mtimeMs, ino: Number(before.ino) || 0 })) throw changed('since it was read for the plan');
      const to = await fsp.open(tmp, 'wx');
      wrote = true;
      const hash = createHash('sha256');
      try {
        for await (const chunk of from.createReadStream({ autoClose: false })) {
          hash.update(chunk);
          let at = 0;
          while (at < chunk.length) at += (await to.write(chunk, at)).bytesWritten;
        }
        await to.sync();
      } finally {
        await to.close();
      }
      await hooks.afterCopy?.(file);
      const after = await from.stat();
      if (after.size !== before.size || after.mtimeMs !== before.mtimeMs) throw changed('while it was being copied');
      if (hash.digest('hex') !== file.sha256) throw changed('since it was read for the plan');
    } finally {
      await from.close();
    }
    // The name still leads to the same file (not swapped for another, or a link).
    const named = await fsp.lstat(file.src);
    if (!named.isFile() || !sameFile(file, { size: named.size, mtimeMs: named.mtimeMs, ino: Number(named.ino) || 0 })) throw changed('while it was being copied');
    const back = await hashFile(tmp);
    if (back.bytes !== file.size || back.sha256 !== file.sha256) throw new MigrateError('verify-failed', 'the copy read back from the destination is not the source', { where: file.dst, id: file.id });
    await fsp.utimes(tmp, new Date(), new Date(file.mtimeMs));
    if (process.platform !== 'win32') await fsp.chmod(tmp, file.mode).catch(() => {});
    if (await exists(file.dst)) throw new MigrateError('dest-conflict', 'something appeared in the destination where a file was going', { where: file.dst, id: file.id });
    await fsp.rename(tmp, file.dst);
    wrote = false;
  } finally {
    if (wrote) await fsp.rm(tmp, { force: true }).catch(() => {});
  }
}

/** What is still under a source root: files and links (and the folders that hold them stay too). */
async function leftIn(root) {
  const problems = [];
  const entries = await walk(root, problems);
  return { files: entries.filter((e) => e.kind !== 'dir').length, dirs: entries.filter((e) => e.kind === 'dir').length, unreadable: problems.length };
}

/**
 * Carries a plan out. `cut`: after everything is proven, remove the sources.
 *
 * Never overwrites or removes a file of the destination (only its own `.castle-partial`
 * files). Never removes a source file whose copy was not read back and matched, and with
 * `cut` removes none at all until every file of the plan has matched in one last reading of
 * the whole destination. A failure throws a MigrateError and leaves the sources as they were.
 *
 * @param {object} plan what scan() answered, with a destination and no blockers
 * @param {{ cut?: boolean, manifest?: string, hooks?: object, say?: (line: string) => void }} [options]
 */
export async function apply(plan, { cut = false, manifest = '', hooks = {}, say = () => {} } = {}) {
  if (!plan.dest) throw new MigrateError('no-dest', 'a destination is needed');
  if (plan.blockers.length) throw new MigrateError('blocked', 'the plan has blockers');
  const destReal = plan.dest;
  // Still there, and still the drive the plan saw (not unplugged, not another one mounted over it).
  const sameDest = async () => {
    const now = await fsp.stat(destReal).catch(() => null);
    if (!now?.isDirectory() || (plan.destDev && String(now.dev) !== plan.destDev)) throw new MigrateError('dest-changed', 'the destination is not the drive the plan was made for', { where: destReal });
  };
  await sameDest();
  const stamp = new Date().toISOString().replace(/[-:]/g, '').replace(/\..*/, '').replace('T', '-');
  const manifestPath = manifest ? path.resolve(manifest) : path.join(destReal, META_DIR, `manifest-${stamp}-${randomBytes(4).toString('hex')}.jsonl`);
  for (const source of plan.sources) if (inside(manifestPath, source.path)) throw new MigrateError('overlap', 'the manifest cannot be kept in a source', { where: manifestPath });
  let journal;
  try {
    await fsp.mkdir(path.dirname(manifestPath), { recursive: true });
    // Never over a manifest that is there: it may be the only record of a move.
    journal = await fsp.open(manifestPath, 'ax');
  } catch (err) {
    throw new MigrateError('manifest', 'the manifest could not be started', { where: manifestPath, detail: codeOf(err) });
  }
  const note = (line) => journal.appendFile(`${JSON.stringify(line)}\n`);
  const result = { manifest: manifestPath, files: plan.files.length, bytes: plan.totals.bytes, copied: 0, alreadyThere: 0, verified: 0, cut: false, removedFiles: 0, removedDirs: 0, leftovers: null, zeroLeftover: null };
  try {
    await note({ type: 'header', tool: TOOL, version: VERSION, started: new Date().toISOString(), dest: destReal, sources: plan.sources, fingerprint: plan.fingerprint, cut });

    // 1. Folders, then files: each proven before it has its name.
    const made = new Set();
    for (const dir of plan.dirs) await ensureDir(destReal, dir.destRel, made);
    for (const file of plan.files) {
      await hooks.beforeCopy?.(file);
      await ensureDir(destReal, path.posix.dirname(file.destRel) === '.' ? '' : path.posix.dirname(file.destRel), made);
      let how = 'copied';
      const there = await fsp.lstat(file.dst).catch(() => null);
      if (there) {
        // Already there: the same bytes (a run before this one), or it is not ours to touch.
        if (!there.isFile() || there.size !== file.size || (await hashFile(file.dst)).sha256 !== file.sha256) {
          throw new MigrateError('dest-conflict', 'a file of the destination is not the source file', { where: file.dst, id: file.id });
        }
        // And the source is still the file that was planned.
        const now = await fsp.lstat(file.src);
        if (!now.isFile() || !sameFile(file, { size: now.size, mtimeMs: now.mtimeMs, ino: Number(now.ino) || 0 })) throw new MigrateError('source-changed', 'a source file changed since it was read for the plan', { where: file.src, id: file.id });
        // A half-written copy of it from a run that died has no use now.
        await fsp.rm(`${file.dst}${PARTIAL}`, { force: true });
        how = 'already-there';
        result.alreadyThere += 1;
      } else {
        await copyProven(file, hooks);
        result.copied += 1;
      }
      await note({ type: 'file', id: file.id, source: file.source, src: file.src, dst: file.dst, size: file.size, sha256: file.sha256, mtimeMs: file.mtimeMs, how });
    }
    await journal.sync();
    say(`copied ${result.copied}, already there ${result.alreadyThere}`);

    if (!cut) {
      result.verified = plan.files.length;
      await note({ type: 'done', result });
      return result;
    }

    // 2. The whole destination once more, and every source as it was planned. All of it, or no cut.
    await hooks.beforeVerify?.(plan);
    await sameDest();
    for (const file of plan.files) {
      const there = await fsp.lstat(file.dst).catch(() => null);
      if (!there?.isFile() || there.size !== file.size || (await hashFile(file.dst)).sha256 !== file.sha256) {
        throw new MigrateError('verify-failed', 'a file in the destination is not the source file', { where: file.dst, id: file.id });
      }
      result.verified += 1;
    }
    await hooks.beforeCut?.(plan);
    for (const file of plan.files) {
      const now = await fsp.lstat(file.src).catch(() => null);
      if (!now?.isFile() || !sameFile(file, { size: now.size, mtimeMs: now.mtimeMs, ino: Number(now.ino) || 0 })) {
        throw new MigrateError('source-changed', 'a source file changed after it was copied', { where: file.src, id: file.id });
      }
    }
    await note({ type: 'verified', files: result.verified, bytes: result.bytes });
    await journal.sync();

    // 3. The cut: each source file, looked at once more as it goes; then the folders left empty.
    result.cut = true;
    for (const file of plan.files) {
      await hooks.beforeRemove?.(file);
      const now = await fsp.lstat(file.src).catch(() => null);
      if (!now?.isFile() || !sameFile(file, { size: now.size, mtimeMs: now.mtimeMs, ino: Number(now.ino) || 0 })) {
        throw new MigrateError('source-changed', 'a source file changed as the sources were being removed', { where: file.src, id: file.id });
      }
      await fsp.unlink(file.src);
      result.removedFiles += 1;
      await note({ type: 'cut', src: file.src });
    }
    // Deepest first. rmdir only ever removes a folder with nothing in it.
    for (const dir of [...plan.dirs].sort((a, b) => b.rel.split('/').length - a.rel.split('/').length || sortNames(b.rel, a.rel))) {
      const gone = await fsp.rmdir(dir.src).then(() => true, () => false);
      if (gone) {
        result.removedDirs += 1;
        await note({ type: 'cut-dir', src: dir.src });
      }
    }
    // 4. What the sources still hold: nothing, if this was a whole move.
    result.leftovers = { files: 0, dirs: 0, unreadable: 0 };
    for (const source of plan.sources) {
      const left = await leftIn(source.path);
      for (const name of Object.keys(result.leftovers)) result.leftovers[name] += left[name];
    }
    result.zeroLeftover = result.leftovers.files === 0 && result.leftovers.dirs === 0 && result.leftovers.unreadable === 0;
    await note({ type: 'done', result });
    return result;
  } catch (err) {
    const failure = err instanceof MigrateError ? err : new MigrateError('io', 'a file could not be read or written', { where: err?.path || '', detail: codeOf(err) });
    failure.result = result;
    await note({ type: 'stopped', code: failure.code, id: failure.id || null, result }).catch(() => {});
    throw failure;
  } finally {
    await journal.sync().catch(() => {});
    await journal.close();
  }
}

/** A manifest's lines. */
export async function readManifest(file) {
  const text = await fsp.readFile(file, 'utf8');
  return text.split('\n').filter(Boolean).map((line) => JSON.parse(line));
}

/**
 * Puts back the source files a manifest says were removed, from the destination. Each is
 * checked against the manifest's SHA-256 before and after. A source file that is there is
 * left alone. The destination is only read.
 */
export async function rollback(manifestFile, { dryRun = false } = {}) {
  const lines = await readManifest(manifestFile);
  const header = lines.find((line) => line.type === 'header');
  if (header?.tool !== TOOL) throw new MigrateError('not-a-manifest', 'that is not a manifest this tool wrote');
  const result = { files: 0, restored: 0, alreadyThere: 0, wouldRestore: 0, dryRun };
  for (const line of lines.filter((l) => l.type === 'file')) {
    result.files += 1;
    if (await exists(line.src)) {
      result.alreadyThere += 1;
      continue;
    }
    const there = await fsp.lstat(line.dst).catch(() => null);
    if (!there?.isFile() || (await hashFile(line.dst)).sha256 !== line.sha256) throw new MigrateError('verify-failed', 'the destination no longer holds the file the manifest names', { where: line.dst, id: line.id });
    if (dryRun) {
      result.wouldRestore += 1;
      continue;
    }
    await fsp.mkdir(path.dirname(line.src), { recursive: true });
    const tmp = `${line.src}${PARTIAL}`;
    await fsp.rm(tmp, { force: true });
    try {
      await fsp.copyFile(line.dst, tmp, FS.COPYFILE_EXCL);
      const back = await hashFile(tmp);
      if (back.sha256 !== line.sha256) throw new MigrateError('verify-failed', 'the file put back is not the file that was moved', { where: line.src, id: line.id });
      await fsp.utimes(tmp, new Date(), new Date(line.mtimeMs));
      await fsp.rename(tmp, line.src);
    } finally {
      await fsp.rm(tmp, { force: true }).catch(() => {});
    }
    result.restored += 1;
  }
  return result;
}

// ---- the command -------------------------------------------------------------------------

const USAGE = `usage: node scripts/castle-migrate-plan.mjs --source DIR [--as NAME] [--source DIR ...] [--dest DIR]
       [--dry-run | --plan FILE | --apply [--plan FILE] [--verify-move | --cut]] [--manifest FILE]
       [--sanitized] [--json] [--new-dest] [--skip-links]
       node scripts/castle-migrate-plan.mjs --rollback MANIFEST [--dry-run] [--sanitized] [--json]`;

export function parseArgs(argv) {
  const opts = { sources: [], dest: '', dryRun: false, plan: '', apply: false, cut: false, sanitized: false, json: false, manifest: '', rollback: '', newDest: false, skipLinks: false, help: false };
  const args = [...argv];
  const value = (flag) => {
    const next = args.shift();
    if (next === undefined || next === '') throw new MigrateError('usage', `${flag} needs a value`);
    return next;
  };
  while (args.length) {
    const flag = args.shift();
    if (flag === '--source') opts.sources.push({ path: value(flag) });
    else if (flag === '--as') {
      const last = opts.sources.at(-1);
      if (!last || last.as !== undefined) throw new MigrateError('usage', '--as names the --source before it');
      last.as = value(flag);
    } else if (flag === '--dest') opts.dest = value(flag);
    else if (flag === '--plan') opts.plan = value(flag);
    else if (flag === '--manifest') opts.manifest = value(flag);
    else if (flag === '--rollback') opts.rollback = value(flag);
    else if (flag === '--dry-run') opts.dryRun = true;
    else if (flag === '--apply') opts.apply = true;
    else if (flag === '--cut' || flag === '--verify-move') opts.cut = true;
    else if (flag === '--sanitized') opts.sanitized = true;
    else if (flag === '--json') opts.json = true;
    else if (flag === '--new-dest') opts.newDest = true;
    else if (flag === '--skip-links') opts.skipLinks = true;
    else if (flag === '--help' || flag === '-h') opts.help = true;
    else throw new MigrateError('usage', 'that is not a flag this takes', { flag });
  }
  if (opts.help) return opts;
  if (opts.rollback) {
    if (opts.sources.length || opts.dest || opts.apply || opts.cut || opts.plan) throw new MigrateError('usage', '--rollback takes only a manifest');
    return opts;
  }
  if (!opts.sources.length) throw new MigrateError('usage', 'at least one --source is needed');
  if (opts.cut && !opts.apply) throw new MigrateError('usage', '--verify-move (--cut) removes the sources, so it is only taken with --apply');
  if (opts.apply && !opts.dest) throw new MigrateError('usage', '--apply needs --dest');
  if (opts.manifest && !opts.apply) throw new MigrateError('usage', '--manifest goes with --apply');
  return opts;
}

const GB = 1024 ** 3;
const size = (bytes) => (bytes >= GB ? `${(bytes / GB).toFixed(2)} GB` : bytes >= 1024 ** 2 ? `${(bytes / 1024 ** 2).toFixed(1)} MB` : `${bytes} bytes`);

/** The report of a plan. Sanitized: no path, no name, nothing a file system said in its own words. */
export function report(plan, { sanitized = false, mode = 'dry-run' } = {}) {
  const blockers = plan.blockers.map((b) => (sanitized ? { code: b.code, where: b.where, ...(b.id ? { id: b.id } : {}) } : { ...b }));
  return {
    tool: TOOL,
    mode,
    sanitized,
    ok: plan.blockers.length === 0,
    sources: plan.sources.map((s) => (sanitized ? { id: s.id, ...(s.offline ? { offline: true } : {}) } : { ...s })),
    dest: plan.dest ? (sanitized ? 'dest' : plan.dest) : null,
    totals: plan.totals,
    fingerprint: plan.fingerprint,
    blockers,
    ...(sanitized ? {} : { files: plan.files.map(({ id, source, rel, destRel, size: bytes, sha256, inDest }) => ({ id, source, rel, destRel, size: bytes, sha256, inDest })), links: plan.links }),
  };
}

const BLOCKER_WORDS = {
  'source-missing': 'a source is not there (a drive not plugged in or not mounted?)',
  'source-not-folder': 'a source is not a folder',
  'source-unreadable': 'a source cannot be read',
  'source-empty': 'a source is empty (a drive not mounted looks like this)',
  'dest-missing': 'the destination is not there (it is never made for you: a drive not mounted?)',
  'dest-not-folder': 'the destination, or a folder in it, is not a folder',
  'dest-unreadable': 'the destination cannot be read',
  'dest-empty': 'the destination is empty (a drive not mounted looks like this; --new-dest if it is new)',
  overlap: 'a source, the destination or a file this run writes is inside another',
  'needs-name': 'a source that is a whole drive needs --as NAME',
  'bad-name': 'a name the destination cannot use',
  unreadable: 'something cannot be read',
  changing: 'a file changed while it was being read',
  link: 'a link (never followed; --skip-links leaves links where they are)',
  special: 'a special file (--skip-links leaves it where it is)',
  'unsafe-name': 'a name this system cannot keep as it is',
  'case-collision': 'two names that differ only by case would share a place',
  'kind-clash': 'a file and a folder would share a place',
  duplicate: 'two files would share a place',
  'dest-case-collision': 'the destination has that name in another case',
  'dest-not-file': 'the destination has something there that is not a file',
  'dest-conflict': 'the destination has a different file there (never overwritten)',
  'plan-mismatch': 'the sources are not what the plan says any more (or that is not a plan)',
};

function reportLines(shown, { max = 40 } = {}) {
  const t = shown.totals;
  const lines = [`${TOOL}: ${shown.mode}${shown.sanitized ? ' (sanitized)' : ''}`];
  for (const s of shown.sources) {
    const mine = t.sources.find((x) => x.id === s.id);
    lines.push(`  ${s.id}${shown.sanitized ? '' : `  ${s.path}${s.as && s.as !== '.' ? `  ->  ${s.as}/` : ''}`}: ${mine.files} files, ${mine.dirs} folders, ${size(mine.bytes)}${mine.links ? `, ${mine.links} links or special files` : ''}`);
  }
  if (shown.dest) lines.push(`  dest${shown.sanitized ? '' : `  ${shown.dest}`}: ${t.alreadyInDest} already there and the same, ${t.toCopy} to copy`);
  lines.push(`  total: ${t.files} files, ${t.dirs} folders, ${t.bytes} bytes (${size(t.bytes)}), largest file ${size(t.largestFile)}`);
  lines.push(`  kinds: ${Object.entries(t.byExtension).map(([ext, n]) => `${ext} ${n}`).join(', ') || 'none'}`);
  lines.push(`  fingerprint: ${shown.fingerprint}`);
  if (!shown.blockers.length) lines.push('  nothing stands in the way.');
  else {
    lines.push(`  ${shown.blockers.length} thing${shown.blockers.length === 1 ? '' : 's'} in the way:`);
    for (const [code, count] of Object.entries(t.blockers)) lines.push(`    ${count} x ${code}: ${BLOCKER_WORDS[code] || code}`);
    for (const b of shown.blockers.slice(0, max)) lines.push(`      ${b.code}  ${b.where}${b.id ? `  ${b.id}` : ''}${b.path ? `  ${b.path}` : ''}${b.detail ? `  (${b.detail})` : ''}`);
    if (shown.blockers.length > max) lines.push(`      and ${shown.blockers.length - max} more`);
  }
  return lines;
}

const FAILURE_WORDS = {
  'source-changed': 'A source file changed. Nothing of the sources was removed.',
  'verify-failed': 'A copy read back from the destination was not the source. Nothing of the sources was removed.',
  'dest-conflict': 'The destination has a different file where one was going. It was not overwritten.',
  'dest-not-folder': 'A folder of the destination is not a folder.',
  io: 'A file could not be read or written.',
  manifest: 'The manifest could not be started, so nothing was copied.',
  'dest-changed': 'The destination is not there, or is not the drive the plan was made for.',
};

/**
 * The command. Answers the exit code. `io.out` and `io.err` take lines; `hooks` is for tests.
 */
export async function main(argv, io = {}, hooks = {}) {
  const out = io.out || ((line) => process.stdout.write(`${line}\n`));
  const err = io.err || ((line) => process.stderr.write(`${line}\n`));
  let opts;
  try {
    opts = parseArgs(argv);
  } catch (e) {
    // Never the value that was typed: it may be a path.
    err(`${TOOL}: ${e instanceof MigrateError ? e.message : 'bad arguments'}`);
    err(USAGE);
    return 2;
  }
  if (opts.help) {
    out(USAGE);
    return 0;
  }
  const private_ = (text) => (opts.sanitized ? '' : `  ${text}`);
  try {
    if (opts.rollback) {
      const done = await rollback(opts.rollback, { dryRun: opts.dryRun });
      out(opts.json ? JSON.stringify({ tool: TOOL, mode: 'rollback', ...done }) : `${TOOL}: rollback${done.dryRun ? ' (dry run)' : ''}: ${done.files} files in the manifest, ${done.alreadyThere} still in the source, ${done.dryRun ? `${done.wouldRestore} would be put back` : `${done.restored} put back`}`);
      return 0;
    }
    const mode = opts.dryRun || (!opts.apply && !opts.plan) ? 'dry-run' : opts.apply ? (opts.cut ? 'apply --verify-move' : 'apply') : 'plan';
    const applying = mode.startsWith('apply');
    const reserved = [mode === 'plan' && opts.plan, applying && opts.manifest].filter(Boolean).map((f) => path.resolve(f));
    // A plan or a manifest is never written over one that is there.
    for (const file of reserved) {
      if (await exists(file)) {
        err(`${TOOL}: refused: a file this run would write is already there.${private_(file)} Nothing was changed.`);
        return 1;
      }
    }
    const plan = await scan({ sources: opts.sources, dest: opts.dest, skipLinks: opts.skipLinks, newDest: opts.newDest, reserved });

    // With --apply, a plan that was looked over is the plan: the sources must still be it.
    if (applying && opts.plan) {
      const kept = await fsp.readFile(opts.plan, 'utf8').then(JSON.parse).catch(() => null);
      if (kept?.tool !== TOOL || kept.fingerprint !== plan.fingerprint) {
        plan.blockers.push({ code: 'plan-mismatch', where: 'plan' });
        plan.totals = totalsOf(plan);
      }
    }
    const shown = report(plan, { sanitized: opts.sanitized, mode });
    if (opts.json && !applying) out(JSON.stringify(shown));
    else if (!opts.json) for (const line of reportLines(shown)) out(line);

    if (plan.blockers.length) {
      if (opts.json && applying) out(JSON.stringify(shown));
      err(`${TOOL}: refused. Nothing was changed.`);
      return 1;
    }
    if (mode === 'dry-run') {
      if (!opts.json) out('  dry run: nothing was written.');
      return 0;
    }
    if (mode === 'plan') {
      await fsp.writeFile(opts.plan, `${JSON.stringify(plan, null, 1)}\n`, { flag: 'wx' });
      if (!opts.json) out(`  the plan was written${private_(opts.plan)}. It holds real paths: keep it private.`);
      return 0;
    }

    let done;
    try {
      done = await apply(plan, { cut: opts.cut, manifest: opts.manifest, hooks, say: (line) => !opts.json && out(`  ${line}`) });
    } catch (e) {
      const failure = e instanceof MigrateError ? e : new MigrateError('io', '', { detail: codeOf(e) });
      const partial = failure.result || {};
      if (opts.json) out(JSON.stringify({ ...shown, ok: false, stopped: failure.code, ...(failure.id ? { id: failure.id } : {}), result: { ...partial, manifest: opts.sanitized ? undefined : partial.manifest } }));
      err(`${TOOL}: stopped (${failure.code}${failure.id ? ` ${failure.id}` : ''}). ${FAILURE_WORDS[failure.code] || 'Stopped before anything else was done.'}${failure.detail ? ` (${failure.detail})` : ''}${failure.where ? private_(failure.where) : ''}`);
      err(`  ${partial.copied || 0} copied and proven, ${partial.removedFiles || 0} source files removed (each one proven in the destination first). Run it again to carry on.`);
      return 3;
    }
    const said = { ...done, manifest: opts.sanitized ? undefined : done.manifest };
    if (opts.json) out(JSON.stringify({ ...shown, result: said }));
    else {
      out(`  ${done.copied} copied, ${done.alreadyThere} already there, ${done.files} of ${done.files} proven by SHA-256 (${size(done.bytes)}).`);
      if (done.cut) out(`  ${done.removedFiles} source files removed, ${done.removedDirs} empty source folders removed. Left in the sources: ${done.leftovers.files} files or links, ${done.leftovers.dirs} folders.`);
      else out('  the sources were not touched (no --verify-move).');
      out(`  the manifest was written${private_(done.manifest)}. It holds real paths: keep it private.`);
    }
    if (done.cut && !done.zeroLeftover) {
      err(`${TOOL}: the move is done, but the sources still hold something that was not in the plan (it was left alone).`);
      return 4;
    }
    return 0;
  } catch (e) {
    // Whatever went wrong, in a word: a file system's own message names paths.
    err(`${TOOL}: stopped (${e instanceof MigrateError ? e.code : codeOf(e)}).${opts.sanitized || !(e instanceof Error) ? '' : `  ${e.message}`}`);
    return e instanceof MigrateError && e.code === 'not-a-manifest' ? 2 : 3;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.exitCode = await main(process.argv.slice(2));
}
