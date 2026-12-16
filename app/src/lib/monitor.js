// The monitor: a small window that stays on top and shows what the box is doing
// (components/monitor/MonitorPage.svelte), and the words and numbers it shares with
// Box > Activity.
//
// The monitor is the app opened with ?widget=1. In the desktop app it is a second window
// without a frame, kept above the others (app/src-tauri/src/lib.rs); in a browser it is a
// small pop-up. It signs in with nothing of its own: it reads the box session the app keeps
// (box.js), so signing out in the app signs the monitor out too.
//
// Its Screen and Terminal buttons take the main window to Box > Screen or Terminal: the
// desktop app shows the main window and tells it (the `castle-open` event); a browser
// pop-up tells the tab that opened it (a message from the same origin), or opens a tab.

import { isDesktopApp } from './box.js';
import { fmtSize } from './format.js';

const OPEN_EVENT = 'castle-open';
const VIEWS = ['screen', 'terminal', 'activity'];
/** The sections the tray popup may send the main window to (app/src-tauri/src/tray.rs). */
const SECTIONS = ['home', 'transfers', 'settings'];
const POPUP_NAME = 'castle-monitor';
const POPUP_SIZE = 'popup,width=320,height=320';
// The activity bar: nothing below 1 KB/s, full at 500 MB/s, on a log scale so a small
// write once a second still shows.
const BAR_FLOOR = 1024;
const BAR_FULL = 500 * 1024 * 1024;

/** True when this page is the monitor (?widget=1). */
export function isMonitorPage() {
  return typeof location !== 'undefined' && new URLSearchParams(location.search).get('widget') === '1';
}

/** The desktop app on a computer (not the phone app, which has no second window). */
export function isDesktopComputer() {
  if (!isDesktopApp()) return false;
  return !/Android|iPhone|iPad|iPod/i.test(navigator.userAgent || '');
}

/** Whether the Monitor button makes sense here: the desktop app on a computer, or a browser. */
export function canOpenMonitor() {
  return !isDesktopApp() || isDesktopComputer();
}

/** Shows or hides the monitor: the desktop app's window, or a pop-up in a browser. */
export async function toggleMonitor() {
  if (isDesktopApp()) {
    const { invoke } = await import('@tauri-apps/api/core');
    return invoke('monitor_toggle');
  }
  // /demo stays the demo; anywhere else the monitor is the app's own page.
  window.open(`${location.pathname}?widget=1`, POPUP_NAME, POPUP_SIZE);
}

/** The monitor's own window goes away (its close button). */
export async function closeMonitor() {
  if (isDesktopApp()) {
    const { invoke } = await import('@tauri-apps/api/core');
    return invoke('monitor_toggle');
  }
  window.close();
}

/**
 * From the monitor: brings the main window forward at Box > `view` (screen, terminal,
 * activity), or just brings it forward (null), e.g. to sign in.
 */
export async function openInCastle(view = null) {
  const wanted = VIEWS.includes(view) ? view : null;
  if (isDesktopApp()) {
    const { invoke } = await import('@tauri-apps/api/core');
    return invoke('monitor_open_main', { view: wanted });
  }
  const opener = window.opener && !window.opener.closed ? window.opener : null;
  if (opener) {
    try {
      opener.postMessage({ castle: OPEN_EVENT, view: wanted }, location.origin);
      opener.focus();
      return;
    } catch {
      /* the tab that opened it went elsewhere: open a new one */
    }
  }
  const base = location.pathname;
  window.open(wanted ? `${base}?section=home&view=${wanted}` : base, '_blank');
}

/**
 * In the main app: calls `heard(view)` when the monitor asks to show Home > Specs > view, and
 * `heard(null, section)` when the tray popup asks for a section (Home, Transfers, Settings).
 * Returns a function that stops listening.
 */
export function listenForMonitor(heard) {
  const onMessage = (e) => {
    if (e.origin !== location.origin || e.data?.castle !== OPEN_EVENT) return;
    heard(VIEWS.includes(e.data.view) ? e.data.view : null);
  };
  window.addEventListener('message', onMessage);
  let unlisten = null;
  let stopped = false;
  if (isDesktopComputer()) {
    import('@tauri-apps/api/event')
      .then(({ listen }) => listen(OPEN_EVENT, (e) => heard(VIEWS.includes(e.payload?.view) ? e.payload.view : null, SECTIONS.includes(e.payload?.section) ? e.payload.section : null)))
      .then((stop) => (stopped ? stop() : (unlisten = stop)))
      .catch(() => {});
  }
  return () => {
    stopped = true;
    window.removeEventListener('message', onMessage);
    unlisten?.();
  };
}

// ---- Numbers and words shared by the monitor and Box > Activity ----

/** Bytes per second, short: "20 KB/s", "0 B/s". */
export function fmtRate(bytesPerSec) {
  return `${fmtSize(Math.round(bytesPerSec || 0))}/s`;
}

/** How full a disk's activity bar is, 0 to 100, from what it read and wrote per second. */
export function activityLevel(disk) {
  const bytes = (disk?.readBytesPerSec || 0) + (disk?.writtenBytesPerSec || 0);
  const byBytes = bytes < BAR_FLOOR ? 0 : (Math.log(bytes / BAR_FLOOR) / Math.log(BAR_FULL / BAR_FLOOR)) * 100;
  return Math.max(0, Math.min(100, Math.max(byBytes, disk?.busyPercent || 0)));
}

/** A disk in a word or two: "SSD", "USB HDD". */
export function diskLabel(disk) {
  return [disk.connection === 'USB' ? 'USB' : '', disk.kind || 'Disk'].filter(Boolean).join(' ');
}

/** The disk writing the most right now, or null when none is writing. */
export function busiestDisk(disks) {
  let best = null;
  for (const d of disks || []) if (d.writtenBytesPerSec > 0 && (!best || d.writtenBytesPerSec > best.writtenBytesPerSec)) best = d;
  return best;
}

/** A share as words: "23%". */
export const pct = (n) => `${Math.round(n || 0)}%`;
