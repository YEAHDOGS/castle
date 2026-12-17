// "Use this as a Castle" (notes/self-host.md): the setup wizard's choices, as plain functions
// (host-setup.test.js), and its calls to the box on this computer.
//
// The box is the bundled castled the desktop app runs (localBox). It keeps the choices in
// setup.json and enforces them itself (castled setup.rs); this file only proposes and shows them.

import { castleNameProblem, formatCastleName } from './cloud.js';

/** The one line under each place of the Storage step. */
export const PLACE_WORDS = {
  main: 'Everyone’s Documents, Games, Music, Pictures, Shared, and Castle’s own state.',
  extra: 'Room for big things: films, games, backups.',
};

/** Whether a drive is the one the system runs from. */
export function isSystemDrive(drive) {
  const path = String(drive?.path || '');
  return path === '/' || /^c:\\?$/i.test(path);
}

/** Drives that can hold a castle: not CDs, not read-only, with a size. */
export function usableDrives(drives) {
  return (drives || []).filter((d) => d && !d.readOnly && d.kind !== 'optical' && d.kind !== 'network' && Number(d.total) > 0);
}

/**
 * The drive the wizard offers first: the biggest by free space that is not the system's own
 * and not a USB stick, else the system drive (then the vault stays in the home folder).
 */
export function recommendDrive(drives) {
  const usable = usableDrives(drives);
  const fixed = usable.filter((d) => !isSystemDrive(d) && !d.removable);
  const pick = (list) => [...list].sort((a, b) => Number(b.free) - Number(a.free))[0] || null;
  return pick(fixed) || usable.find(isSystemDrive) || pick(usable);
}

/** The folder on a drive where Castle keeps a castle: `D:\Castle`, `/mnt/big/Castle`. */
export function castleFolderOn(drive, separator = '/') {
  const top = String(drive?.path || '');
  if (!top) return '';
  return top.endsWith(separator) ? `${top}Castle` : `${top}${separator}Castle`;
}

/** The setup to start the wizard from: what the box says, with the Theater folders kept to the chosen places. */
export function startingSetup(answer) {
  const base = answer?.saved ? answer.setup : answer?.recommended || answer?.setup || {};
  return {
    places: Array.isArray(base.places) ? base.places.map((p) => ({ name: p.name, path: p.path, default: !!p.default })) : [],
    computer: !!base.computer,
    usb: base.usb === 'off' ? 'off' : 'ask',
    remote: base.remote !== false,
    phones: !!base.phones,
    stable: !!base.stable,
    updates: base.updates !== false,
    theater: Array.isArray(base.theater) ? [...base.theater] : [],
  };
}

/** The switches of the Access step, in order: [key, label, one line]. `fixed` cannot change. */
export const ACCESS_ROWS = [
  { key: 'storage', label: 'Chosen storage', line: 'Yes. Where everything above goes.', fixed: true },
  { key: 'computer', label: 'Rest of this computer', line: 'Off keeps everything else closed.' },
  { key: 'usb', label: 'USB drives', line: 'On: when someone opens one. Off: never.' },
  { key: 'remote', label: 'From anywhere', line: 'Through castle.dogs.red.' },
  { key: 'stable', label: 'Automation Stable', line: 'Needs Docker.' },
  { key: 'phones', label: 'Phones over USB', line: 'Phones plugged in to this computer.' },
  { key: 'updates', label: 'Updates', line: 'New versions install themselves.' },
];

/** Whether a switch of the Access step is on. */
export function isOn(setup, key) {
  if (key === 'storage') return true;
  if (key === 'usb') return setup.usb !== 'off';
  return !!setup[key];
}

/** The setup with one switch flipped. */
export function flip(setup, key) {
  if (key === 'storage') return setup;
  if (key === 'usb') return { ...setup, usb: setup.usb === 'off' ? 'ask' : 'off' };
  return { ...setup, [key]: !setup[key] };
}

/** What Castle can reach, in short lines, for the Done screen and Settings. */
export function summary(setup, { vault = '', name = '' } = {}) {
  const lines = [];
  lines.push(`Files: ${[vault, ...setup.places.map((p) => p.path)].filter(Boolean).join(', ')}`);
  lines.push(setup.computer ? 'The rest of this computer: yes' : 'The rest of this computer: no');
  lines.push(setup.usb === 'off' ? 'USB drives: no' : 'USB drives: when opened');
  lines.push(setup.remote ? `From anywhere: castle.dogs.red/${name || '…'}` : 'From anywhere: no');
  if (setup.stable) lines.push('Automation Stable: yes');
  if (setup.phones) lines.push('Phones over USB: yes');
  lines.push(setup.updates ? 'Updates: automatic' : 'Updates: by hand');
  return lines;
}

/** The castle's address name from what was typed: `Sam's Place` → `sams-place`, and why not, if not. */
export function castleName(title) {
  const name = formatCastleName(title);
  return { name, problem: name ? castleNameProblem(name) : 'Name it' };
}

/**
 * The box on this computer, through the desktop app: `get`, `put`, `post` on /api/v1.
 * @param {{ url: string, token: string }} box from localBox()
 */
export function boxApi(box, fetcher = (...a) => globalThis.fetch(...a)) {
  const call = async (method, path, body) => {
    let res;
    try {
      res = await fetcher(`${box.url}/api/v1${path}`, {
        method,
        headers: { Authorization: `Bearer ${box.token}`, ...(body === undefined ? {} : { 'Content-Type': 'application/json' }) },
        body: body === undefined ? undefined : JSON.stringify(body),
        cache: 'no-store',
      });
    } catch {
      throw new Error('The box on this computer is not answering.');
    }
    let answer = null;
    try {
      answer = await res.json();
    } catch {
      /* no body */
    }
    if (!res.ok) throw new Error(answer?.error || `The box said ${res.status}.`);
    return answer;
  };
  return {
    get: (path) => call('GET', path),
    put: (path, body) => call('PUT', path, body),
    post: (path, body) => call('POST', path, body ?? {}),
  };
}

/** Waits until `check` answers true, asking every `every` ms, for at most `within` ms. */
export async function waitFor(check, { every = 1500, within = 90_000, sleep = (ms) => new Promise((r) => setTimeout(r, ms)), now = () => Date.now() } = {}) {
  const until = now() + within;
  while (now() < until) {
    try {
      if (await check()) return true;
    } catch {
      /* not yet */
    }
    await sleep(every);
  }
  return false;
}

/** Tailscale's apps, for the devices that use the backup way in. */
export const TAILSCALE_APPS = [
  { label: 'IPHONE', url: 'https://apps.apple.com/app/tailscale/id1470499037' },
  { label: 'ANDROID', url: 'https://play.google.com/store/apps/details?id=com.tailscale.ipn' },
  { label: 'COMPUTER', url: 'https://tailscale.com/download' },
];

/**
 * The Health line of a computer that hosts a castle, as short parts: { ok, text, fix? }.
 * `health` from the app (host_health), `pair` from /door/pair, `updates` from /updates; any may be
 * missing. `fix` names what a button can do about it: service, awake, wayin.
 */
export function healthParts({ health, pair, updates } = {}) {
  const parts = [];
  const service = health?.service;
  if (service === 'running') parts.push({ ok: true, text: 'Runs 24/7' });
  else if (service === 'starting') parts.push({ ok: false, text: 'Starting' });
  else if (service === 'stopped') parts.push({ ok: false, text: 'Stopped', fix: 'service' });
  else if (service === 'missing') parts.push({ ok: false, text: 'Runs only while signed in', fix: 'service' });
  if (health?.awake === true) parts.push({ ok: true, text: 'Never sleeps' });
  else if (health?.awake === false) parts.push({ ok: false, text: 'May sleep', fix: 'awake' });
  if (pair?.state === 'paired') {
    if (pair.restart) {
      parts.push({ ok: false, text: 'Restarting public door' });
    } else if (pair.listener === 'failed') {
      parts.push({ ok: false, text: 'Public door could not start' });
    } else if (pair.listener === 'starting') {
      parts.push({ ok: false, text: 'Starting public door' });
    } else if (pair.uplink) {
      // Older boxes do not send `listener`: treat omitted `listener` as ready when `online` is not false.
      const ready = (pair.listener === undefined || pair.listener === 'listening') && pair.online !== false;
      parts.push(ready ? { ok: true, text: 'Online' } : { ok: false, text: 'castle.dogs.red can’t reach it' });
    }
  }
  const way = health?.wayIn;
  if (way) {
    if (way.on && way.serving) parts.push({ ok: true, text: 'Backup way in' });
    else parts.push({ ok: false, text: 'No backup way in', fix: 'wayin' });
  }
  if (updates) {
    if (updates.ready) parts.push({ ok: true, text: `Update ready: ${updates.ready.tag}` });
    else if (!updates.key) parts.push({ ok: false, text: 'Updates by hand' });
    else if (!updates.auto) parts.push({ ok: true, text: 'Updates off' });
  }
  return parts;
}

/** Whether host startup is still settling and Health should keep refreshing. */
export function healthSettling({ health, pair } = {}) {
  if (health?.service === 'starting') return true;
  if (pair?.state === 'paired') {
    if (pair.restart || pair.listener === 'starting') return true;
    if (pair.uplink && pair.listener !== 'failed' && pair.online === false) return true;
  }
  if (!pair && (health?.service === 'running' || health?.service === 'starting')) return true;
  return false;
}

/** What the backup way in step says the person should do next: install, signin, wait, serve, done. */
export function wayInStep(way) {
  if (!way?.installed) return 'install';
  if (way.busy || way.open) return 'wait';
  if (!way.on) return 'signin';
  if (!way.serving) return 'serve';
  return 'done';
}
