// The public door, as the Owner's app sees it (castled/src/door.rs): join requests waiting
// for Approve or Deny, and the invite links. The box keeps nothing of this itself but who it
// let in; requests and invites live at c.dogs.red, and the box asks for them.

import { store } from './store.svelte.js';

/** Expiry choices for a new invite, in seconds (null: never). */
export const INVITE_EXPIRY = [
  { label: '15 minutes', seconds: 15 * 60 },
  { label: '1 hour', seconds: 60 * 60 },
  { label: '1 day', seconds: 24 * 60 * 60 },
  { label: '1 week', seconds: 7 * 24 * 60 * 60 },
  { label: '1 month', seconds: 30 * 24 * 60 * 60 },
  { label: 'Never', seconds: null },
];
/** Use caps for a new invite (null: no cap). */
export const INVITE_USES = [1, 5, 10, 50, null];
const LOOK_EVERY_MS = 60_000;

class Door {
  /** What GET /door answered, or null before the first answer. */
  status = $state(null);
  error = $state('');
  busy = $state('');
  /** Request ids the Owner put aside for now (the prompt hides them until the next one). */
  dismissed = $state([]);
  #timer = null;

  get on() {
    return !!this.status?.on;
  }

  get pending() {
    return (this.status?.requests || []).filter((r) => r.status === 'pending');
  }

  get prompts() {
    return this.pending.filter((r) => !this.dismissed.includes(r.person));
  }

  /** Whether this window can ask: a box adapter that knows the door's calls. */
  get able() {
    return !store.isDemo && typeof store.adapter?.doorStatus === 'function' && !!store.boxUrl;
  }

  async load() {
    if (!this.able) return;
    try {
      this.status = await store.adapter.doorStatus();
      this.error = '';
    } catch (err) {
      this.error = err?.message || 'The public door could not be reached';
    }
  }

  /** Looks now and then every minute while an admin is signed in; stops otherwise. */
  follow(admin) {
    clearInterval(this.#timer);
    this.#timer = null;
    if (!admin || !this.able) {
      this.status = null;
      return;
    }
    this.load();
    this.#timer = setInterval(() => this.load(), LOOK_EVERY_MS);
  }

  async decide(request, approve) {
    this.busy = request.person;
    try {
      await store.adapter.doorDecide(request.person, approve);
      store.toast(approve ? `${request.name || 'They'} can come in now` : `Request from ${request.name || 'them'} refused`);
      await this.load();
    } catch (err) {
      store.toast(err?.message || 'That did not work');
    } finally {
      this.busy = '';
    }
  }

  dismiss(request) {
    this.dismissed = [...this.dismissed, request.person];
  }

  /** Makes an invite and answers its link (shown once: only its hash is kept). */
  async invite(expiresIn, maxUses) {
    this.busy = 'invite';
    try {
      const made = await store.adapter.doorInvite(expiresIn, maxUses);
      await this.load();
      return made.url;
    } finally {
      this.busy = '';
    }
  }

  async revoke(id) {
    this.busy = id;
    try {
      await store.adapter.doorRevoke(id);
      await this.load();
    } catch (err) {
      store.toast(err?.message || 'That did not work');
    } finally {
      this.busy = '';
    }
  }
}

export const door = new Door();
