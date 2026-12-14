// Automations waiting for a person: a site's security check, say (castle library `pause
// whenever`). The box says so in its global log, which rings the phone (android-watch.mjs,
// "stable.waiting"); this is the other half, in the app. While the app is open and in front
// it looks at the Stable now and then, and the moment the app comes back to the front (a tap
// on that notification), so StableCall.svelte can offer to open the bot's screen at once.

// The box says so on its push stream (alerts.svelte.js calls look); this is only the fallback.
import { every } from './poll.svelte.js';

const LOOK_MS = 5 * 60_000;
const WAITING = 'waiting for you';
/** A ring this recent opens the run by itself when the app comes to the front (the tap on it). */
const CALL_FRESH_MS = 10 * 60_000;

class StableWaiting {
  /** [{ id, name, bot, run, message }] for every automation whose newest run waits for a person. */
  waiting = $state([]);
  /** The bot the person asked to answer: ClonesSection opens its screen in Take Control. */
  call = $state(null);
  /** Runs answered or put aside (LATER): not offered again while that wait lasts. */
  #later = new Set();
  #source = null;
  #stop = null;
  #looking = false;

  /** Watches the box this window is signed in to, for an admin; stops for anyone else. */
  follow(source, admin) {
    this.#source = admin && typeof source?.clones === 'function' ? source : null;
    this.#stop?.();
    this.#stop = null;
    this.waiting = [];
    if (!this.#source) return;
    this.#stop = every('stable.waiting', () => this.look(), LOOK_MS);
    if (typeof document !== 'undefined' && !this.#listening) {
      this.#listening = true;
      document.addEventListener('visibilitychange', () => document.visibilityState === 'visible' && this.look());
    }
    this.look();
  }

  #listening = false;
  /** Opens the Stable (set by StableCall, which has the shell). */
  #go = null;
  onAnswer(go) {
    this.#go = go;
  }

  #rang() {
    try {
      return Number(window.CastleWatch?.takeStableCall?.() || 0);
    } catch {
      return 0;
    }
  }

  async look() {
    const source = this.#source;
    if (!source || this.#looking || (typeof document !== 'undefined' && document.visibilityState === 'hidden')) return;
    this.#looking = true;
    try {
      const list = await source.clones();
      const automations = Array.isArray(list) ? list : list?.automations || [];
      const now = automations.map((a) => ({ a, run: a.latest?.run })).filter(({ run }) => run && run.status === 'running' && String(run.said || '').startsWith(WAITING));
      // A run that is no longer waiting is forgotten here, so its next wait is offered again.
      const still = new Set(now.map(({ run }) => run.id));
      for (const id of this.#later) if (!still.has(id)) this.#later.delete(id);
      this.waiting = now
        .filter(({ run }) => !this.#later.has(run.id))
        .map(({ a, run }) => ({ id: a.id, name: a.name, bot: run.bot, run: run.id, message: String(run.said).slice(WAITING.length).replace(/^:\s*/, '') }));
      // The phone rang ("needs you") and the app came to the front: straight to that run's screen.
      const rang = this.#rang();
      if (rang && Date.now() - rang < CALL_FRESH_MS && this.waiting.length) {
        this.answer(this.waiting[0]);
        this.#go?.();
      }
    } catch {
      /* no Stable on this box, or not reachable just now */
    } finally {
      this.#looking = false;
    }
  }

  /** ANSWER IT: the Stable opens that bot's screen to take control (StableCall switches to it). */
  answer(w) {
    this.call = { automation: w.id, bot: w.bot, at: Date.now() };
    this.waiting = this.waiting.filter((x) => x.run !== w.run);
    this.#later.add(w.run);
  }

  later(w) {
    this.#later.add(w.run);
    this.waiting = this.waiting.filter((x) => x.run !== w.run);
  }
}

export const stableWaiting = new StableWaiting();
