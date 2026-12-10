// The downloads this page handed to the browser, followed on the box while they go: the
// browser saves a download link by itself and never says how far it got, but the box counts
// what it sent (castled/src/download.rs). Asked about once a second while any is going;
// the download bar (components/DownloadBar.svelte) shows them.

import { ENDED, readDownload, ticketOf } from './download-progress.js';

const EVERY_MS = 1000;
/** A saved one stays on the bar this long; a failed or stopped one until it is closed. */
const DONE_STAYS_MS = 8000;
/** A link the browser never opened in this long is let go of. */
const NEVER_OPENED_MS = 2 * 60 * 1000;
const MOST = 20;
/** Asks that fail in a row before the bar gives up (a box too old to say, or gone). */
const GIVE_UP = 10;

class DownloadWatch {
  /** { ticket, name, state, sent, size, exact, started, ended, rate, at, added } */
  list = $state([]);
  #box = null;
  #timer = 0;
  #asking = false;
  #failed = 0;

  /** Follows `link` ({ url, name }) from `box`, which can ask the box how it goes. */
  watch(box, link) {
    const ticket = ticketOf(link?.url);
    if (!ticket || typeof box?.post !== 'function') return;
    this.#box = box;
    const fresh = { ticket, name: link.name || 'Download', state: 'waiting', sent: 0, size: null, exact: false, started: 0, ended: 0, rate: 0, at: 0, added: Date.now() };
    this.list = [fresh, ...this.list.filter((d) => d.ticket !== ticket)].slice(0, MOST);
    this.#soon(400);
  }

  close(ticket) {
    this.list = this.list.filter((d) => d.ticket !== ticket);
  }

  #soon(ms = EVERY_MS) {
    clearTimeout(this.#timer);
    this.#timer = setTimeout(() => this.#ask(), ms);
  }

  async #ask() {
    if (this.#asking) return;
    const going = this.list.filter((d) => !ENDED.has(d.state));
    if (!going.length || !this.#box) return;
    this.#asking = true;
    try {
      const answer = await (await this.#box.post('/download-progress', { tickets: going.map((d) => d.ticket) })).json();
      const at = Date.now();
      const links = answer?.links || {};
      this.#failed = 0;
      this.list = this.list.map((d) => {
        if (ENDED.has(d.state)) return d;
        const seen = links[d.ticket];
        // Not opened yet: wait a while for the browser before letting it go.
        const next = seen?.state === 'waiting' && at - d.added > NEVER_OPENED_MS ? { ...d, state: 'gone' } : readDownload(d, seen, at);
        if (next.state === 'done' || next.state === 'gone') setTimeout(() => this.close(d.ticket), DONE_STAYS_MS);
        return next;
      });
    } catch {
      // Offline for a moment: try again on the next tick. A box too old to say: let them go.
      if (++this.#failed >= GIVE_UP) {
        this.#failed = 0;
        this.list = this.list.filter((d) => ENDED.has(d.state));
      }
    } finally {
      this.#asking = false;
    }
    if (this.list.some((d) => !ENDED.has(d.state))) this.#soon();
  }
}

export const downloadWatch = new DownloadWatch();
