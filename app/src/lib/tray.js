// The tray's numbers and words (components/TrayPage.svelte): what the signed-in person is
// moving, one line each, and the tray icon's tooltip that sums it up. Plain functions over
// what the box and this computer say, so node --test can check them.
//
// Three places say what is moving, and the popup shows them as one list:
//   - the box's transfers (castled/src/transfers.rs, GET /transfers): uploads, downloads and
//     box downloads from any device, with bytes so far but no speed;
//   - the box's backup jobs (castled/src/backups.rs, GET /backups): a timeline of steps;
//   - this computer's backup senders (app/src-tauri/src/backups.rs, backup_local and the
//     `castle-backup` event): what each sender last said, speed included.
//
// Only the signed-in person's own. The box already answers a member with theirs alone and
// keeps backup jobs to their starter, but it answers the Owner with everyone's transfers;
// the tray is about what *you* started, so rows of anyone else are dropped here too, and when
// it is not known who is signed in, no box transfer is shown at all.
//
// An item: { key, kind: 'upload' | 'download' | 'fetch' | 'backup' | 'copy', name, from, to,
//   bytes, total, rate, percent, state, step, error, started, ended, files, filesTotal,
//   local, steps }
//   state  running, paused, waiting (for the box), verifying, done, failed, stopped

import { fmtSize } from './format.js';
import { groupRows } from './transfers.js';

/** How many ended items the popup lists under Recent. */
export const RECENT = 8;
/** A speed is worked out over readings at most this far apart; older ones say nothing now. */
const RATE_WINDOW_MS = 10_000;
/** Each new reading counts this much against the speed so far, so the number does not jump. */
const RATE_SMOOTHING = 0.5;
/** Windows cuts a tray tooltip at 127 characters. */
export const TOOLTIP_MAX = 127;

const ACTIVE = new Set(['running', 'paused', 'waiting', 'verifying']);
export const isActive = (item) => ACTIVE.has(item.state);

/** A share done, 0 to 100 (whole numbers, never 100 before it is all there), or null when the size is not known. */
export function percentOf(bytes, total) {
  if (!total || total <= 0 || bytes == null) return null;
  if (bytes >= total) return 100;
  return Math.max(0, Math.min(99, Math.floor((bytes / total) * 100)));
}

/** Bytes per second, short: "18.0 MB/s". Nothing (an empty string) when it is not moving. */
export function rateWords(bytesPerSec) {
  return bytesPerSec > 0 ? `${fmtSize(bytesPerSec)}/s` : '';
}

/** "1.2 GB of 4.0 GB", or just what moved when the size is not known. */
export function sizeWords(bytes, total) {
  if (total > 0) return `${fmtSize(bytes || 0)} of ${fmtSize(total)}`;
  return fmtSize(bytes || 0);
}

/**
 * Speeds from two readings of how many bytes moved. `seen` is what the last call returned
 * (key → { bytes, at, rate }); answers the same for `now`, with each key's speed smoothed.
 * A key whose bytes went down (a file started again) starts its speed over.
 */
export function nextRates(seen, readings, now) {
  const out = {};
  for (const { key, bytes } of readings) {
    const before = seen?.[key];
    let rate = 0;
    if (before && bytes >= before.bytes && now > before.at && now - before.at <= RATE_WINDOW_MS) {
      const fresh = ((bytes - before.bytes) * 1000) / (now - before.at);
      rate = before.rate ? before.rate * (1 - RATE_SMOOTHING) + fresh * RATE_SMOOTHING : fresh;
    }
    out[key] = { bytes, at: now, rate };
  }
  return out;
}

const same = (a, b) => (a || '').toLowerCase() === (b || '').toLowerCase();

/**
 * Rows of `me`'s own, leaving out the files of backup jobs: those are sent as a batch named
 * by the job's id (and kept in the history marked mineOnly), and show as their job instead.
 */
function mineOnly(rows, me, jobIds) {
  return rows.filter((r) => same(r.person, me) && !r.mineOnly && !(r.batch && jobIds?.has(r.batch)));
}

/**
 * The box's transfers as items: only `me`'s, files sent together as one item. `running` and
 * `history` as GET /transfers gives them; `rates` from nextRates over transferReadings;
 * `jobIds` the ids of the backup jobs, whose files are shown as their job.
 */
export function transferItems({ running = [], history = [], me, rates = {}, jobIds = new Set() }) {
  if (!me) return [];
  const mine = (rows) => mineOnly(rows, me, jobIds);
  const items = [];
  for (const g of groupRows(mine(running))) {
    const total = g.sized ? g.size : 0;
    items.push({ ...base(g), state: 'running', bytes: g.bytes, total, percent: percentOf(g.bytes, total), rate: rates[`t:${g.key}`]?.rate || 0, ended: 0 });
  }
  for (const g of groupRows(mine(history))) {
    const total = g.sized ? g.size : g.bytes;
    const state = g.failed ? 'failed' : g.stopped && !g.done ? 'stopped' : 'done';
    const took = g.at > g.started ? g.at - g.started : 0;
    items.push({ ...base(g), state, bytes: g.bytes, total, percent: percentOf(g.bytes, total), rate: took ? (g.bytes * 1000) / took : 0, ended: g.at, error: g.rows.find((r) => r.error)?.error || '' });
  }
  return items;
}

function base(g) {
  const first = g.rows[0];
  const many = g.rows.length > 1;
  const where = many ? commonFolder(g.rows.map((r) => r.place)) : first.place;
  let from;
  let to;
  if (g.kind === 'download') {
    from = where;
    to = first.device || 'a device';
  } else if (g.kind === 'fetch') {
    from = many ? 'the internet' : first.from || 'the internet';
    to = where;
  } else {
    from = first.device || (many ? 'a device' : first.from) || 'a device';
    to = where;
  }
  return { key: `t:${g.key}`, kind: g.kind, name: g.name, from, to, files: g.rows.length, filesTotal: g.rows.length, step: '', error: '', started: g.started, steps: null, local: '' };
}

function commonFolder(places) {
  const folderOf = (p = '') => {
    const cut = Math.max(p.lastIndexOf('/'), p.lastIndexOf('\\'));
    return cut < 0 ? '' : p.slice(0, cut);
  };
  let common = folderOf(places[0]);
  for (const p of places) {
    const f = folderOf(p);
    while (common && f !== common && !f.startsWith(`${common}/`) && !f.startsWith(`${common}\\`)) common = folderOf(common);
  }
  return common || places[0] || '';
}

/** The readings nextRates needs from the box's running transfers (only `me`'s, grouped as transferItems groups them). */
export function transferReadings(running = [], me, jobIds = new Set()) {
  if (!me) return [];
  return groupRows(mineOnly(running, me, jobIds)).map((g) => ({ key: `t:${g.key}`, bytes: g.bytes }));
}

const JOB_STATES = { sending: 'running', verifying: 'verifying', verified: 'done', failed: 'failed', stopped: 'stopped' };

/**
 * Backup jobs as items. `jobs` from GET /backups (already only the asker's own), `local`
 * from backup_local (this computer's senders), `heard` the senders' latest events by local
 * id. A job this computer is sending shows the sender's own numbers (speed and file); a
 * paused one says so. Jobs this computer has started that the box has not heard of yet come
 * first, from what is on this computer alone.
 */
export function backupItems({ jobs = [], local = [], heard = {}, rates = {} }) {
  const items = [];
  const said = (l) => heard[l.local] || l.last || null;
  for (const l of local) {
    if (l.job && jobs.some((j) => j.id === l.job)) continue;
    const e = said(l);
    const progress = e?.event === 'progress' ? e : null;
    const state = l.error || l.outcome === 'failed' ? 'failed' : l.outcome === 'verified' ? 'done' : l.outcome === 'paused' ? 'paused' : l.outcome === 'waiting' ? 'waiting' : 'running';
    items.push({
      key: `l:${l.local}`,
      kind: 'backup',
      name: l.folder || lastPart(l.source) || 'A folder',
      from: l.source,
      to: l.place,
      bytes: progress?.bytes || 0,
      total: progress?.total || 0,
      percent: progress ? percentOf(progress.bytes, progress.total) : null,
      rate: progress?.rate || 0,
      state,
      step: progress?.step || (state === 'running' ? 'analyze' : ''),
      file: progress?.file || '',
      error: l.error || '',
      started: 0,
      ended: 0,
      files: 0,
      filesTotal: 0,
      steps: null,
      local: l.local,
    });
  }
  for (const job of jobs) {
    const mine = local.find((l) => l.job === job.id);
    const e = mine ? said(mine) : null;
    const progress = e?.event === 'progress' ? e : null;
    let state = JOB_STATES[job.state] || job.state;
    if (state === 'running' && mine?.outcome === 'paused') state = 'paused';
    else if (state === 'running' && mine?.outcome === 'waiting') state = 'waiting';
    // How far: the box's read-back while verifying, else the sender's last word, else what has landed.
    let bytes = job.bytesLanded || 0;
    let total = job.bytesTotal || 0;
    let step = currentStep(job);
    let rate = 0;
    let file = '';
    if (state === 'verifying' && job.verify) {
      bytes = job.verify.bytes;
      total = job.verify.total;
      step = 'verify';
      rate = rates[`b:${job.id}`]?.rate || 0;
    } else if (progress && state !== 'done' && state !== 'failed') {
      bytes = progress.bytes;
      total = progress.total;
      step = progress.step || step;
      rate = progress.rate || 0;
      file = progress.file || '';
    } else if (state === 'running') {
      rate = rates[`b:${job.id}`]?.rate || 0;
    } else if (state === 'done') {
      bytes = total;
    }
    items.push({
      key: `b:${job.id}`,
      kind: job.mode === 'copy' ? 'copy' : 'backup',
      name: job.name,
      from: job.source || job.device || '',
      to: job.place,
      bytes,
      total,
      percent: percentOf(bytes, total),
      rate,
      state,
      step,
      file,
      waiting: state === 'verifying' ? job.verify?.waiting || '' : '',
      error: job.error || '',
      report: job.report || '',
      started: job.created || 0,
      ended: state === 'done' || state === 'failed' || state === 'stopped' ? job.updated || 0 : 0,
      files: job.filesLanded || 0,
      filesTotal: job.filesTotal || 0,
      steps: job.steps?.length ? job.steps : null,
      local: mine && mine.outcome !== 'verified' && mine.outcome !== 'failed' ? mine.local : '',
      localOutcome: mine?.outcome || '',
    });
  }
  return items;
}

/** The readings nextRates needs from the box's backup jobs that are moving (not one this computer is sending: its sender says its own speed). */
export function backupReadings(jobs = [], local = []) {
  const out = [];
  for (const job of jobs) {
    if (job.state === 'verifying' && job.verify) out.push({ key: `b:${job.id}`, bytes: job.verify.bytes || 0 });
    else if (job.state === 'sending' && !local.some((l) => l.job === job.id && l.sending)) out.push({ key: `b:${job.id}`, bytes: job.bytesLanded || 0 });
  }
  return out;
}

/** The step running now (or the last one), from a job's timeline. */
function currentStep(job) {
  const steps = job.steps || [];
  const running = steps.find((s) => s.state === 'running');
  return (running || steps[steps.length - 1])?.step || '';
}

function lastPart(path = '') {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] || '';
}

/**
 * Everything as the popup lists it: what is moving first (newest first), then up to RECENT
 * that ended, newest first.
 */
export function arrange(items) {
  const active = items.filter(isActive).sort((a, b) => (b.started || 0) - (a.started || 0));
  const recent = items
    .filter((i) => !isActive(i))
    .sort((a, b) => (b.ended || 0) - (a.ended || 0))
    .slice(0, RECENT);
  return { active, recent };
}

/**
 * What is moving, summed up: how many are uploading, downloading and backing up, the share
 * of all their bytes done (null when no size is known), and their speed together.
 */
export function summarize(items) {
  const s = { uploading: 0, downloading: 0, backingUp: 0, verifying: 0, paused: 0, failed: 0, bytes: 0, total: 0, rate: 0, percent: null };
  for (const i of items) {
    if (i.state === 'failed') s.failed++;
    if (!isActive(i)) continue;
    if (i.state === 'paused' || i.state === 'waiting') {
      s.paused++;
      continue;
    }
    if (i.state === 'verifying') s.verifying++;
    else if (i.kind === 'upload') s.uploading++;
    else if (i.kind === 'download' || i.kind === 'fetch') s.downloading++;
    else s.backingUp++;
    s.rate += i.rate || 0;
    if (i.total > 0) {
      s.bytes += Math.min(i.bytes || 0, i.total);
      s.total += i.total;
    }
  }
  s.percent = percentOf(s.bytes, s.total);
  return s;
}

/** The summary in a few words: "2 uploading, 1 backing up". Empty when nothing is moving. */
export function activityWords(s) {
  const parts = [];
  if (s.uploading) parts.push(`${s.uploading} uploading`);
  if (s.downloading) parts.push(`${s.downloading} downloading`);
  if (s.backingUp) parts.push(`${s.backingUp} backing up`);
  if (s.verifying) parts.push(`${s.verifying} checking`);
  if (s.paused) parts.push(`${s.paused} paused`);
  return parts.join(', ');
}

/**
 * The tray icon's tooltip: "Castle: 2 uploading, 41% · 18.0 MB/s", "Castle: idle", or what
 * stands in the way ("Castle: sign in to see your transfers"). At most TOOLTIP_MAX characters.
 * `status`: ok, signedout, unreachable.
 */
export function tooltipText(s, status = 'ok') {
  let text;
  if (status === 'signedout') text = 'Castle: sign in to see your transfers';
  else if (status === 'unreachable') text = "Castle: can't reach the box";
  else {
    const words = activityWords(s);
    if (!words) text = s.failed ? `Castle: idle, ${s.failed} failed` : 'Castle: idle';
    else {
      const numbers = [s.percent != null ? `${s.percent}%` : '', rateWords(s.rate)].filter(Boolean).join(' · ');
      text = `Castle: ${words}${numbers ? `, ${numbers}` : ''}`;
    }
  }
  return text.length > TOOLTIP_MAX ? `${text.slice(0, TOOLTIP_MAX - 1)}…` : text;
}

/** The state as the popup says it, in capitals beside the name. */
export function stateWord(item) {
  if (item.state === 'running') {
    if (item.kind === 'download') return 'Downloading';
    if (item.kind === 'fetch') return 'Downloading';
    if (item.kind === 'upload') return 'Uploading';
    if (item.kind === 'copy') return 'Copying';
    return 'Backing up';
  }
  return { paused: 'Paused', waiting: 'Waiting for the box', verifying: 'Verifying', done: 'Done', failed: 'Failed', stopped: 'Stopped' }[item.state] || item.state;
}

// ---- Samples for the demo (castle.dogs.red/demo/?tray=1), where there is no box ----

/** A demo popup's lists: one of each kind, some moving, some ended. `now` keeps the times fresh. */
export function demoItems(now = Date.now()) {
  const GB = 1024 ** 3;
  const MB = 1024 ** 2;
  return [
    { key: 'demo-up', kind: 'upload', name: 'Summer 2019', from: 'Chrome on Windows', to: 'People/You/Pictures/Summer 2019', bytes: 1.62 * GB, total: 3.9 * GB, percent: percentOf(1.62 * GB, 3.9 * GB), rate: 18.4 * MB, state: 'running', step: '', error: '', started: now - 95_000, ended: 0, files: 212, filesTotal: 530, steps: null, local: '' },
    { key: 'demo-down', kind: 'download', name: 'Birthday.mkv', from: 'People/You/Videos', to: 'Castle on DESKTOP', bytes: 410 * MB, total: 1.1 * GB, percent: percentOf(410 * MB, 1.1 * GB), rate: 42.1 * MB, state: 'running', step: '', error: '', started: now - 20_000, ended: 0, files: 1, filesTotal: 1, steps: null, local: '' },
    {
      key: 'demo-backup', kind: 'backup', name: 'Games Setup', from: 'D:\\Games\\Setup', to: 'Backups/Games Setup', bytes: 23.6 * GB, total: 61.2 * GB, percent: percentOf(23.6 * GB, 61.2 * GB), rate: 96.2 * MB, state: 'running', step: 'send', file: 'fg-07.bin', error: '', started: now - 600_000, ended: 0, files: 9, filesTotal: 24, local: 'demo',
      steps: [
        { key: 'analyze', step: 'analyze', state: 'done', started: now - 600_000, ended: now - 598_000, files: 24, bytes: 61.2 * GB },
        { key: 'sample', step: 'sample', state: 'done', started: now - 598_000, ended: now - 590_000, detail: 'Already compressed: sent as it is' },
        { key: 'send', step: 'send', state: 'running', started: now - 590_000, ended: 0, bytes: 23.6 * GB, files: 9 },
      ],
    },
    { key: 'demo-done', kind: 'upload', name: '3 items', from: 'Chrome on Windows', to: 'People/You/Documents', bytes: 52 * MB, total: 52 * MB, percent: 100, rate: 1.3 * MB, state: 'done', step: '', error: '', started: now - 3_600_000, ended: now - 3_560_000, files: 3, filesTotal: 3, steps: null, local: '' },
    { key: 'demo-failed', kind: 'download', name: 'Tax return 2025.pdf', from: 'People/You/Documents', to: 'iPhone', bytes: 0.4 * MB, total: 2.1 * MB, percent: percentOf(0.4 * MB, 2.1 * MB), rate: 0, state: 'failed', step: '', error: 'The connection dropped', started: now - 7_400_000, ended: now - 7_390_000, files: 1, filesTotal: 1, steps: null, local: '' },
  ];
}
