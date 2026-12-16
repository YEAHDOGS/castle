// Hears the box say it is going, and says so (castled/src/global.rs, GET /alerts).
//
// On Android the phone's own watcher does it (app/scripts/android-watch.mjs): a small
// service with a quiet, permanent notification that keeps one connection to the box open,
// even when Castle is closed, and posts a notification when the box shuts down, stops
// answering, or comes back. Here it is only started, stopped and asked about.
//
// Everywhere else (the desktop app, a browser) the open window watches the same stream and
// shows a toast. Only admins watch: the stream is theirs.
//
// A self-hosted castle reached through castle.dogs.red may not hold a line open (each open
// minute is the free plan's time: notes/self-host.md). There the stream is refused with
// `X-Castle-Live: off`, and the window asks `/alerts?after=<seq>` every POLL_MS instead, only
// while it is in view.

import { store } from './store.svelte.js';
import { heardEntry, heardLog } from './outage.js';
import { door } from './door.svelte.js';
import { stableWaiting } from './stable-waiting.svelte.js';
import { prefs } from './prefs.svelte.js';
import { SETTINGS, ringsPhone } from './settings.js';
import { liveOff } from './live.js';

const API_BASE = '/api/v1';
/** No answer for this long while nothing was announced: the box stopped answering. */
const SILENT_MS = 60_000;
/** The box pings every 20 s; a line quiet for this long is dead. */
const DEAD_LINE_MS = 50_000;
const RETRY_MS = [3_000, 5_000, 10_000, 20_000, 30_000];
/** Where the stream is refused: one ask every 3 minutes, about 480 a day for a window left open. */
export const POLL_MS = 180_000;


const native = () => (typeof window !== 'undefined' ? window.CastleWatch : null);
const clock = (ms) => new Date(ms).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });

function span(ms) {
  const minutes = Math.round(ms / 60_000);
  if (minutes < 1) return 'under a minute';
  if (minutes < 60) return `${minutes} minute${minutes === 1 ? '' : 's'}`;
  const hours = Math.floor(minutes / 60);
  return `${hours} hour${hours === 1 ? '' : 's'} ${minutes % 60} min`;
}

/** What a newly answering box says about the time it was away (from hello.recent). */
export function backSentence(hello, lastBoot) {
  const recent = hello?.recent || [];
  const started = recent.find((e) => e.action === 'box.started');
  const ended = recent.find((e) => e.action === 'box.power-lost' || e.action === 'box.shutdown');
  if (lastBoot && hello.boot && hello.boot !== lastBoot && started) {
    const off = ended && started.at > ended.at ? `, off ${span(started.at - ended.at)}` : '';
    const how = ended?.action === 'box.power-lost' ? ` It lost power at ${clock(ended.at)}${off}.` : ended ? ` It shut down at ${clock(ended.at)}${off}.` : '';
    return `Castle is back: the box started at ${clock(started.at)}.${how}`;
  }
  return 'Castle answers again.';
}

/** The words for one entry the box sends while it is going, or '' for one that needs none. */
export function goingSentence(entry) {
  if (entry?.action === 'box.shutdown') return 'Castle is shutting down: the box is going off.';
  if (entry?.action === 'castle.stopping') return 'Castle is restarting. The box stays on.';
  return '';
}

class Alerts {
  /** Whether the phone's watcher runs (Android only), for the switch in Security > Global log. */
  phone = $state(null);

  #url = '';
  #controller = null;
  #lastBoot = '';
  #announced = false;
  #downSince = 0;
  #told = false;
  #seq = -1;

  /** Starts watching the box this window is signed in to, if the person is an admin. */
  follow(adapter, admin) {
    if (!adapter?.isBox || (!adapter.session && !adapter.cookie) || !admin) return this.stop();
    // Through castle.dogs.red every call is signed by the device's key, which lives in the
    // app's own page: the phone's watcher cannot sign yet, so the open window watches there.
    const watcher = adapter.door ? null : native();
    if (watcher) {
      // The phone's watcher runs by itself; it stays off only if the person turned it off.
      try {
        if (!watcher.isOff()) watcher.start(adapter.url, adapter.session);
        this.sendNotify();
        this.phone = watcher.running();
      } catch {
        this.phone = false;
      }
      return;
    }
    if (this.#url === adapter.url && this.#controller) return;
    this.stop();
    this.#url = adapter.url;
    this.#run(adapter);
  }

  /** Signing out, or another box: the window stops watching (and so does the phone). */
  stop() {
    this.#controller?.abort();
    this.#controller = null;
    this.#url = '';
    this.#seq = -1;
    try {
      native()?.stop(false);
    } catch {
      /* no watcher on this device */
    }
  }

  /** The switch in Security > Global log, on a phone. */
  setPhone(on) {
    const watcher = native();
    if (!watcher || store.adapter?.door) return;
    try {
      if (on) watcher.start(store.adapter.url, store.adapter.session);
      else watcher.stop(true);
      this.phone = watcher.running();
    } catch {
      this.phone = false;
    }
  }

  /** Settings > Notifications, to the phone's watcher (it reads them for each entry). */
  sendNotify() {
    const watcher = native();
    if (!watcher?.setNotify) return; // not the phone app, or one from before the switches
    const chosen = {};
    for (const s of SETTINGS) if (ringsPhone(s)) chosen[s.id] = !!prefs.get(s.id);
    try {
      watcher.setNotify(JSON.stringify(chosen));
    } catch {
      /* the watcher keeps what it had */
    }
  }

  get onPhone() {
    return !!native() && !store.adapter?.door;
  }

  async #run(adapter) {
    const controller = new AbortController();
    this.#controller = controller;
    let attempt = 0;
    let polling = false;
    while (!controller.signal.aborted) {
      const opened = Date.now();
      try {
        if (polling) await this.#ask(adapter, controller);
        else polling = (await this.#listen(adapter, controller)) === 'poll';
        if (polling) {
          await this.#nextAsk(controller);
          continue;
        }
      } catch {
        /* the line dropped; said below if it stays down */
      }
      if (controller.signal.aborted) return;
      if (!this.#downSince) this.#downSince = Date.now();
      if (!this.#announced && !this.#told && Date.now() - this.#downSince > SILENT_MS) {
        this.#told = true;
        store.toast(`Castle stopped answering at ${clock(this.#downSince)}. The box may be off, or this device cannot reach it.`);
      }
      attempt = Date.now() - opened > 60_000 ? 0 : attempt + 1;
      await new Promise((done) => setTimeout(done, polling ? POLL_MS : RETRY_MS[Math.min(attempt, RETRY_MS.length - 1)]));
    }
  }

  /** Waits POLL_MS, and then until the window is in view. */
  async #nextAsk(controller) {
    await new Promise((done) => setTimeout(done, POLL_MS));
    while (!controller.signal.aborted && typeof document !== 'undefined' && document.visibilityState === 'hidden') {
      await new Promise((done) => document.addEventListener('visibilitychange', done, { once: true }));
    }
  }

  /** Once: what the box said since the last ask. The first ask only learns where the log is. */
  async #ask(adapter, controller) {
    const { url, session } = adapter;
    const after = Math.max(this.#seq, 0);
    const res = await adapter.send(`${url}${API_BASE}/alerts?after=${after}`, { headers: { ...(adapter.cookie ? {} : { Authorization: `Bearer ${session}` }) }, signal: controller.signal, cache: 'no-store' });
    if (res.status === 401 || res.status === 403) return controller.abort();
    if (!res.ok) throw new Error('no answer');
    const { hello, entries } = await res.json();
    this.#heard('hello', hello);
    const first = this.#seq < 0;
    for (const entry of Array.isArray(entries) ? entries : []) {
      if (typeof entry?.seq === 'number') this.#seq = Math.max(this.#seq, entry.seq);
      if (!first) this.#heard('entry', entry);
    }
    if (first) this.#seq = Math.max(this.#seq, 0, ...(hello?.recent || []).map((e) => e?.seq || 0));
  }

  async #listen(adapter, controller) {
    const { url, session } = adapter;
    const res = await adapter.send(url + API_BASE + '/alerts', { headers: { ...(adapter.cookie ? {} : { Authorization: `Bearer ${session}` }), Accept: 'text/event-stream' }, signal: controller.signal, cache: 'no-store' });
    if (res.status === 401 || res.status === 403) {
      controller.abort(); // signed out or not an admin: nothing to watch
      return;
    }
    if (liveOff(res)) {
      await this.#ask(adapter, controller);
      return 'poll';
    }
    if (!res.ok || !res.body) throw new Error('no stream');
    const reader = res.body.getReader();
    const decoder = new TextDecoder();
    let buffer = '';
    for (;;) {
      let timer;
      const quiet = new Promise((_, fail) => {
        timer = setTimeout(() => fail(new Error('quiet')), DEAD_LINE_MS);
      });
      let read;
      try {
        read = await Promise.race([reader.read(), quiet]);
      } catch (err) {
        reader.cancel().catch(() => {});
        throw err;
      } finally {
        clearTimeout(timer);
      }
      const { value, done } = read;
      if (done) return;
      buffer += decoder.decode(value, { stream: true });
      let cut;
      while ((cut = buffer.indexOf('\n\n')) >= 0) {
        const block = buffer.slice(0, cut);
        buffer = buffer.slice(cut + 2);
        const event = /^event: (.*)$/m.exec(block)?.[1];
        const data = /^data: (.*)$/m.exec(block)?.[1];
        let parsed = null;
        try {
          parsed = data ? JSON.parse(data) : null;
        } catch {
          /* not for us */
        }
        this.#heard(event, parsed);
      }
    }
  }

  #heard(event, data) {
    if (event === 'hello') {
      heardLog(this.#url, data?.recent, data?.boot);
      if (this.#downSince && (this.#told || this.#announced)) store.toast(backSentence(data, this.#lastBoot));
      this.#lastBoot = data?.boot || this.#lastBoot;
      this.#downSince = 0;
      this.#announced = false;
      this.#told = false;
    } else if (event === 'entry') {
      heardEntry(this.#url, data);
      const said = goingSentence(data);
      if (said) {
        this.#announced = true;
        store.toast(said);
      } else if (typeof data?.action === 'string' && (data.action.startsWith('door.') || data.action.startsWith('apps.'))) {
        // A join request, an owner linking their account, a device asking to open a sensitive
        // app: the prompt (JoinPrompt.svelte) offers Approve and Deny once it is fetched.
        door.load();
      } else if (data?.action === 'download.finished' || data?.action === 'download.failed') {
        store.toast(data.detail, 6000);
      } else if (data?.action === 'stable.waiting') {
        // An automation waits for a person (a site's security check): open its screen to answer it.
        store.toast(data.detail, 15000);
        stableWaiting.look();
      }
    }
  }
}

export const alerts = new Alerts();
