// Backups from a browser: a dropped folder backed up or copied into Castle, checked end to
// end (castled/src/backups.rs has the whole story). The desktop app does the same from the
// disk with `castled backup-send`, which survives closing windows; a browser does it here,
// for as long as the tab is open.
//
// What is here: the folder looked at (files, types, checksum lists, names the box will not
// take), the sample planned and read from the files then measured on the box (the box runs
// the same zstd and deflate as the desktop app), the folder's own checksum lists read and
// checked, and the sending itself: each file hashed (SHA-256, MD5, CRC32 in one read,
// lib/hashing.js), sent in pieces with its SHA-256 said up front (lib/upload-pieces.js), and
// told to the box; then the box reads it all back from its disk.

import { hashOffThread } from './hashing.js';
import { sendInPieces } from './upload-pieces.js';

// The sample, as castled/src/sample.rs plans it.
export const SLICE = 16 * 1024 * 1024;
export const SLICES = 3;
export const SMALL_BUDGET = 16 * 1024 * 1024;
export const SMALL_EACH = 1024 * 1024;
/** Compression that saves less than this share is not worth it (the box judges; shown here). */
export const WORTH_IT = 0.03;

const WINDOWS_RESERVED = new Set(['CON', 'PRN', 'AUX', 'NUL', ...Array.from({ length: 9 }, (_, i) => `COM${i + 1}`), ...Array.from({ length: 9 }, (_, i) => `LPT${i + 1}`)]);

/** A name the box's vault takes (castled/src/main.rs valid_name): strict, safe on Linux and Windows. */
export function validName(name) {
  if (!name || new TextEncoder().encode(name).length > 255 || name.startsWith('.') || name.endsWith(' ') || name.endsWith('.')) return false;
  // eslint-disable-next-line no-control-regex
  if (/[\u0000-\u001f\u007f/\\:*?"<>|]/.test(name)) return false;
  return !WINDOWS_RESERVED.has(name.split('.')[0].toUpperCase());
}

export function extOf(path) {
  const name = path.split('/').pop();
  const dot = name.lastIndexOf('.');
  return dot > 0 && name.length - dot - 1 <= 12 ? name.slice(dot + 1).toLowerCase() : '';
}

/** Files by type, the most bytes first: [{ ext, files, bytes }]. */
export function byType(files) {
  const map = new Map();
  for (const f of files) {
    const ext = extOf(f.path);
    const t = map.get(ext) || { ext, files: 0, bytes: 0 };
    t.files += 1;
    t.bytes += f.size;
    map.set(ext, t);
  }
  return [...map.values()].sort((a, b) => b.bytes - a.bytes || a.ext.localeCompare(b.ext));
}

// ---------------------------------------------------------------------------------------
// Checksum lists (castled/src/sums.rs)
// ---------------------------------------------------------------------------------------

const HEX_LEN = { md5: 32, sha256: 64, crc32: 8 };
export const ALGO_NAME = { md5: 'MD5', sha256: 'SHA-256', crc32: 'CRC32' };

/** The kind of checksum list a file is, by its name: 'md5', 'sha256', 'crc32' or ''. */
export function listKind(name) {
  const lower = name.toLowerCase();
  if (lower === 'md5sums' || lower.endsWith('.md5')) return 'md5';
  if (lower === 'sha256sums' || lower.endsWith('.sha256') || lower.endsWith('.sha256sum')) return 'sha256';
  if (lower.endsWith('.sfv')) return 'crc32';
  return '';
}

const isHex = (s, n) => s.length === n && /^[0-9a-fA-F]+$/.test(s);

/** A list's lines: [{ line, name, want }], comments and lines of other kinds passed over. */
export function parseList(algo, text) {
  const out = [];
  const lines = text.replace(/^﻿/, '').split('\n');
  lines.forEach((raw, i) => {
    const line = raw.replace(/\r$/, '').trimStart();
    if (!line || line.startsWith(';') || line.startsWith('#')) return;
    let found = null;
    if (algo === 'crc32') {
      const m = /^(.*\S)\s+([0-9a-fA-F]{8})\s*$/.exec(line);
      if (m) found = [m[1], m[2]];
    } else {
      const n = HEX_LEN[algo];
      const hash = line.slice(0, n);
      if (isHex(hash, n) && line[n] === ' ') {
        let name = line.slice(n + 1);
        if (name.startsWith('*') || name.startsWith(' ')) name = name.slice(1);
        found = [name, hash];
      } else {
        const tag = algo === 'md5' ? 'MD5 (' : 'SHA256 (';
        const cut = line.lastIndexOf(') = ');
        if (line.startsWith(tag) && cut > tag.length - 1 && isHex(line.slice(cut + 4).trim(), n)) found = [line.slice(tag.length, cut), line.slice(cut + 4).trim()];
      }
    }
    if (found && found[0]) out.push({ line: i + 1, name: found[0], want: found[1].toLowerCase() });
  });
  return out;
}

/** Where a name in the list at `list` points, as a path in the folder; '' when it climbs out. */
export function resolveListPath(list, name) {
  const parts = list.split('/').filter(Boolean);
  parts.pop();
  const plain = name.replaceAll('\\', '/');
  if (plain.startsWith('/') || plain.includes(':')) return '';
  for (const part of plain.split('/')) {
    if (!part || part === '.') continue;
    if (part === '..') {
      if (!parts.length) return '';
      parts.pop();
    } else parts.push(part);
  }
  return parts.join('/');
}

// ---------------------------------------------------------------------------------------
// The folder, as it was dropped
// ---------------------------------------------------------------------------------------

/**
 * Looks at what was dropped (lib/dropped.js items: { file, path } with the folder's own name
 * first, 'Trip/day 1/beach.jpg'). Answers the folder's name and, inside it, every file and
 * folder, the types, the checksum lists and the names the box will not take (left out).
 */
export function analyzeItems(items) {
  const top = items[0]?.path.split('/')[0] || 'folder';
  const inside = (p) => (p.startsWith(`${top}/`) ? p.slice(top.length + 1) : p === top ? '' : p);
  const leftOut = new Set();
  const bad = (path) => {
    const parts = path.split('/');
    for (let i = 0; i < parts.length; i++) {
      if (!validName(parts[i])) {
        leftOut.add(parts.slice(0, i + 1).join('/'));
        return true;
      }
    }
    return false;
  };
  const folders = new Set();
  const files = [];
  for (const item of items) {
    const path = inside(item.path);
    if (!path || bad(path)) continue;
    const dirs = path.split('/');
    for (let i = 1; i < (item.file ? dirs.length : dirs.length + 1); i++) folders.add(dirs.slice(0, i).join('/'));
    if (item.file) files.push({ path, size: item.file.size || 0, file: item.file });
  }
  files.sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0));
  return {
    name: top,
    files,
    folders: [...folders].sort((a, b) => a.split('/').length - b.split('/').length || (a < b ? -1 : 1)),
    total: files.reduce((n, f) => n + f.size, 0),
    byType: byType(files),
    lists: files.filter((f) => listKind(f.path.split('/').pop())).map((f) => f.path),
    leftOut: [...leftOut],
  };
}

/** Which slices make the sample: the same plan as castled/src/sample.rs `plan`. */
export function planSample(files) {
  const bySize = files.filter((f) => f.size > 0).sort((a, b) => b.size - a.size || (a.path < b.path ? -1 : 1));
  const big = bySize.slice(0, SLICES).filter((f) => f.size > SMALL_EACH);
  const slices = [];
  if (big.length) {
    const each = big.map(() => 0);
    for (let i = 0; i < SLICES; i++) each[i % big.length] += 1;
    big.forEach((file, k) => {
      const len = Math.min(file.size, SLICE);
      const count = file.size <= SLICE ? 1 : each[k];
      for (let j = 0; j < count; j++) {
        const room = file.size - len;
        const offset = count === 1 ? Math.floor(room / 2) : Math.floor((room * j) / (count - 1));
        slices.push({ path: file.path, offset, len, group: 'big' });
      }
    });
  }
  const bigPaths = new Set(big.map((f) => f.path));
  const rest = files.filter((f) => f.size > 0 && !bigPaths.has(f.path)).sort((a, b) => (a.path < b.path ? -1 : 1));
  const restTotal = rest.reduce((n, f) => n + f.size, 0);
  if (rest.length) {
    const average = Math.min(SMALL_EACH, Math.max(1, Math.floor(restTotal / rest.length)));
    const wanted = Math.max(1, Math.floor(SMALL_BUDGET / average));
    const step = Math.max(1, Math.ceil(rest.length / wanted));
    let used = 0;
    for (let i = 0; i < rest.length; i += step) {
      const len = Math.min(rest[i].size, SMALL_EACH, SMALL_BUDGET - used);
      if (len <= 0) break;
      slices.push({ path: rest[i].path, offset: 0, len, group: 'rest' });
      used += len;
    }
  }
  return { slices, bigTotal: big.reduce((n, f) => n + f.size, 0), restTotal };
}

/** Reads the sample from the dropped files and has the box measure it. Answers the box's verdict. */
export async function measureSample(call, analysis) {
  const plan = planSample(analysis.files);
  const byPath = new Map(analysis.files.map((f) => [f.path, f.file]));
  const read = async (s) => new Uint8Array(await byPath.get(s.path).slice(s.offset, s.offset + s.len).arrayBuffer());
  const big = [];
  const rest = [];
  for (const s of plan.slices) (s.group === 'big' ? big : rest).push(await read(s));
  const bigBytes = big.reduce((n, b) => n + b.length, 0);
  const body = new Blob([...big, ...rest]);
  const top = analysis.byType.filter((t) => t.ext).slice(0, 3).map((t) => t.ext).join(',');
  const q = new URLSearchParams({ big: String(bigBytes), bigTotal: String(plan.bigTotal), restTotal: String(plan.restTotal), top });
  const started = Date.now();
  const res = await call(`/backups/sample?${q}`, { method: 'POST', headers: { 'Content-Type': 'application/octet-stream' }, body });
  const result = await res.json();
  return { result, slices: plan.slices.length, started, ended: Date.now() };
}

// ---------------------------------------------------------------------------------------
// Words
// ---------------------------------------------------------------------------------------

export function percentWords(share) {
  const p = share * 100;
  return p < 0.1 ? `${p.toFixed(2)}%` : p < 10 ? `${p.toFixed(1)}%` : `${Math.round(p)}%`;
}

/** "saves 41%" or "makes it 0.03% bigger". */
export function savedWords(saved) {
  return saved < 0 ? `${percentWords(-saved)} bigger` : `saves ${percentWords(saved)}`;
}

export function durationWords(ms) {
  const s = Math.floor(ms / 1000);
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min`;
  return `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`;
}

/** Whether choosing `id` goes against the sample's advice (and needs one more tap). */
export function againstAdvice(sample, id) {
  return !!sample?.warning && id !== 'store';
}

/**
 * Where a backup goes by default: always somewhere of your own, since a backup is yours alone.
 * With a storage root, your Backups folder (`user/<you>/Backups`, the box's `files.backups`);
 * without one, backups/ in your own folder (People/<you>). Neither known (someone held to
 * granted places): '' and the dialog asks where. Never the vault's top or Shared, which others
 * open.
 */
export function defaultParent({ backups, myFolder }) {
  if (backups) return backups;
  return myFolder ? `${myFolder}/backups` : '';
}

/**
 * Whether a failed call is the box being away or busy rather than saying no: no answer, a
 * restart or overload, everyone's files being moved, or this device signed out. A backup
 * that meets one stops where it is and is not failed: it can be carried on.
 */
export function isAway(err) {
  if (!err) return false;
  if (err.unreachable || err.signedOut || err.away) return true;
  const status = Number(err.status) || 0;
  if ([401, 408, 429, 502, 503, 504].includes(status) || (status >= 500 && status < 600)) return true;
  return status === 409 && /being moved/.test(err.message || '');
}

/** A job the box has (GET /backups/{id}?files=1) and the folder picked again: the same one? */
export function sameFolder(job, analysis) {
  if (analysis.name !== job.source) return `That is ${analysis.name}, not ${job.source}: pick the folder this job was sending.`;
  if (analysis.files.length !== job.filesTotal || analysis.total !== job.bytesTotal) {
    return `${analysis.name} has changed since this job began (${analysis.files.length} files now, ${job.filesTotal} then): start a new backup of it instead.`;
  }
  return '';
}

/** A step's name as people read it. */
export const STEP_WORDS = {
  analyze: 'Look at the folder',
  sample: 'Compression sample',
  'source-check': "Check the folder's own checksums",
  send: 'Hash and send',
  package: 'Package',
  verify: 'Read back on the box',
  'verify-again': 'Verify again',
  sums: 'Write SHA256SUMS and MD5SUMS',
  done: 'Done',
};

// ---------------------------------------------------------------------------------------
// Sending from the browser
// ---------------------------------------------------------------------------------------

const json = (body) => ({ method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });

/**
 * Runs a backup from the dropped files. `call(path, init)` is the box's call (throws on an
 * answer that is not ok). `job` is { mode, route, parent, folder, compression, sample,
 * sampleStep }. `say(event)` hears each step and progress. Resolves to the job's last view.
 *
 * `resume` carries on a job the box already has (its view with `landed`, after the page was
 * reloaded and the folder picked again): the files that landed are not sent again, and a file
 * that landed without the box being told is told now rather than sent twice.
 *
 * When the box is away (isAway) the run stops where it is and throws with `away`; nothing is
 * marked failed, so the job can be carried on.
 */
export async function sendFromBrowser({ call, analysis, job, resume = null, say = () => {}, stopped = () => false, pause = (ms) => new Promise((r) => setTimeout(r, ms)) }) {
  const post = async (path, body) => (await call(path, json(body))).json();
  const now = Date.now;
  let id;
  let place;
  if (resume) {
    id = resume.id;
    place = resume.place;
  } else {
    const analyzeStep = { key: 'analyze', step: 'analyze', state: 'done', started: analysis.started || now(), ended: analysis.ended || now(), bytes: analysis.total, files: analysis.files.length, detail: `${analysis.files.length} files in ${analysis.folders.length} folders`, result: { byType: analysis.byType.slice(0, 12), lists: analysis.lists, leftOut: analysis.leftOut } };
    const steps = [analyzeStep];
    if (job.sampleStep) steps.push(job.sampleStep);
    const created = await post('/backups/new', {
      mode: job.mode, route: job.route || 'vault', parent: job.parent, folder: job.folder, source: analysis.name,
      filesTotal: analysis.files.length, bytesTotal: analysis.total, folders: analysis.folders,
      compression: job.compression, sample: job.sample || null, lists: analysis.lists, leftOut: analysis.leftOut, steps,
    });
    id = created.id;
    place = created.place;
  }
  say({ event: 'started', job: id, place });
  try {
    return await sendJob({ call, post, analysis, job, resume, id, place, say, stopped, pause, now });
  } catch (err) {
    if (isAway(err)) throw Object.assign(err, { away: true, job: id });
    throw err;
  }
}

async function sendJob({ call, post, analysis, job, resume, id, place, say, stopped, pause, now }) {
  const landed = new Set(resume?.landed || []);
  const checkedBefore = (resume?.steps || []).some((s) => s.step === 'source-check' && (s.state === 'done' || s.state === 'skipped'));
  const step = async (s) => {
    say({ event: 'step', job: id, step: s });
    await post(`/backups/${id}/step`, s);
  };
  const hashes = new Map();
  const hashOf = async (f, onBytes) => {
    if (!hashes.has(f.path)) hashes.set(f.path, await hashOffThread(f.file, { onBytes, stopped }));
    return hashes.get(f.path);
  };

  // The folder's own checksum lists, before anything is sent.
  const check = { key: 'source-check', step: 'source-check', state: 'running', started: now() };
  if (checkedBefore) {
    // Checked when the job began, before anything was sent.
  } else if (!analysis.lists.length) {
    await step({ ...check, state: 'skipped', ended: now(), detail: 'the folder has no checksum lists' });
  } else {
    await step({ ...check, detail: `checking against ${analysis.lists.join(', ')}` });
    const byPath = new Map(analysis.files.map((f) => [f.path.toLowerCase(), f]));
    const problems = [];
    let checked = 0;
    let bytes = 0;
    for (const list of analysis.lists) {
      const algo = listKind(list.split('/').pop());
      const text = await byPath.get(list.toLowerCase()).file.text();
      for (const line of parseList(algo, text)) {
        const target = resolveListPath(list, line.name);
        const f = target && byPath.get(target.toLowerCase());
        if (!f) {
          problems.push(target ? `${target} is in ${list} but not in the folder` : `${list} line ${line.line} points outside the folder`);
          continue;
        }
        const h = await hashOf(f, (n) => say({ event: 'progress', job: id, step: 'source-check', bytes: (bytes += n), total: analysis.total }));
        checked += 1;
        if (h[algo] !== line.want) problems.push(`${f.path} does not match its ${ALGO_NAME[algo]}: the source is damaged`);
      }
    }
    if (problems.length) {
      const detail = problems.length > 1 ? `${problems[0]} (and ${problems.length - 1} more)` : problems[0];
      await step({ ...check, state: 'failed', ended: now(), files: checked, detail, result: { problems: problems.slice(0, 50) } });
      throw new Error(detail);
    }
    await step({ ...check, state: 'done', ended: now(), files: checked, detail: `${checked} files match ${analysis.lists.join(', ')}` });
  }

  // Each file: hashed, then sent with its SHA-256 said up front, then told to the box.
  const send = { key: 'send', step: 'send', state: 'running', started: now(), detail: 'hashing and sending' };
  await step(send);
  let done = 0;
  const startedAt = now();
  const tell = (f, h) => post(`/backups/${id}/file`, { path: f.path, size: h.size, sha256: h.sha256, md5: h.md5 });
  try {
    for (const f of analysis.files) {
      if (stopped()) throw Object.assign(new Error('stopped'), { stopped: true });
      if (landed.has(f.path)) {
        done += f.size;
        continue;
      }
      const h = await hashOf(f, () => {});
      if (resume) {
        // It may have landed after all, the page gone before the box was told.
        const told = await tell(f, h).then(() => true, (err) => (err?.status === 404 ? false : Promise.reject(err)));
        if (told) {
          done += h.size;
          continue;
        }
      }
      const dir = f.path.includes('/') ? f.path.slice(0, f.path.lastIndexOf('/')) : '';
      const parent = dir ? `${place}/${dir}` : place;
      const name = f.path.split('/').pop();
      let node;
      if (h.size === 0) {
        const q = new URLSearchParams({ parent, name, size: '0', job: id });
        node = await (await call(`${job.route === 'host' ? '/host/upload' : '/upload'}?${q}`, { method: 'PUT', body: new Blob([]) })).json();
      } else {
        node = await sendInPieces({ call, file: f.file, start: { parent, name, size: h.size, sha256: h.sha256, job: id, batch: id, batchName: job.folder, route: job.route || 'vault' } });
      }
      if (node?.name && node.name !== name) throw new Error(`${f.path} landed as ${node.name}: something else had its name`);
      await tell(f, h);
      done += h.size;
      const secs = Math.max(0.001, (now() - startedAt) / 1000);
      say({ event: 'progress', job: id, step: 'send', file: f.path, bytes: done, total: analysis.total, rate: Math.round(done / secs) });
    }
  } catch (err) {
    // Stopped, or the box is away: the job is not over, so nothing says it failed.
    if (!err?.stopped && !isAway(err)) await step({ ...send, state: 'failed', ended: now(), bytes: done, detail: `${err?.message || 'the send failed'}` }).catch(() => {});
    throw err;
  }
  await step({ ...send, state: 'done', ended: now(), bytes: analysis.total, files: analysis.files.length, detail: `${analysis.files.length} files hashed (SHA-256 + MD5) and sent` });

  // The box reads everything back from its disk.
  const before = await (await call(`/backups/${id}`)).json();
  if (before.state === 'sending') await post(`/backups/${id}/verify`, {});
  // Asked again once (the box restarted mid read-back); a second time it is the place not being
  // there (an unplugged drive): the job waits, to be carried on later.
  let askedAgain = false;
  for (;;) {
    const seen = await (await call(`/backups/${id}`)).json();
    say({ event: 'progress', job: id, step: 'verify', bytes: seen.verify?.bytes || 0, total: seen.verify?.total || 0, waiting: seen.verify?.waiting || '' });
    if (seen.state === 'verified') return seen;
    if (seen.state === 'failed' || seen.state === 'stopped') throw new Error(seen.error || 'the box could not verify it');
    if (seen.state === 'sending' && !seen.verify) {
      if (askedAgain && seen.error) throw Object.assign(new Error(seen.error), { away: true });
      askedAgain = true;
      // The box restarted in the middle of reading it back: ask again.
      await post(`/backups/${id}/verify`, {});
    }
    await pause(1000);
  }
}
