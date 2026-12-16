// Outage memory: the last time this device heard from its box, and what the box was doing then.
//
// Home writes it while the box answers (the vitals every few seconds, the global log now and
// then), and the alert stream adds anything the box says as it goes (a shutdown, a restart).
// When the box stops answering, Home reads it back: how long the box has been off, counting up,
// and its last words. A box that is down cannot be asked anything, so all of this has to be
// kept beforehand, on the device.

const KEY = 'castle.outage';
/** The newest entries of the box's global log kept for the outage page. */
const KEEP_ENTRIES = 20;
/** Vitals arrive every two seconds; the record is written at most this often. */
const SAVE_EVERY_MS = 10_000;
/** Address labels that never name a box. */
const NOT_NAMES = ['www', 'localhost', 'ts', 'net', 'tail'];
/** Last words count as the reason only if the box said them this close to going quiet. */
const SAID_WITHIN_MS = 5 * 60_000;
const SECOND_MS = 1000;
/** Global log entries that mean the box lost its own network (castled/src/global.rs). */
const NETWORK_GONE = ['network.lost', 'network.reconnect', 'network.bounce'];

let savedAt = 0;

/** Every box this device remembers, by address: { [url]: Record }. */
function readAll() {
  try {
    return JSON.parse(localStorage.getItem(KEY) || '{}') || {};
  } catch {
    return {};
  }
}

function writeAll(all) {
  try {
    localStorage.setItem(KEY, JSON.stringify(all));
  } catch {
    /* storage full or off: the outage page shows less */
  }
}

/** Clears all cached outage memory from this device (e.g. on sign-out or account switch). */
export function clearOutageCache() {
  savedAt = 0;
  try {
    localStorage.removeItem(KEY);
  } catch {
    /* storage unavailable */
  }
}

/** Strips admin-only diagnostics (logs, Tailscale spare, host vitals) for non-admin readers. */
function publicRecord(record) {
  if (!record) return null;
  return {
    url: record.url,
    name: record.name || boxName(record.url, ''),
    host: '',
    at: record.at || 0,
    upSince: 0,
    cpu: 0,
    memory: 0,
    boot: '',
    entries: [],
    ...(record.unknown ? { unknown: true } : {}),
  };
}

/**
 * What this device last knew of the box at `url`, or null.
 * Admin-only fields (`entries`, `spare`, `cpu`, `memory`, `host`) are returned only when `admin` is true.
 * @returns {{ url: string, name: string, host: string, at: number, upSince: number, cpu: number, memory: number, boot: string, entries: { at: number, action: string, detail: string }[] } | null}
 */
export function lastContact(url, { admin = false } = {}) {
  if (!url) return null;
  const found = readAll()[url] || null;
  if (!found) return null;
  return admin ? found : publicRecord(found);
}

function update(url, change) {
  if (!url) return;
  const all = readAll();
  all[url] = { url, name: boxName(url, ''), host: '', at: 0, upSince: 0, cpu: 0, memory: 0, boot: '', entries: [], ...all[url], ...change };
  writeAll(all);
}

/**
 * A box this device has never heard from (a new install, or storage cleared) that does not
 * answer: the outage page still shows, counting from `since`, the first unanswered try here.
 */
export function noContact(url, since) {
  return { url, name: boxName(url, ''), host: '', at: since, upSince: 0, cpu: 0, memory: 0, boot: '', entries: [], unknown: true };
}

/**
 * The box's latest time off, from its global log (newest first): the newest start and the stop
 * before it (a clean shutdown, or its last record before a power cut or freeze). Null if the log
 * holds no such pair.
 * @returns {{ from: number, to: number, ms: number, clean: boolean } | null}
 */
export function lastDown(entries) {
  const list = entries || [];
  const i = list.findIndex((e) => e.action === 'box.started');
  if (i < 0) return null;
  const ended = list.slice(i + 1).find((e) => e.action === 'box.power-lost' || e.action === 'box.shutdown');
  if (!ended || ended.at >= list[i].at) return null;
  return { from: ended.at, to: list[i].at, ms: list[i].at - ended.at, clean: ended.action === 'box.shutdown' };
}

/** A length of time in words for a label: "1 d 20 h", "3 h 07 min", "42 s". */
export function spanWords(ms) {
  const s = Math.max(0, Math.floor(ms / SECOND_MS));
  const d = Math.floor(s / 86400), h = Math.floor((s % 86400) / 3600), m = Math.floor((s % 3600) / 60);
  if (d) return `${d} d ${h} h`;
  if (h) return `${h} h ${String(m).padStart(2, '0')} min`;
  if (m) return `${m} min`;
  return `${s} s`;
}

/** The box answered with its vitals. Kept every SAVE_EVERY_MS, or at once when `now` is set. Admin-only. */
export function heardVitals(url, vitals, now = false, admin = true) {
  if (!admin) {
    heardFrom(url);
    return;
  }
  const at = Date.now();
  if (!now && at - savedAt < SAVE_EVERY_MS) return;
  savedAt = at;
  const uptime = vitals.uptimeMillis ?? vitals.uptimeSeconds * SECOND_MS;
  const memory = vitals.memoryTotal > 0 ? (vitals.memoryUsed / vitals.memoryTotal) * 100 : 0;
  update(url, { at, host: vitals.host || '', name: boxName(url, vitals.host), upSince: at - uptime, cpu: vitals.cpuPercent || 0, memory });
}

/** The box answered something else: only the time is kept (a member's Home has no vitals). */
export function heardFrom(url) {
  const at = Date.now();
  if (at - savedAt < SAVE_EVERY_MS) return;
  savedAt = at;
  if (!url) return;
  const all = readAll();
  all[url] = { url, name: boxName(url, ''), host: '', at, upSince: 0, cpu: 0, memory: 0, boot: '', entries: [] };
  writeAll(all);
}

/**
 * Another way to the box than its saved address, for the outage page: its Tailscale address,
 * from what the box reports about itself (GET /box, links.tailscale). Kept only while
 * Tailscale runs there, and only when it differs from the address in use. Admin-only.
 */
export function heardSpare(url, tailscale, admin = true) {
  if (!admin) return;
  const name = String(tailscale?.name || '').replace(/\.$/, '');
  if (!url || !name || tailscale?.state !== 'Running') return;
  const spare = `https://${name}`;
  if (spare !== url) update(url, { spare });
}

/** The newest entries of the box's global log, newest first. Admin-only. */
export function heardLog(url, entries, boot = '', admin = true) {
  if (!admin) return;
  const kept = (entries || []).slice(0, KEEP_ENTRIES).map(({ at, action, detail }) => ({ at, action, detail }));
  update(url, { entries: kept, ...(boot ? { boot } : {}) });
}

/** One entry the box sent as it happened (the alert stream): added to the front. Admin-only. */
export function heardEntry(url, entry, admin = true) {
  if (!admin || !entry?.action) return;
  const had = lastContact(url, { admin: true })?.entries || [];
  const { at, action, detail } = entry;
  update(url, { at: Date.now(), entries: [{ at, action, detail }, ...had].slice(0, KEEP_ENTRIES) });
}

/**
 * A box's name from its address, "castle.dogs.red" -> "Castle dogs"; its host name where the
 * address is a number or this machine.
 */
export function boxName(url, host) {
  let hostname = '';
  try {
    hostname = new URL(url).hostname;
  } catch {
    /* not an address */
  }
  const labels = hostname.split('.').filter((l) => l && !NOT_NAMES.includes(l) && !/^\d+$/.test(l));
  const words = labels.length > 1 ? labels.slice(0, -1) : labels;
  const name = words.join(' ') || host || 'Castle';
  return name.charAt(0).toUpperCase() + name.slice(1);
}

/**
 * Why the box went quiet, as far as this device can tell: its last words if it said any.
 * @returns {{ said: boolean, text: string }}
 */
export function whyDown(record, deviceOnline) {
  if (!deviceOnline) return { said: false, text: 'This device is offline. The box may be fine: connect this device to a network first.' };
  const last = record?.entries?.[0];
  const recent = last && record.at - last.at < SAID_WITHIN_MS;
  if (recent && last.action === 'box.shutdown') return { said: true, text: `It said it was going: ${last.detail}` };
  if (recent && last.action === 'castle.stopping') return { said: true, text: 'Castle said it was restarting, with the box staying on. It has not come back since.' };
  if (recent && NETWORK_GONE.includes(last.action)) return { said: true, text: `Its last words were about its network: ${last.detail} The box may still be on with no way to reach it. Check its cable and router.` };
  return {
    said: false,
    text: 'It went quiet without saying goodbye: the power was cut, it froze, or the network between it and this device dropped. When it answers again, it reads its own journal and says which (Security > Global log).',
  };
}

// ---- Which link is broken ----
//
// A box reached through castle.dogs.red/<castle> can stop answering for three reasons, and
// each needs something different: this device lost its network, castle.dogs.red is not
// running its code (the free daily Cloudflare limit used up, or Cloudflare down: the box is
// most likely fine), or the site runs but cannot reach the box (off, frozen, no internet).
// alive.txt is a static file (free to read); /api/door/reach is one request to the site.

const CHECK_MS = 8000;

async function answers(url, json = false) {
  try {
    const res = await fetch(url, { cache: 'no-store', signal: AbortSignal.timeout(CHECK_MS) });
    if (!res.ok) return null;
    return json ? await res.json() : true;
  } catch {
    return null;
  }
}

/** The castle a door address names: https://castle.dogs.red/dogs -> { site, castle: 'dogs' }, else null. */
export function doorOf(url) {
  try {
    const u = new URL(url);
    if (!(u.hostname === 'dogs.red' || u.hostname.endsWith('.dogs.red'))) return null;
    const castle = u.pathname.split('/').filter(Boolean)[0] || '';
    return castle ? { site: u.origin, castle } : null;
  } catch {
    return null;
  }
}

/** When Cloudflare's free daily limits start over: the next midnight UTC, as a local time. */
export function nextReset(now = Date.now()) {
  const d = new Date(now);
  return Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate() + 1);
}

/**
 * Which link is broken, for the outage page:
 * 'device' (this device is offline), 'gone' (online, but castle.dogs.red does not answer at
 * all: Cloudflare down, or this network blocks it), 'site' (castle.dogs.red runs no code), 'box' (the
 * site runs but cannot reach the box), 'up' (it answers again), or 'unknown' (not a door
 * address: a tailnet or home address has no one in between to ask).
 */
export async function whichLink(url, online = true, fetcher = answers) {
  if (!online) return 'device';
  const door = doorOf(url);
  if (!door) return 'unknown';
  if (!(await fetcher(`${door.site}/alive.txt`))) return 'gone';
  const reach = await fetcher(`${door.site}/api/door/reach?castle=${encodeURIComponent(door.castle)}`, true);
  if (!reach?.site) return 'site';
  return reach.box ? 'up' : 'box';
}

/** What the outage page says for each answer of whichLink, or null to keep whyDown's words. */
export function linkWords(link, now = Date.now()) {
  const at = new Date(nextReset(now)).toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
  if (link === 'site') return { title: 'castle.dogs.red is off', text: `Back at ${at}. Your box is fine.` };
  if (link === 'box') return { title: 'Your box is not answering', text: 'Off, frozen, or no internet.' };
  if (link === 'gone') return { title: 'castle.dogs.red is unreachable', text: 'Cloudflare or this network.' };
  if (link === 'device') return { title: 'No internet here', text: '' };
  return null;
}
