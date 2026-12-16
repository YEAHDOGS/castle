// The public door, as the Owner's app sees it (castled/src/door.rs): join requests waiting
// for Approve or Deny, and the invite links. The box keeps nothing of this itself but who it
// let in and what each may open; requests and invites live at castle.dogs.red, and the box asks
// for them. Also here: the apps on the box (its registry) and the devices waiting to open a
// sensitive one, which an admin at home approves the same way. And the devices themselves:
// which may come in through castle.dogs.red at all, and the new ones waiting to be allowed
// (castled/src/door/devices.rs). The box decides that, never castle.dogs.red.

import { store } from './store.svelte.js';
import { every } from './poll.svelte.js';
import { cleanGrants, sameGrants } from './grants.js';
import {
  INVITE_EXPIRY_PRESETS,
  INVITE_LABEL_MAX,
  INVITE_NOTE_MAX,
  INVITE_USES_MIN,
  INVITE_USES_MAX,
  INVITE_MAX_DAYS,
  buildInvitePayload,
  buildInviteEditPayload,
  cleanInviteUrl,
} from './invites.js';

export { INVITE_EXPIRY_PRESETS, INVITE_LABEL_MAX, INVITE_NOTE_MAX, INVITE_USES_MIN, INVITE_USES_MAX, INVITE_MAX_DAYS };
/** Expiry choices for a new invite, in seconds (max 90 days). */
export const INVITE_EXPIRY = INVITE_EXPIRY_PRESETS;
/** Common use-cap shortcuts for a new invite (1 to 50). */
export const INVITE_USES = [1, 5, 10, 25, 50];
// Join requests arrive on the box's push stream (alerts.svelte.js calls load); this is only the
// fallback for a window that missed one.
const LOOK_EVERY_MS = 10 * 60_000;

/** One waiting device for one app, as a key. */
export const deviceKey = (d) => `device:${d.session}:${d.app}`;
/** One device waiting to come in through castle.dogs.red, as a key. */
export const accessKey = (d) => `access:${d.person}:${d.id}`;

class Door {
  /** What GET /door answered, or null before the first answer. */
  status = $state(null);
  error = $state('');
  busy = $state('');
  /** Request ids the Owner put aside for now (the prompt hides them until the next one). */
  dismissed = $state([]);
  /**
   * The apps on this box and the devices waiting to open a sensitive one: { apps: [{ id,
   * title, sensitive, granted }], pending: [{ session, app, person, name, device, address,
   * asked }] }. null on a box without apps.
   */
  apps = $state(null);
  /**
   * The devices allowed through castle.dogs.red and the ones waiting: { devices, pending,
   * recent } (box.js doorDevices). null on a box from before them.
   */
  access = $state(null);
  /** Invite URLs created during this session (`id -> url`), so the Owner can copy or scan again while open. */
  madeLinks = $state({});
  #stop = null;

  get on() {
    return !!this.status?.on;
  }

  get pending() {
    return (this.status?.requests || []).filter((r) => r.status === 'pending');
  }

  get prompts() {
    return this.pending.filter((r) => !this.dismissed.includes(r.person));
  }

  /** The box's apps, by id. */
  get registry() {
    return Array.isArray(this.apps?.apps) ? this.apps.apps : [];
  }

  /** Devices waiting for an admin to let them open a sensitive app. */
  get devicesWaiting() {
    return Array.isArray(this.apps?.pending) ? this.apps.pending.filter((d) => d?.session && d?.app) : [];
  }

  get devicePrompts() {
    return this.devicesWaiting.filter((d) => !this.dismissed.includes(deviceKey(d)));
  }

  /** New devices waiting to come in through castle.dogs.red, for this person to allow. */
  get accessWaiting() {
    return Array.isArray(this.access?.pending) ? this.access.pending.filter((d) => d?.id && d?.person) : [];
  }

  get accessPrompts() {
    return this.accessWaiting.filter((d) => !this.dismissed.includes(accessKey(d)));
  }

  appTitle(id) {
    return this.registry.find((a) => a.id === id)?.title || id;
  }

  /** Whether this window can ask: a box adapter that knows the door's calls. */
  get able() {
    return !store.isDemo && typeof store.adapter?.doorStatus === 'function' && !!store.boxUrl;
  }

  async load() {
    if (!this.able) return;
    const adapter = store.adapter;
    // The apps are asked for alongside: a box from before them says 404, which is "none".
    const apps = typeof adapter.doorApps === 'function' ? adapter.doorApps().catch(() => null) : null;
    const access = typeof adapter.doorDevices === 'function' ? adapter.doorDevices().catch(() => null) : null;
    try {
      this.status = await adapter.doorStatus();
      this.error = '';
    } catch (err) {
      this.error = err?.message || 'The public door could not be reached';
    }
    const answered = await apps;
    const devices = await access;
    if (adapter !== store.adapter) return;
    this.apps = answered && typeof answered === 'object' ? answered : null;
    this.access = devices?.on ? devices : null;
  }

  /** The devices alone, for the view that lists them (anyone may ask for their own). */
  async loadAccess() {
    const adapter = store.adapter;
    if (store.isDemo || typeof adapter?.doorDevices !== 'function' || !store.boxUrl) return;
    try {
      const devices = await adapter.doorDevices();
      if (adapter === store.adapter) this.access = devices?.on ? devices : null;
    } catch {
      /* the view says so */
    }
  }

  /** Clears all in-memory door state, including one-time invite URLs and dismissed prompts. */
  reset() {
    this.#stop?.();
    this.#stop = null;
    this.status = null;
    this.apps = null;
    this.access = null;
    this.error = '';
    this.busy = '';
    this.madeLinks = {};
    this.dismissed = [];
  }

  /** Looks now and then every minute while an admin is signed in; stops otherwise. */
  follow(admin) {
    this.#stop?.();
    this.#stop = null;
    if (!admin || !this.able) {
      this.status = null;
      this.apps = null;
      this.madeLinks = {};
      this.dismissed = [];
      // A member's own devices stay for their Settings (loadAccess); nobody's without a box.
      if (!this.able) this.access = null;
      return;
    }
    this.load();
    this.#stop = every('door.requests', () => this.load(), LOOK_EVERY_MS);
  }

  async decide(request, approve, grants = null) {
    this.busy = request.person;
    try {
      const cleaned = approve && grants ? cleanGrants(grants) : null;
      // A new member comes in with the device they asked from, the one shown with the request.
      const answered = await store.adapter.doorDecide(request.person, approve, cleaned, approve ? request.joiningDevice?.id : undefined, request.role === 'owner');
      await this.load();
      // If the Owner edited the preset before approving and the box did not apply it in decide, save it right away.
      if (cleaned && request.role !== 'owner') {
        const updated = (this.status?.requests || []).find((r) => r.person === request.person);
        const localId = answered?.local || updated?.local || request.local;
        if (localId && (!updated?.grants || !sameGrants(updated.grants, cleaned))) {
          await store.adapter.setPersonGrants(localId, cleaned);
          await this.load();
        }
      }
      const owner = request.role === 'owner';
      if (owner) store.toast(approve ? `${request.name || 'That Castle account'} is linked as this castle's Owner` : 'The owner link was refused');
      else store.toast(approve ? `${request.name || 'They'} can come in now` : request.status === 'approved' ? `${request.name || 'They'} can no longer come in` : `Request from ${request.name || 'them'} refused`);
    } catch (err) {
      store.toast(err?.message || 'That did not work');
    } finally {
      this.busy = '';
    }
  }

  dismiss(request) {
    this.dismissed = [...this.dismissed, request.person];
  }

  /** Lets one device open a sensitive app, or refuses it. */
  async decideDevice(device, approve) {
    this.busy = deviceKey(device);
    try {
      await store.adapter.doorAppDecide(device.session, device.app, approve);
      const who = device.name || 'That device';
      store.toast(approve ? `${who} can open ${this.appTitle(device.app)} on that device now` : `${this.appTitle(device.app)} stays closed to that device`);
      await this.load();
    } catch (err) {
      store.toast(err?.message || 'That did not work');
    } finally {
      this.busy = '';
    }
  }

  dismissDevice(device) {
    this.dismissed = [...this.dismissed, deviceKey(device)];
  }

  /** 'allow' or 'deny' a device waiting to come in; 'revoke' one that may. */
  async decideAccess(device, action) {
    this.busy = accessKey(device);
    try {
      await store.adapter.decideDoorDevice(device, action);
      const what = device.device || 'That device';
      store.toast(action === 'allow' ? `${what} can come in now` : action === 'deny' ? `${what} stays out` : `${what} revoked`);
      await this.loadAccess();
    } catch (err) {
      store.toast(err?.message || 'That did not work');
      await this.loadAccess();
    } finally {
      this.busy = '';
    }
  }

  dismissAccess(device) {
    this.dismissed = [...this.dismissed, accessKey(device)];
  }

  /**
   * Makes an invite and answers `{ url, invite }`. The link carries only `?k=<key>` and is
   * kept in memory for this session only (the server keeps only its hash).
   */
  async invite(draftOrExpiresIn, maxUses, label = '', grants = null) {
    const draft =
      draftOrExpiresIn && typeof draftOrExpiresIn === 'object'
        ? draftOrExpiresIn
        : { expiresIn: draftOrExpiresIn, maxUses: maxUses ?? 1, label, grants, onePerson: true };
    const { payload, error } = buildInvitePayload(draft);
    if (error) throw new Error(error);
    this.busy = 'invite';
    try {
      const made = await store.adapter.doorInvite(payload);
      const url = cleanInviteUrl(made?.url) || made?.url || '';
      if (made?.invite?.id && url) {
        this.madeLinks = { ...this.madeLinks, [made.invite.id]: url };
      }
      await this.load();
      return { ...made, url };
    } finally {
      this.busy = '';
    }
  }

  /** Edits an invite's label, expiry, maxUses, onePerson, note or grant preset. */
  async editInvite(id, patch) {
    const { payload, error } = buildInviteEditPayload(id, patch);
    if (error) throw new Error(error);
    this.busy = `edit:${id}`;
    try {
      const updated = await store.adapter.doorInviteEdit(payload);
      await this.load();
      return updated;
    } finally {
      this.busy = '';
    }
  }

  /**
   * A one-use address for the Owner to link this castle to their own Castle account:
   * { code, url, expires_in }. Opened while signed in at castle.dogs.red, it asks this box to
   * confirm, which an admin does here like any join request.
   */
  async link() {
    this.busy = 'link';
    try {
      return await store.adapter.doorLink();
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
