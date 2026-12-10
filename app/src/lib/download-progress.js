// How a download from the box is going, in numbers and words, for the download bar
// (components/DownloadBar.svelte). The box counts what each download link has sent
// (castled/src/download.rs, POST /download-progress); these turn two readings into a
// speed, a share done and a line of text. Plain functions, so node --test can check them.

import { fmtSize } from './format.js';

/** States the box says a download ended in. */
export const ENDED = new Set(['done', 'failed', 'stopped', 'gone']);

/** How much the newest reading counts in the speed: the rest is the speed before it. */
const NEW_WEIGHT = 0.35;

/** The ticket in a download link (`/api/v1/download/<32 hex>`), or '' if it has none. */
export function ticketOf(url = '') {
  const last = String(url).split('?')[0].split('/').pop() || '';
  return last.length === 32 && [...last].every((c) => '0123456789abcdefABCDEF'.includes(c)) ? last : '';
}

/**
 * The speed in bytes a second after a new reading: `sent` bytes at `at` ms, when the reading
 * before was `before` ({ sent, at, rate }). Smoothed, so one slow second does not swing it.
 */
export function nextRate(before, sent, at) {
  if (!before || !before.at || at <= before.at || sent < before.sent) return before?.rate || 0;
  const now = ((sent - before.sent) * 1000) / (at - before.at);
  return before.rate ? before.rate * (1 - NEW_WEIGHT) + now * NEW_WEIGHT : now;
}

/** The share done, 0 to 100, or null when the size is not known. Not 100 until it is done. */
export function percentOf(d) {
  if (d.state === 'done') return 100;
  if (!d.size) return null;
  return Math.min(99, Math.floor((d.sent / d.size) * 100));
}

/** "2 min left", "40 s left", or '' when it cannot say. */
export function timeLeft(d) {
  if (d.state !== 'sending' || !d.size || !d.rate || d.sent >= d.size) return '';
  const s = Math.ceil((d.size - d.sent) / d.rate);
  if (s < 60) return `${s} s left`;
  if (s < 3600) return `${Math.round(s / 60)} min left`;
  const h = Math.floor(s / 3600);
  return `${h} h ${Math.round((s % 3600) / 60)} min left`;
}

/** A speed as "12.4 MB/s". */
export const rateWords = (rate) => `${fmtSize(Math.round(rate))}/s`;

/** The line under a download's name: how much of how much, how fast, how long. */
export function progressLine(d) {
  const size = d.size ? `${d.exact ? '' : 'about '}${fmtSize(d.size)}` : 'size not known yet';
  if (d.state === 'waiting') return d.size ? `Starting · ${size}` : 'Starting…';
  if (d.state === 'done') return `Saved · ${fmtSize(d.size || d.sent)}${d.ended > d.started && d.started ? ` in ${spent(d.ended - d.started)}` : ''}`;
  if (d.state === 'failed') return `Failed after ${fmtSize(d.sent)} of ${size}`;
  if (d.state === 'stopped') return `Stopped at ${fmtSize(d.sent)} of ${size}`;
  if (d.state === 'gone') return 'The box no longer has this download';
  return [`${fmtSize(d.sent)} of ${size}`, d.rate ? rateWords(d.rate) : '', timeLeft(d)].filter(Boolean).join(' · ');
}

function spent(ms) {
  const s = Math.max(1, Math.round(ms / 1000));
  if (s < 60) return `${s} s`;
  if (s < 3600) return `${Math.floor(s / 60)} min ${s % 60} s`;
  return `${Math.floor(s / 3600)} h ${Math.round((s % 3600) / 60)} min`;
}

/**
 * A download after the box's reading `seen` ({ state, sent, size, exact, started, ended }) at
 * `at` ms: its speed worked out from the reading before. A missing reading means the box let
 * the link go; one that never started by then just ends.
 */
export function readDownload(d, seen, at) {
  if (!seen) return { ...d, state: d.state === 'sending' ? 'stopped' : 'gone', rate: 0 };
  // A download started over (the browser resumed it) starts the speed over too.
  const restarted = seen.started && d.started && seen.started !== d.started;
  const before = restarted || d.state !== 'sending' ? null : { sent: d.sent, at: d.at, rate: d.rate };
  const rate = seen.state === 'sending' ? nextRate(before, seen.sent, at) : 0;
  return { ...d, ...seen, rate, at };
}
