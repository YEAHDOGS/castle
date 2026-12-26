// The network test (Network > Network test): one press measures every leg between this
// device and the box at home, and the box keeps the result (castled/src/netlog.rs), so the
// tests taken on a ship, in a hotel and at home are one history.
//
// A test is one object:
//
//   at, note        when (this device's clock) and what the person typed about where they are
//   device          the app, the browser's words for the device and for the network it is on
//   where           latitude, longitude and accuracy, when the device gives them; else null
//   internet        this device to the internet (Cloudflare's speed-test service): the public
//                   address and where Cloudflare sees it, round trip, down, up
//   link            this device to the box: the route, round trip, down on one connection, down
//                   on four at once, up. The gap between one and four says what splitting a big
//                   download into pieces would win on this line.
//   box             the box to the internet: its own speed test (castled/src/network.rs)
//   usedBytes       how much data the test itself moved through this device
//
// Each leg stands alone: one that fails is kept as { error } and the others still run, since
// "the internet works here and the box cannot be reached" is the measurement that matters most.
// A test the box cannot take (unreachable, or an older box without the log) waits on this
// device and is sent with the next one.

const CLOUDFLARE = 'https://speed.cloudflare.com';
const ENOUGH_MS = 1500; // a transfer shorter than this says little: grow it and go again
const GROW = 4;
const PINGS = 8;
const STREAMS = 4;
const KB = 1024;
const MB = 1024 * KB;
const INTERNET_DOWN = { first: 256 * KB, most: 64 * MB };
const INTERNET_UP = { first: 128 * KB, most: 32 * MB };
const LINK_DOWN = { first: 512 * KB, most: 128 * MB };
const LINK_UP = { first: 256 * KB, most: 64 * MB };
const RANDOM_BLOCK = 65536; // the most crypto.getRandomValues fills in one go
const WHERE_WAIT_MS = 8000;
const LEG_WAIT_MS = 120_000;
const NOTE_MAX = 200;
const UNSENT_KEY = 'castle-network-tests-unsent';
const UNSENT_MAX = 100;
const REFUSED = new Set([400, 413]); // not a test, or too large
const BITS = 8;
const MEGA = 1_000_000;
const BYTE_STREAM = { 'Content-Type': 'application/octet-stream' };
// Cloudflare takes this type without a preflight question, which would be timed as upload.
const PLAIN_BODY = { 'Content-Type': 'text/plain;charset=UTF-8' };

export const VERSION = 1;
export const STEP_WORDS = {
  where: 'FINDING WHERE THIS IS',
  internet: 'THIS DEVICE TO THE INTERNET',
  link: 'THIS DEVICE TO THE BOX',
  box: 'THE BOX TO THE INTERNET',
  save: 'KEEPING IT ON THE BOX',
};

/** Round trips in the order they were taken: the middle one, the extremes, and how much one differs from the next. */
export function spread(times) {
  if (!times.length) return { pingMs: 0, minMs: 0, maxMs: 0, jitterMs: 0 };
  const sorted = [...times].sort((a, b) => a - b);
  const steps = times.slice(1).map((ms, i) => Math.abs(ms - times[i]));
  return {
    pingMs: sorted[Math.floor(sorted.length / 2)],
    minMs: sorted[0],
    maxMs: sorted[sorted.length - 1],
    jitterMs: steps.length ? steps.reduce((sum, ms) => sum + ms, 0) / steps.length : 0,
  };
}

/**
 * Moves more and more with `move(bytes)` (resolves to the bytes that arrived) until one go
 * takes long enough to mean something, or `most` is reached.
 * @returns {Promise<{ bps: number, bytes: number, ms: number, used: number }>} the last go, and all the bytes moved
 */
export async function grow(move, { first, most }, now = () => performance.now()) {
  let used = 0;
  let last = { bps: 0, bytes: 0, ms: 0 };
  for (let bytes = first; bytes <= most; bytes *= GROW) {
    const start = now();
    const got = await move(bytes);
    const ms = Math.max(now() - start, 1);
    used += got;
    last = { bps: (got / ms) * 1000, bytes: got, ms };
    if (ms >= ENOUGH_MS) break;
  }
  return { ...last, used };
}

/** Filler nothing on the way can squeeze smaller. */
function filler(bytes) {
  const body = new Uint8Array(bytes);
  for (let i = 0; i < bytes; i += RANDOM_BLOCK) crypto.getRandomValues(body.subarray(i, Math.min(bytes, i + RANDOM_BLOCK)));
  return body;
}

async function pings(hello, now = () => performance.now()) {
  await hello(); // the first also pays for the connection: sent, not counted
  const times = [];
  for (let i = 0; i < PINGS; i++) {
    const start = now();
    await hello();
    times.push(now() - start);
  }
  return spread(times);
}

/** What the device says of itself and of the network it is on. Browsers say little; all of it is kept. */
export function deviceDetails(nav = navigator, app = '') {
  const net = nav.connection || {};
  return {
    app,
    agent: nav.userAgent || '',
    platform: nav.userAgentData?.platform || nav.platform || '',
    language: nav.language || '',
    timezone: Intl.DateTimeFormat().resolvedOptions().timeZone || '',
    online: nav.onLine !== false,
    network: { type: net.type || '', effectiveType: net.effectiveType || '', downlinkMbps: net.downlink ?? null, rttMs: net.rtt ?? null, saveData: !!net.saveData },
  };
}

/** Where the device says it is, or null when it will not say (no permission, no fix in time). */
export function whereabouts(geo = globalThis.navigator?.geolocation) {
  if (!geo?.getCurrentPosition) return Promise.resolve(null);
  return new Promise((resolve) => {
    geo.getCurrentPosition(
      ({ coords }) => resolve({ latitude: coords.latitude, longitude: coords.longitude, accuracyM: Math.round(coords.accuracy) }),
      () => resolve(null),
      { enableHighAccuracy: false, timeout: WHERE_WAIT_MS, maximumAge: 60_000 },
    );
  });
}

/** Cloudflare's "key=value" lines about who is asking: the public address, its country and the nearest Cloudflare site. */
export function readTrace(text) {
  const said = Object.fromEntries(text.split('\n').filter((line) => line.includes('=')).map((line) => [line.slice(0, line.indexOf('=')), line.slice(line.indexOf('=') + 1).trim()]));
  return { address: said.ip || '', country: said.loc || '', site: said.colo || '', protocol: said.http || '' };
}

/** This device to the internet. Cloudflare sees this device's public address, as any site it opens does. */
export async function internetLeg(send = fetch) {
  const ask = async (path, init = {}) => {
    const res = await send(`${CLOUDFLARE}${path}`, { cache: 'no-store', signal: AbortSignal.timeout(LEG_WAIT_MS), ...init });
    if (!res.ok) throw new Error(`the speed-test service answered ${res.status}`);
    return res;
  };
  const seen = readTrace(await (await ask('/cdn-cgi/trace')).text());
  const trip = await pings(async () => (await ask('/__down?bytes=0')).arrayBuffer());
  const down = await grow(async (bytes) => (await (await ask(`/__down?bytes=${bytes}`)).arrayBuffer()).byteLength, INTERNET_DOWN);
  const up = await grow(async (bytes) => {
    await ask('/__up', { method: 'POST', body: filler(bytes), headers: PLAIN_BODY });
    return bytes;
  }, INTERNET_UP);
  return { ...seen, ...trip, downBps: down.bps, upBps: up.bps, usedBytes: down.used + up.used };
}

/** This device to the box, by the box's own filler (castled, /link/down and /link/up). */
export async function linkLeg(box) {
  const pull = async (bytes) => (await (await box.call(`/link/down?bytes=${bytes}`, { within: LEG_WAIT_MS })).arrayBuffer()).byteLength;
  const trip = await pings(() => box.call('/hello', { within: LEG_WAIT_MS }));
  const down = await grow(pull, LINK_DOWN);
  // The same amount again, as several connections at once.
  const each = Math.max(Math.floor(down.bytes / STREAMS), KB);
  const start = performance.now();
  const together = (await Promise.all(Array.from({ length: STREAMS }, () => pull(each)))).reduce((sum, got) => sum + got, 0);
  const manyBps = (together / Math.max(performance.now() - start, 1)) * 1000;
  const up = await grow(async (bytes) => {
    await box.call('/link/up', { method: 'POST', body: filler(bytes), headers: BYTE_STREAM, within: LEG_WAIT_MS });
    return bytes;
  }, LINK_UP);
  return { ...trip, downBps: down.bps, downManyBps: manyBps, streams: STREAMS, upBps: up.bps, usedBytes: down.used + together + up.used };
}

/** A leg that fails is kept as why, so the rest of the test still stands. */
const leg = (run) => run().catch((err) => ({ error: String(err?.message || err).slice(0, NOTE_MAX) }));

/**
 * The whole test, in order, so no leg skews another. `onStep` hears each of STEP_WORDS' keys but
 * 'save' as it starts. `route` is how this device reaches the box ("Through Tailscale"), `app`
 * what this app is ("Castle app on Android").
 */
export async function measure(box, { note = '', route = '', app = '', onStep = () => {} } = {}) {
  const test = { v: VERSION, at: Date.now(), note: note.trim().slice(0, NOTE_MAX), device: deviceDetails(navigator, app) };
  onStep('where');
  test.where = await whereabouts();
  onStep('internet');
  test.internet = await leg(() => internetLeg());
  onStep('link');
  test.link = { route, ...(await leg(() => linkLeg(box))) };
  onStep('box');
  test.box = await leg(() => box.networkSpeedTest());
  test.usedBytes = (test.internet.usedBytes || 0) + (test.link.usedBytes || 0);
  test.tookMs = Date.now() - test.at;
  return test;
}

function unsent(storage) {
  try {
    const kept = JSON.parse(storage.getItem(UNSENT_KEY));
    return Array.isArray(kept) ? kept : [];
  } catch {
    return [];
  }
}

/**
 * Sends `test` (and any waiting from before, oldest first) to the box. What the box does not
 * take stays on this device for next time. Call with no test to send only what waits.
 * @returns {Promise<{ kept: boolean, waiting: number }>} whether `test` is on the box now
 */
export async function keep(box, test = null, storage = localStorage) {
  const queue = test ? [...unsent(storage), test] : unsent(storage);
  let sent = 0;
  let kept = false;
  for (const next of queue) {
    try {
      await box.saveNetworkTest(next);
      kept = next === test;
    } catch (err) {
      // Not reachable, or a box from before it kept tests: this one and the rest wait.
      // One the box read and will never take is let go: it would hold up every test after it.
      if (!REFUSED.has(err?.status)) break;
    }
    sent += 1;
  }
  const left = queue.slice(sent).slice(-UNSENT_MAX);
  try {
    if (left.length) storage.setItem(UNSENT_KEY, JSON.stringify(left));
    else storage.removeItem(UNSENT_KEY);
  } catch {
    /* storage blocked: what was not sent is lost with the page */
  }
  return { kept, waiting: left.length };
}

/** Bytes per second as megabits per second, the unit providers sell in. Blank for a leg that failed. */
export function mbps(bytesPerSecond) {
  if (!Number.isFinite(bytesPerSecond)) return '—';
  const value = (bytesPerSecond * BITS) / MEGA;
  return value >= 100 ? value.toFixed(0) : value >= 10 ? value.toFixed(1) : value.toFixed(2);
}

/** Milliseconds for a card or a table. Blank for a leg that failed. */
export const millis = (ms) => (Number.isFinite(ms) ? ms.toFixed(ms < 10 ? 1 : 0) : '—');

/** Where a test was taken, in the best words it has: the person's note, else what Cloudflare saw. */
export function placeOf(test) {
  if (test?.note) return test.note;
  const seen = [test?.internet?.site, test?.internet?.country].filter(Boolean).join(' · ');
  if (seen) return seen;
  return test?.where ? `${test.where.latitude.toFixed(2)}, ${test.where.longitude.toFixed(2)}` : '';
}

/** How a kept test reached the box: Tailscale's own word when the box asked it (entry.path), else the route the device used. */
export function pathOf(entry) {
  const path = entry?.path;
  const route = entry?.test?.link?.route || '';
  if (!path?.kind) return route;
  if (path.kind === 'direct') return 'Tailscale · direct';
  return `Tailscale · ${path.kind === 'peer-relay' ? 'peer relay' : `relay ${path.relay || ''}`.trim()}`;
}
