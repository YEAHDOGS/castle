// Torrent notices for the person signed in (castled/src/torrents.rs, GET /torrents/notices):
// started, the file list arrived, downloaded, done, stalled, a problem, removed, a tracker
// removed, a connection limit reached, Mullvad down and back. Only the notices for torrents
// this person started come here; the box keeps them apart.
//
// While Castle is open (the desktop app, a browser) each one shows inside Castle and as a
// system notification when the device allows them. On Android the phone's own watcher posts
// them, with a progress notification while a torrent downloads, even when Castle is closed
// (app/scripts/android-watch.mjs); here the page only keeps the list for Links and
// Downloads > Torrents. A notice seen once is not shown again (the last one seen is kept per
// box on this device).

import { store } from './store.svelte.js';
import { notifyDevice } from './reminders.js';

const SEEN_KEY = 'castle.torrents.seen';
const RETRY_MS = [3_000, 5_000, 10_000, 20_000, 30_000];
/** Kinds said out loud (the rest only go in the list). */
const LOUD = new Set(['added', 'files', 'finished', 'seeded', 'stalled', 'problem', 'removed', 'tracker', 'limit', 'door', 'settings']);
const KEPT = 80;

const onPhone = () => typeof window !== 'undefined' && !!window.CastleWatch;

function readSeen(url) {
  try {
    return Number(JSON.parse(localStorage.getItem(SEEN_KEY) || '{}')[url]) || 0;
  } catch {
    return 0;
  }
}

function writeSeen(url, seq) {
  try {
    const all = JSON.parse(localStorage.getItem(SEEN_KEY) || '{}');
    all[url] = seq;
    localStorage.setItem(SEEN_KEY, JSON.stringify(all));
  } catch {
    /* storage blocked: notices may show again next time */
  }
}

class TorrentNotices {
  /** The last notices, newest first. */
  list = $state([]);
  /** Live progress by torrent hash: { progress, dl, up, eta, at }. */
  live = $state({});

  #url = '';
  #controller = null;

  /** Starts following the box this window is signed in to (admins: torrents are theirs). */
  follow(adapter, admin) {
    if (!adapter?.isBox || !adapter.followTorrents || !admin) return this.stop();
    if (this.#url === adapter.url && this.#controller) return;
    this.stop();
    this.#url = adapter.url;
    this.#run(adapter);
  }

  stop() {
    this.#controller?.abort();
    this.#controller = null;
    this.#url = '';
    this.list = [];
    this.live = {};
  }

  /** Takes a notice off the list (its buttons were used). */
  dismiss(seq) {
    this.list = this.list.filter((n) => n.seq !== seq);
  }

  async #run(adapter) {
    const controller = new AbortController();
    this.#controller = controller;
    let attempt = 0;
    while (!controller.signal.aborted) {
      const opened = Date.now();
      try {
        const how = await adapter.followTorrents((event, data) => this.#heard(adapter.url, event, data), controller.signal);
        if (how === 'refused' || how === 'off') return; // not an admin, signed out, or no live line here
      } catch {
        /* the line dropped: tried again below */
      }
      if (controller.signal.aborted) return;
      attempt = Date.now() - opened > 60_000 ? 0 : attempt + 1;
      await new Promise((done) => setTimeout(done, RETRY_MS[Math.min(attempt, RETRY_MS.length - 1)]));
    }
  }

  #heard(url, event, data) {
    if (event === 'hello') {
      const recent = (data.recent || []).slice().reverse();
      this.list = recent.slice(0, KEPT);
      // What arrived while Castle was closed is told once, quietly, in one line.
      const seen = readSeen(url);
      const missed = recent.filter((n) => n.seq > seen && LOUD.has(n.kind));
      if (seen && missed.length && !onPhone()) store.toast(missed.length === 1 ? `${missed[0].title}` : `${missed.length} torrent notices while Castle was closed (Links and Downloads > Torrents)`, 5000);
      if (recent[0]) writeSeen(url, recent[0].seq);
      return;
    }
    if (event === 'progress') {
      this.live = { ...this.live, [data.hash]: { progress: data.progress, dl: data.dl, up: data.up, eta: data.eta, at: Date.now() } };
      return;
    }
    if (event !== 'notice') return;
    this.list = [data, ...this.list].slice(0, KEPT);
    writeSeen(url, data.seq);
    if (!LOUD.has(data.kind)) return;
    if (!onPhone()) {
      store.toast(data.detail ? `${data.title}. ${data.detail}` : data.title, data.kind === 'limit' || data.kind === 'problem' ? 8000 : 5000);
      notifyDevice(data.title, { body: data.detail, tag: data.hash ? `torrent-${data.hash}-${data.kind}` : `torrent-${data.seq}` });
    }
  }
}

export const torrentNotices = new TorrentNotices();
