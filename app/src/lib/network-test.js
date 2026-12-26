// The network test (Network > Network test). Castle has two sides, and the test says which
// one it is measuring:
//
//   a Castle client   the app on the device in your hand (phone, laptop, browser)
//   the Castle host   the computer at home that keeps the data and runs castled
//
// So there are two tests, chosen by a switch, and the host keeps every one of either kind
// (castled/src/netlog.rs), from every client:
//
//   client   CLIENT → HOST: this client's connection to the host. Round trip, down on one
//            connection, down on four at once, up. Beside it, this client's own line to the
//            internet (Cloudflare's speed-test service), which says whether a slow result is
//            the network the client is on or the way to the host.
//   host     HOST → INTERNET: the host's own line, measured by the host (castled/src/network.rs).
//            The client only asks for it; its own connection does not change the result.
//
// A test is one object:
//
//   kind, at, note  which test, when (this client's clock), what the person typed about where
//   device          the app, the browser's words for the device and for the network it is on
//   where           client test: latitude, longitude and accuracy when the device gives them
//   clientInternet  client test: public address and where Cloudflare sees it, round trip, down, up
//   clientHost      client test: the route, round trip, down, down on four at once, up
//   hostInternet    host test: down, up and response time
//   usedBytes       how much data the test moved through this client
//
// Each leg stands alone: one that fails is kept as { error } and the others still run, since
// "the internet works here and the host cannot be reached" is the measurement that matters most.
// A test the host cannot take (unreachable, or an older host without the log) waits on this
// client and is sent with the next one.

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
const BYTES_PER_MEGABIT = MEGA / BITS;
const BYTE_STREAM = { 'Content-Type': 'application/octet-stream' };
// Cloudflare takes this type without a preflight question, which would be timed as upload.
const PLAIN_BODY = { 'Content-Type': 'text/plain;charset=UTF-8' };

export const VERSION = 1;
/** The two tests, in the order of the switch. */
export const KINDS = [
  { id: 'client', label: 'CLIENT → HOST', about: 'This Castle client to your Castle host: what opening files, music and games from here will feel like.' },
  { id: 'host', label: 'HOST → INTERNET', about: "Your Castle host's own line to the internet, measured by the host. This client's connection does not change it." },
];
export const STEP_WORDS = {
  where: 'FINDING WHERE THIS CLIENT IS',
  clientInternet: 'CLIENT TO THE INTERNET',
  clientHost: 'CLIENT TO THE HOST',
  hostInternet: 'HOST TO THE INTERNET',
  save: 'KEEPING IT ON THE HOST',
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

/** This client to the internet. Cloudflare sees this client's public address, as any site it opens does. */
export async function clientInternetLeg(send = fetch) {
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

/** This client to the host, by the host's own filler (castled, /link/down and /link/up). */
export async function clientHostLeg(host) {
  const pull = async (bytes) => (await (await host.call(`/link/down?bytes=${bytes}`, { within: LEG_WAIT_MS })).arrayBuffer()).byteLength;
  const trip = await pings(() => host.call('/hello', { within: LEG_WAIT_MS }));
  const down = await grow(pull, LINK_DOWN);
  // The same amount again, as several connections at once.
  const each = Math.max(Math.floor(down.bytes / STREAMS), KB);
  const start = performance.now();
  const together = (await Promise.all(Array.from({ length: STREAMS }, () => pull(each)))).reduce((sum, got) => sum + got, 0);
  const manyBps = (together / Math.max(performance.now() - start, 1)) * 1000;
  const up = await grow(async (bytes) => {
    await host.call('/link/up', { method: 'POST', body: filler(bytes), headers: BYTE_STREAM, within: LEG_WAIT_MS });
    return bytes;
  }, LINK_UP);
  return { ...trip, downBps: down.bps, downManyBps: manyBps, streams: STREAMS, upBps: up.bps, usedBytes: down.used + together + up.used };
}

/** A leg that fails is kept as why, so the rest of the test still stands. */
const leg = (run) => run().catch((err) => ({ error: String(err?.message || err).slice(0, NOTE_MAX) }));

/**
 * One test of `kind` ('client' or 'host'), its legs in order so none skews another. `onStep`
 * hears each of STEP_WORDS' keys but 'save' as it starts. `route` is how this client reaches the
 * host ("Through Tailscale"), `app` what this client is ("Castle app on Android").
 */
export async function measure(host, { kind = 'client', note = '', route = '', app = '', onStep = () => {} } = {}) {
  const test = { v: VERSION, kind, at: Date.now(), note: note.trim().slice(0, NOTE_MAX), device: deviceDetails(navigator, app) };
  if (kind === 'host') {
    onStep('hostInternet');
    test.hostInternet = await leg(() => host.networkSpeedTest());
  } else {
    onStep('where');
    test.where = await whereabouts();
    onStep('clientInternet');
    test.clientInternet = await leg(() => clientInternetLeg());
    onStep('clientHost');
    test.clientHost = { route, ...(await leg(() => clientHostLeg(host))) };
    test.usedBytes = (test.clientInternet.usedBytes || 0) + (test.clientHost.usedBytes || 0);
  }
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
 * Sends `test` (and any waiting from before, oldest first) to the host. What the host does not
 * take stays on this client for next time. Call with no test to send only what waits.
 * @returns {Promise<{ kept: boolean, waiting: number }>} whether `test` is on the host now
 */
export async function keep(host, test = null, storage = localStorage) {
  const queue = test ? [...unsent(storage), test] : unsent(storage);
  let sent = 0;
  let kept = false;
  for (const next of queue) {
    try {
      await host.saveNetworkTest(next);
      kept = next === test;
    } catch (err) {
      // Not reachable, or a host from before it kept tests: this one and the rest wait.
      // One the host read and will never take is let go: it would hold up every test after it.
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

/** Where a client test was taken, in the best words it has: the person's note, else what Cloudflare saw. A host test is at the host. */
export function placeOf(test) {
  if (test?.note) return test.note;
  if (test?.kind === 'host') return 'At the host';
  const seen = [test?.clientInternet?.site, test?.clientInternet?.country].filter(Boolean).join(' · ');
  if (seen) return seen;
  return test?.where ? `${test.where.latitude.toFixed(2)}, ${test.where.longitude.toFixed(2)}` : '';
}

/** How a client reached the host for a kept test: Tailscale's own word when the host asked it (entry.path), else the route the client used. */
export function pathOf(entry) {
  const path = entry?.path;
  const route = entry?.test?.clientHost?.route || '';
  if (!path?.kind) return route;
  if (path.kind === 'direct') return 'Tailscale · direct';
  return `Tailscale · ${path.kind === 'peer-relay' ? 'peer relay' : `relay ${path.relay || ''}`.trim()}`;
}

/**
 * The numbers of one test for a card or a row of the log, whichever kind it is: the leg the
 * test is about (bytes per second, and its round trip), and for a client test its own line.
 */
export function numbersOf(test) {
  if (test?.kind === 'host') {
    const line = test.hostInternet || {};
    const bps = (megabits) => (Number.isFinite(megabits) ? megabits * BYTES_PER_MEGABIT : undefined);
    return { label: 'HOST → INTERNET', downBps: bps(line.downMbps), upBps: bps(line.upMbps), tripMs: line.latencyMs, error: line.error || '' };
  }
  const link = test?.clientHost || {};
  return { label: 'CLIENT → HOST', downBps: link.downBps, upBps: link.upBps, tripMs: link.pingMs, error: link.error || '', own: test?.clientInternet || {} };
}
