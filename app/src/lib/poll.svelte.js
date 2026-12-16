// every(): the one timer for asking the box something again and again. Anything that calls
// the box on a timer goes through it, never through setInterval; it returns the function that
// stops it. Settings > Live updates lists every one of them (polls.list) with a switch, how
// often it asks, and when it last did, plus one switch for all of them.
//
// Why it exists (2026-12-14): the desktop app sat open all night asking castle.dogs.red for the
// box's vitals every 2 s and every section's state every 15 s. Through the public door each call
// runs a Cloudflare Pages Function and the edge Worker, two of the account's 100,000 free daily
// requests, and that one window used them all up: castle.dogs.red stopped answering for every
// device until midnight UTC. So:
// - nothing is asked while this window is hidden or minimized (unless `hidden` allows it),
// - through castle.dogs.red every timer is at least CLOUD_FACTOR times slower and never faster
//   than CLOUD_FLOOR_MS,
// - with nobody touching the device for IDLE_AFTER_MS, everything is IDLE_FACTOR times slower,
// - a timer switched off in Settings does not ask at all,
// and a window that comes back into view asks at once instead of waiting out its timer.
// Polling is the stopgap: what the box can say by itself belongs on its push stream (/alerts).

import { untrack } from 'svelte';
import { store } from './store.svelte.js';

const KEY = 'castle.polls';
const CLOUD_FACTOR = 5;
const CLOUD_FLOOR_MS = 15_000;
const IDLE_AFTER_MS = 5 * 60_000;
const IDLE_FACTOR = 4;
/** How often the gate itself looks; a timer never runs more often than this. */
const GATE_MS = 1000;
/** The slowest and fastest a person may set a timer to, in Settings. */
export const SLOWEST_MS = 60 * 60_000;
export const FASTEST_MS = 2000;

let lastTouch = Date.now();
const waking = new Set();

function readSaved() {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) || '{}') || {};
    return { off: !!saved.off, items: saved.items && typeof saved.items === 'object' ? saved.items : {} };
  } catch {
    return { off: false, items: {} };
  }
}

class Polls {
  /** One switch for every timer: off, nothing repeats. */
  off = $state(false);
  /** name -> { off, ms }: what the person changed in Settings. */
  items = $state({});
  /** name -> { ms, running, last }: every timer this window has started. */
  known = $state({});

  constructor() {
    const saved = readSaved();
    this.off = saved.off;
    this.items = saved.items;
  }

  /** Every timer, running or not: [{ name, label, ms, when, running, last }]. */
  get list() {
    const names = new Set([...Object.keys(CATALOG), ...Object.keys(this.known)]);
    return [...names].map((name) => ({ name, label: name, ms: 0, when: 'while ', running: 0, last: 0, ...CATALOG[name], ...this.known[name] }));
  }

  save() {
    try {
      localStorage.setItem(KEY, JSON.stringify({ off: this.off, items: this.items }));
    } catch {
      /* storage off: the change lasts until the window closes */
    }
  }

  setAll(on) {
    this.off = !on;
    this.save();
  }

  setOne(name, on) {
    this.items = { ...this.items, [name]: { ...this.items[name], off: !on } };
    this.save();
  }

  /** A person's own rate for one timer, or null for its own. */
  setMs(name, ms) {
    const item = { ...this.items[name] };
    if (ms) item.ms = Math.min(SLOWEST_MS, Math.max(FASTEST_MS, Math.round(ms)));
    else delete item.ms;
    this.items = { ...this.items, [name]: item };
    this.save();
  }

  isOn(name) {
    return !this.off && !this.items[name]?.off;
  }

  /** The rate a timer asks at before pacing: the person's own, or the one it was made with. */
  msOf(name, ms) {
    return this.items[name]?.ms || ms;
  }
}

/**
 * Every timer in Castle, for Settings > Live updates: what it asks, how often by default, and
 * whether it runs only while its screen is open or all the time the app is. A timer missing
 * here still runs; Settings lists it by its id.
 */
export const CATALOG = {
  'home.vitals': { label: "Home: the box's meters", ms: 2000, when: 'while Home is open' },
  'home.tiles': { label: "Home: each section's tile, and the box's log", ms: 15_000, when: 'while Home is open' },
  'home.check-in': { label: 'Home: whether the box answers (members)', ms: 15_000, when: 'while Home is open' },
  'specs.vitals': { label: "Specs: the box's meters", ms: 2000, when: 'while Specs is open' },
  'outage.link': { label: 'Outage page: which link is broken', ms: 60_000, when: 'while the box is out of reach' },
  'monitor.activity': { label: "Monitor window: the box's activity", ms: 2000, when: 'while the monitor window is open' },
  'monitor.writers': { label: 'Monitor window: what writes to disk', ms: 10_000, when: 'while the monitor window is open' },
  'specs.activity': { label: "Specs: the box's activity", ms: 2000, when: 'while Specs > Activity is open' },
  'specs.writers': { label: 'Specs: what writes to disk', ms: 5000, when: 'while Specs > Activity is open' },
  'transfers.jobs': { label: 'Transfers: copies and conversions', ms: 2000, when: 'while Transfers is open' },
  'transfers.history': { label: 'Transfers: history', ms: 2500, when: 'while the history is open' },
  'stable.deployment': { label: 'Automation Stable: a deployment run', ms: 1000, when: 'while a deployment run is open' },
  'connect.boxes': { label: 'Connect: whether saved boxes answer', ms: 15_000, when: 'while the connect panel is open' },
  'door.requests': { label: 'Door: join requests (backup; they arrive on the push stream)', ms: 10 * 60_000, when: 'always, for an admin' },
  'stable.waiting': { label: 'Automation Stable: runs waiting for you (backup; they arrive on the push stream)', ms: 5 * 60_000, when: 'always, for an admin' },
  'stable.machines': { label: 'Automation Stable: machines and their logs', ms: 2000, when: 'while the Stable is open' },
  'stable.phones': { label: 'Automation Stable: docked phones', ms: 5000, when: 'while docked phones are open' },
  'stable.phone-tasks': { label: "Automation Stable: a phone's tasks", ms: 5000, when: 'while a phone is open' },
  'arcade.steam': { label: 'Arcade: Steam download cache', ms: 4000, when: 'while the Steam cache is open' },
  'links.mullvad': { label: 'Links: Mullvad state', ms: 5000, when: 'while Mullvad is open' },
  'links.torrents': { label: 'Links: torrents', ms: 2000, when: 'while Torrents is open' },
  'network.traffic': { label: 'Network: traffic', ms: 2000, when: 'while Network is open' },
  'network.sites': { label: 'Network: sites', ms: 15_000, when: 'while Sites is open' },
  'ai.status': { label: 'AI: whether it runs', ms: 5000, when: 'while AI is open' },
  'comms.import': { label: 'Comms: an import in progress', ms: 2000, when: 'while an import runs' },
  'theater.scan': { label: 'Theater: a library scan in progress', ms: 2500, when: 'while a scan runs' },
  'storage.drives': { label: 'Storage: drives', ms: 4000, when: 'while Storage is open' },
  'storage.locked': { label: 'Storage: whether Locked has shut itself', ms: 15_000, when: 'while Locked is open' },
  'security.checks': { label: 'Security: checks', ms: 10_000, when: 'while Security is open' },
  'security.global': { label: 'Security: global log', ms: 15_000, when: 'while the global log is open' },
  'security.access': { label: 'Security: access log', ms: 15_000, when: 'while the access log is open' },
  'security.access-summary': { label: 'Security: access log summary', ms: 15_000, when: 'while the access log is open' },
  'security.machines': { label: 'Security: machines', ms: 30_000, when: 'while Machines is open' },
  'security.machine-events': { label: 'Security: machine events', ms: 30_000, when: 'while Machines is open' },
  'security.presence': { label: 'Security: who is here', ms: 700, when: 'while Presence is open' },
  'settings.addons': { label: 'Settings: add-ons', ms: 4000, when: 'while Add-ons is open' },
};

export const polls = new Polls();

if (typeof document !== 'undefined') {
  const touched = () => (lastTouch = Date.now());
  for (const kind of ['pointerdown', 'keydown', 'wheel', 'touchstart', 'pointermove']) {
    document.addEventListener(kind, touched, { passive: true, capture: true });
  }
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState !== 'visible') return;
    lastTouch = Date.now();
    for (const wake of waking) wake();
  });
}

/** True when the connected box is reached through the public door at castle.dogs.red. */
export function throughCloud(url = store.boxUrl) {
  try {
    const host = new URL(url).hostname;
    return host === 'dogs.red' || host.endsWith('.dogs.red');
  } catch {
    return false;
  }
}

const isHidden = () => typeof document !== 'undefined' && document.visibilityState === 'hidden';

/** The wait between two runs of a timer asked for every `ms`, as things are right now. */
export function pace(ms, { cloud = throughCloud(), idle = Date.now() - lastTouch > IDLE_AFTER_MS } = {}) {
  let wait = ms;
  if (cloud) wait = Math.max(wait * CLOUD_FACTOR, CLOUD_FLOOR_MS);
  if (idle) wait *= IDLE_FACTOR;
  return wait;
}

/**
 * Runs `fn` about every `ms` (a number, or a function giving it now), paced as above. `name` is its id in CATALOG. `hidden`: how often
 * it may still run while the window is hidden (0, the default: never), for the few things that
 * must. Returns the function that stops it.
 */
export function every(name, fn, ms, { hidden = 0 } = {}) {
  let last = Date.now();
  let running = false;
  // every() is called inside components' effects: the registry is read and written untracked,
  // or the effect would depend on what it writes and run again without end (each run asking
  // the box once more).
  untrack(() => {
    const entry = polls.known[name] || { running: 0, last: 0 };
    polls.known[name] = { ...entry, ms: typeof ms === 'function' ? ms() : ms, running: entry.running + 1 };
  });
  const run = async () => {
    if (running || !untrack(() => polls.isOn(name))) return;
    running = true;
    last = Date.now();
    untrack(() => {
      if (polls.known[name]) polls.known[name].last = last;
    });
    try {
      await fn();
    } catch {
      /* the caller's own handling shows problems; a throw must not stop the timer */
    } finally {
      running = false;
    }
  };
  const wake = () => Date.now() - last >= GATE_MS && run();
  waking.add(wake);
  const id = setInterval(() => {
    const since = Date.now() - last;
    const own = untrack(() => polls.msOf(name, typeof ms === 'function' ? ms() : ms));
    if (isHidden()) {
      if (hidden && since >= pace(Math.max(own, hidden))) run();
      return;
    }
    if (since >= pace(own) - GATE_MS / 2) run();
  }, GATE_MS);
  return () => {
    clearInterval(id);
    waking.delete(wake);
    untrack(() => {
      const known = polls.known[name];
      if (known) known.running = Math.max(0, known.running - 1);
    });
  };
}
