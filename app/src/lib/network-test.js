// The network test (Network > Network test). Castle has two sides:
//
//   a Castle client   the app on the device in your hand (phone, laptop, browser)
//   the Castle host   the computer at home that keeps the data and runs castled
//
// Three lines join them and the internet, so there are three tests, chosen by a switch. The
// page says which one it is measuring, and the host keeps every one (castled/src/netlog.rs),
// from every client:
//
//   client     CLIENT → HOST: this client's connection to the host, all the way home. Round
//              trip, down on one connection, down on several at once, up. Beside it, this
//              client's own line to the internet, which says whether a slow result is the
//              network the client is on or the way to the host.
//   internet   CLIENT → INTERNET: only the network this client is on, out to Cloudflare's
//              speed-test service. The host is not part of it, so it works when the host
//              cannot be reached.
//   host       HOST → INTERNET: the host's own line, measured by the host
//              (castled/src/network.rs). The client only asks for it.
//
// A test is one object:
//
//   kind, at, note  which test, when (this client's clock), what the person typed about where
//   device          the app, the browser's words for the device and for the network it is on
//   where           client and internet tests: latitude, longitude and accuracy when the device gives them
//   clientHost      client test: the route, round trip, down, down on several at once, up
//   clientInternet  client and internet tests: public address and where Cloudflare sees it, round trip, down, up
//   hostInternet    host test: down, up and response time
//   usedBytes       how much data the test moved through this client
//
// How it measures, so that a ship's 15 kbit/s and a gigabit of fiber both give a number:
//
//   down   is read for a fixed time, not a fixed size: the bytes that arrive in DOWN_WINDOW_MS,
//          counted from the first one, and never more than DOWN_MOST. Nothing is kept in memory.
//   up     cannot be cut short by a browser, so it is sized from the down speed just measured and
//          grows only while a step is too quick to mean anything.
//   legs   are built a step at a time: whatever was measured before something failed is kept,
//          with the failure beside it as `error`. "The internet works here and the host cannot
//          be reached" is the measurement that matters most.
//
// A test the host cannot take (unreachable, or an older host without the log) waits on this
// client, under this host's own name, and is sent with the next one.

const CLOUDFLARE = 'https://speed.cloudflare.com';
const KB = 1024;
const MB = 1024 * KB;
const SECOND_MS = 1000;
const PINGS = 8;
const PING_WAIT_MS = 10_000;
const TRACE_WAIT_MS = 15_000;
const DOWN_WINDOW_MS = 8000; // how long one download is read for
const DOWN_MOST = 32 * MB; // and the most it reads, on a line too fast for the time to matter
const STREAMS = 4;
const MANY_WINDOW_MS = 5000;
const STALLED_MS = 15_000; // no byte for this long: the line has stopped
const ENOUGH_MS = 1500; // an upload quicker than this says little: grow it and go again
const GROW = 4;
const UP_FIRST_SECONDS = 0.5; // the first upload is about this long at the down speed
const UP_LEAST = 16 * KB;
const UP_FIRST_MOST = MB;
const UP_MOST = 16 * MB;
const UP_WAIT_MS = 60_000;
const RANDOM_BLOCK = 65536; // the most crypto.getRandomValues fills in one go
const FILLER_BLOCK = MB;
const WHERE_WAIT_MS = 8000;
const WHERE_GIVE_UP_MS = WHERE_WAIT_MS + 2000; // a permission prompt left open is not counted by the browser
const WHERE_FRESH_MS = 60_000;
const UNSENT_KEY = 'castle-network-tests-unsent';
const UNSENT_MAX = 100;
const NEVER_TAKEN = new Set([400, 413]); // not a test, or too large: the host will never keep it
const NOT_ALLOWED = 403; // the log is an admin's
const BITS = 8;
const MEGA = 1_000_000;
const BYTES_PER_MEGABIT = MEGA / BITS;
const BLANK = '—';
const BYTE_STREAM = { 'Content-Type': 'application/octet-stream' };
// Cloudflare takes this type without a preflight question, which would be timed as upload.
const PLAIN_BODY = { 'Content-Type': 'text/plain;charset=UTF-8' };
const TOO_LONG = 'It took too long and was stopped';
const NOT_REACHED = 'Could not be reached from here. A browser page is not allowed to; the Castle app is.';
const ALREADY_RUNNING = 'A network test is already running';

export const VERSION = 1;
export const NOTE_MAX = 200;
/** The three tests, in the order of the switch. */
export const KINDS = [
  { id: 'client', label: 'CLIENT → HOST', short: 'TO HOST', about: 'This Castle client to your Castle host, all the way home: what opening files, music and games from here will feel like.' },
  { id: 'internet', label: 'CLIENT → INTERNET', short: 'TO INTERNET', about: 'Only the network this Castle client is on, out to the internet. Your Castle host is not part of it.' },
  { id: 'host', label: 'HOST → INTERNET', short: 'HOST LINE', about: "Your Castle host's own line to the internet, measured by the host. This client's connection does not change it." },
];
export const STEP_WORDS = {
  where: 'FINDING WHERE THIS CLIENT IS',
  clientHost: 'CLIENT TO THE HOST',
  clientInternet: 'CLIENT TO THE INTERNET',
  hostInternet: 'HOST TO THE INTERNET',
  save: 'KEEPING IT ON THE HOST',
};

let running = false; // one test at a time on this client: two would skew each other
let block = null; // filler made once: bytes nothing on the way can squeeze smaller

/** Round trips in the order they were taken: the median, the extremes, and how much one differs from the next. */
export function spread(times) {
  if (!times.length) return { pingMs: 0, minMs: 0, maxMs: 0, jitterMs: 0 };
  const sorted = [...times].sort((a, b) => a - b);
  const middle = sorted.length / 2;
  const steps = times.slice(1).map((ms, i) => Math.abs(ms - times[i]));
  return {
    pingMs: sorted.length % 2 ? sorted[Math.floor(middle)] : (sorted[middle - 1] + sorted[middle]) / 2,
    minMs: sorted[0],
    maxMs: sorted[sorted.length - 1],
    jitterMs: steps.length ? steps.reduce((sum, ms) => sum + ms, 0) / steps.length : 0,
  };
}

/** What went wrong, in words fit for the page. */
function wordsOf(err) {
  if (err?.name === 'TimeoutError' || err?.name === 'AbortError' || err?.slow) return TOO_LONG;
  if (err instanceof TypeError) return NOT_REACHED;
  return String(err?.message || err).slice(0, NOTE_MAX);
}

/** A signal that ends after `ms`, or when `outer` does. `done()` when it is no longer needed. */
function limit(ms, outer) {
  const stop = new AbortController();
  const end = () => stop.abort();
  const timer = setTimeout(end, ms);
  if (outer?.aborted) end();
  outer?.addEventListener('abort', end, { once: true });
  return {
    signal: stop.signal,
    done() {
      clearTimeout(timer);
      outer?.removeEventListener('abort', end);
    },
  };
}

/**
 * A few hellos, timed. The first also pays for the connection: sent, not counted. One that
 * fails is counted as lost; with none answered there is no round trip to give.
 */
export async function pings(hello, now = () => performance.now()) {
  await hello().catch(() => {});
  const times = [];
  for (let i = 0; i < PINGS; i++) {
    const start = now();
    try {
      await hello();
      times.push(now() - start);
    } catch {
      // lost: counted below
    }
  }
  if (!times.length) throw new Error('No answer');
  return { ...spread(times), sent: PINGS, lost: PINGS - times.length };
}

/**
 * Reads what `open(signal)` answers for `windowMs` from its first byte, then stops it. The speed
 * is what arrived after the first piece over the time since it, so waiting for the answer to
 * start is not counted. A line that stalls or breaks part way still gives what it gave.
 * @returns {Promise<{ bps: number, bytes: number, ms: number }>}
 */
export async function timedRead(open, windowMs, outer, now = () => performance.now()) {
  const stop = new AbortController();
  const end = () => stop.abort();
  if (outer?.aborted) end();
  outer?.addEventListener('abort', end, { once: true });
  let stalled = setTimeout(end, STALLED_MS);
  const asked = now();
  let bytes = 0;
  let firstBytes = 0;
  let first = 0;
  let last = 0;
  try {
    const res = await open(stop.signal);
    const reader = res.body?.getReader();
    // A place that hands over the whole answer at once can only be timed as a whole (below).
    if (!reader) bytes = (await res.arrayBuffer()).byteLength;
    while (reader) {
      const { done, value } = await reader.read();
      if (done) break;
      last = now();
      if (!first) {
        first = last;
        firstBytes = value.byteLength;
      }
      bytes += value.byteLength;
      clearTimeout(stalled);
      stalled = setTimeout(end, STALLED_MS);
      if (last - first >= windowMs) break;
    }
  } catch (err) {
    if (!bytes || outer?.aborted) throw err;
  } finally {
    clearTimeout(stalled);
    outer?.removeEventListener('abort', end);
    end();
  }
  // All of it in one piece: nothing to time after the first, so the whole request is timed.
  const [counted, ms] = last > first ? [bytes - firstBytes, last - first] : [bytes, Math.max(now() - asked, 1)];
  return { bps: (counted / ms) * SECOND_MS, bytes, ms };
}

/**
 * Sends more and more with `move(bytes)` (resolves to the bytes that went) until one go takes long
 * enough to mean something, or `most` is reached. A go that fails after a good one ends it there.
 * @returns {Promise<{ bps: number, bytes: number, ms: number, used: number }>} the last good go, and all the bytes moved
 */
export async function grow(move, { first, most }, now = () => performance.now()) {
  let used = 0;
  let last = null;
  for (let bytes = first; bytes <= most; bytes *= GROW) {
    const start = now();
    let got;
    try {
      got = await move(bytes);
    } catch (err) {
      if (!last) throw err;
      break;
    }
    const ms = Math.max(now() - start, 1);
    used += got;
    last = { bps: (got / ms) * SECOND_MS, bytes: got, ms };
    if (ms >= ENOUGH_MS) break;
  }
  return { ...last, used };
}

/** `bytes` of filler, made before anything is timed. */
function filler(bytes) {
  if (!block) {
    block = new Uint8Array(FILLER_BLOCK);
    for (let i = 0; i < FILLER_BLOCK; i += RANDOM_BLOCK) crypto.getRandomValues(block.subarray(i, i + RANDOM_BLOCK));
  }
  const body = new Uint8Array(bytes);
  for (let i = 0; i < bytes; i += FILLER_BLOCK) body.set(block.subarray(0, Math.min(FILLER_BLOCK, bytes - i)), i);
  return body;
}

/** Where an upload starts, from the down speed just measured: about half a second's worth. */
export function firstUpload(downBps) {
  const guess = Math.round((Number.isFinite(downBps) ? downBps : 0) * UP_FIRST_SECONDS);
  return Math.min(Math.max(guess, UP_LEAST), UP_FIRST_MOST);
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

/** Where the device says it is, or null when it will not say (no permission, no fix in time, a prompt left open). */
export function whereabouts(geo = globalThis.navigator?.geolocation, giveUpMs = WHERE_GIVE_UP_MS) {
  if (!geo?.getCurrentPosition) return Promise.resolve(null);
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(null), giveUpMs);
    const answer = (where) => {
      clearTimeout(timer);
      resolve(where);
    };
    geo.getCurrentPosition(
      ({ coords }) => answer({ latitude: coords.latitude, longitude: coords.longitude, accuracyM: Math.round(coords.accuracy) }),
      () => answer(null),
      { enableHighAccuracy: false, timeout: WHERE_WAIT_MS, maximumAge: WHERE_FRESH_MS },
    );
  });
}

/** Cloudflare's "key=value" lines about who is asking: the public address, its country and the nearest Cloudflare site. */
export function readTrace(text) {
  const said = Object.fromEntries(text.split('\n').filter((line) => line.includes('=')).map((line) => [line.slice(0, line.indexOf('=')), line.slice(line.indexOf('=') + 1).trim()]));
  return { address: said.ip || '', country: said.loc || '', site: said.colo || '', protocol: said.http || '' };
}

/**
 * This client to the internet. Cloudflare sees this client's public address, as any site it
 * opens does. What was measured before a failure is kept, with `error` beside it.
 */
export async function clientInternetLeg(send = fetch, { signal } = {}) {
  // An answer asked for with a time (`waitMs`) is read whole inside it; a download (0) is read by timedRead.
  const ask = async (path, waitMs, init = {}) => {
    const within = waitMs ? limit(waitMs, signal) : { signal: init.signal, done() {} };
    try {
      const res = await send(`${CLOUDFLARE}${path}`, { cache: 'no-store', ...init, signal: within.signal });
      if (!res.ok) throw new Error(`The speed-test service answered ${res.status}`);
      return waitMs ? new Response(await res.arrayBuffer()) : res;
    } finally {
      within.done();
    }
  };
  const out = { usedBytes: 0 };
  try {
    Object.assign(out, readTrace(await (await ask('/cdn-cgi/trace', TRACE_WAIT_MS)).text()));
    Object.assign(out, await pings(() => ask('/__down?bytes=0', PING_WAIT_MS)));
    const down = await timedRead((stop) => ask(`/__down?bytes=${DOWN_MOST}`, 0, { signal: stop }), DOWN_WINDOW_MS, signal);
    out.downBps = down.bps;
    out.usedBytes += down.bytes;
    const up = await grow(
      async (bytes) => {
        const body = filler(bytes);
        await ask('/__up', UP_WAIT_MS, { method: 'POST', body, headers: PLAIN_BODY });
        return bytes;
      },
      { first: firstUpload(down.bps), most: UP_MOST },
    );
    out.upBps = up.bps;
    out.usedBytes += up.used;
  } catch (err) {
    out.error = wordsOf(err);
  }
  return out;
}

/**
 * This client to the host, by the host's own filler (castled, /link/down and /link/up). What
 * was measured before a failure is kept, with `error` beside it.
 */
export async function clientHostLeg(host, { signal } = {}) {
  const pull = (windowMs, most) => timedRead((stop) => host.call(`/link/down?bytes=${most}`, { signal: stop }), windowMs, signal);
  const out = { usedBytes: 0 };
  try {
    Object.assign(out, await pings(() => host.call('/hello', { within: PING_WAIT_MS, signal })));
    const down = await pull(DOWN_WINDOW_MS, DOWN_MOST);
    out.downBps = down.bps;
    out.usedBytes += down.bytes;
    // Several connections at once, each timed from its own first byte. The gap to one
    // connection says what splitting a big download into pieces would win on this line.
    const tried = await Promise.allSettled(Array.from({ length: STREAMS }, () => pull(MANY_WINDOW_MS, DOWN_MOST / STREAMS)));
    const many = tried.filter((one) => one.status === 'fulfilled').map((one) => one.value);
    if (many.length) {
      out.downManyBps = many.reduce((sum, one) => sum + one.bps, 0);
      out.streams = many.length;
      out.usedBytes += many.reduce((sum, one) => sum + one.bytes, 0);
    }
    const up = await grow(
      async (bytes) => {
        const body = filler(bytes);
        await host.call('/link/up', { method: 'POST', body, headers: BYTE_STREAM, within: UP_WAIT_MS, signal });
        return bytes;
      },
      { first: firstUpload(down.bps), most: UP_MOST },
    );
    out.upBps = up.bps;
    out.usedBytes += up.used;
  } catch (err) {
    out.error = wordsOf(err);
  }
  return out;
}

/**
 * One test of `kind` ('client', 'internet' or 'host'), its legs in order so none skews another.
 * `onStep` hears each of STEP_WORDS' keys but 'save' as it starts. `route` is how this client
 * reaches the host ("Through Tailscale"), `app` what this client is ("Castle app on Android").
 * Ending `signal` ends the test early with what it has.
 */
export async function measure(host, { kind = 'client', note = '', route = '', app = '', onStep = () => {}, signal, send = fetch } = {}) {
  if (running) throw new Error(ALREADY_RUNNING);
  running = true;
  try {
    const test = { v: VERSION, kind, at: Date.now(), note: note.trim().slice(0, NOTE_MAX), device: deviceDetails(navigator, app) };
    if (kind === 'host') {
      onStep('hostInternet');
      test.hostInternet = await host.networkSpeedTest().catch((err) => ({ error: wordsOf(err) }));
      test.tookMs = Date.now() - test.at;
      return test;
    }
    onStep('where');
    test.where = await whereabouts();
    test.usedBytes = 0;
    if (kind === 'client') {
      onStep('clientHost');
      test.clientHost = { route, ...(await clientHostLeg(host, { signal })) };
      test.usedBytes += test.clientHost.usedBytes;
    }
    onStep('clientInternet');
    test.clientInternet = await clientInternetLeg(send, { signal });
    test.usedBytes += test.clientInternet.usedBytes;
    test.tookMs = Date.now() - test.at;
    return test;
  } finally {
    running = false;
  }
}

/** The tests waiting under `key`, however the storage answers. */
function unsent(storage, key) {
  try {
    const kept = JSON.parse(storage.getItem(key));
    return Array.isArray(kept) ? kept : [];
  } catch {
    return [];
  }
}

/** What tells one test from another: taken at the same instant, of the same kind, they are the same test. */
function nameOf(test) {
  return `${test?.at}:${test?.kind}`;
}

/**
 * Sends `test` (and any waiting for this host from before, oldest first) to the host. What the
 * host does not take stays on this client, under this host's own name, for next time. Call with
 * no test to send only what waits.
 * @returns {Promise<{ kept: boolean, waiting: number, denied: boolean, refused: boolean }>} whether
 *   `test` is on the host now; `denied` when this person may not keep tests there (nothing is
 *   queued then); `refused` when the host will never take `test`.
 */
export async function keep(host, test = null, storage = null) {
  let store = storage;
  try {
    store ||= localStorage;
  } catch {
    store = { getItem: () => null, setItem() {}, removeItem() {} }; // storage blocked: nothing can wait
  }
  const key = `${UNSENT_KEY}:${host.url || ''}`;
  const queue = test ? [...unsent(store, key), test] : unsent(store, key);
  const gone = new Set(); // sent, or never to be taken
  let kept = false;
  let denied = false;
  let refused = false;
  for (const next of queue) {
    try {
      await host.saveNetworkTest(next);
      kept ||= next === test;
    } catch (err) {
      denied = err?.status === NOT_ALLOWED;
      // Not reachable, or a host from before it kept tests: this one and the rest wait.
      if (!NEVER_TAKEN.has(err?.status)) break;
      // One the host read and will never take is let go: it would hold up every test after it.
      refused ||= next === test;
    }
    gone.add(nameOf(next));
  }
  // Another tab may have queued a test meanwhile: only what was dealt with here is taken out.
  const left = unsent(store, key).filter((waiting) => !gone.has(nameOf(waiting)));
  if (test && !gone.has(nameOf(test)) && !denied && !left.some((waiting) => nameOf(waiting) === nameOf(test))) left.push(test);
  const waiting = left.slice(-UNSENT_MAX);
  try {
    if (waiting.length) store.setItem(key, JSON.stringify(waiting));
    else store.removeItem(key);
  } catch {
    /* storage full or blocked: what was not sent is lost with the page */
  }
  return { kept, waiting: waiting.length, denied, refused };
}

/** Bytes per second as megabits per second, the unit providers sell in. A thin line keeps three places, so 15 kbit/s reads 0.015. Blank for a leg that failed. */
export function mbps(bytesPerSecond) {
  if (!Number.isFinite(bytesPerSecond)) return BLANK;
  const value = (bytesPerSecond * BITS) / MEGA;
  return value.toFixed(value >= 99.95 ? 0 : value >= 9.995 ? 1 : value >= 0.9995 ? 2 : 3);
}

/** Milliseconds for a card or a table. Blank for a leg that failed. */
export function millis(ms) {
  return Number.isFinite(ms) ? ms.toFixed(ms >= 9.95 ? 0 : 1) : BLANK;
}

/** Where a test was taken, in the best words it has: the person's note, else what Cloudflare saw. A host test is at the host. */
export function placeOf(test) {
  if (test?.note) return test.note;
  if (test?.kind === 'host') return 'At the host';
  const seen = [test?.clientInternet?.site, test?.clientInternet?.country].filter(Boolean).join(' · ');
  if (seen) return seen;
  const { latitude, longitude } = test?.where || {};
  return Number.isFinite(latitude) && Number.isFinite(longitude) ? `${latitude.toFixed(2)}, ${longitude.toFixed(2)}` : '';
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
 * test is about (bytes per second, and its round trip). A client test also has `own`, the
 * client's own line measured beside it. A test of a kind this app does not know reads blank.
 */
export function numbersOf(test) {
  const kind = KINDS.find((known) => known.id === (test?.kind || 'client'));
  const label = kind?.label || String(test?.kind || '').toUpperCase();
  if (kind?.id === 'client') {
    const link = test?.clientHost || {};
    return { label, downBps: link.downBps, upBps: link.upBps, tripMs: link.pingMs, error: link.error || '', own: test?.clientInternet || {} };
  }
  if (kind?.id === 'internet') {
    const line = test.clientInternet || {};
    return { label, downBps: line.downBps, upBps: line.upBps, tripMs: line.pingMs, error: line.error || '' };
  }
  const line = (kind && test.hostInternet) || {};
  return {
    label,
    downBps: Number.isFinite(line.downMbps) ? line.downMbps * BYTES_PER_MEGABIT : undefined,
    upBps: Number.isFinite(line.upMbps) ? line.upMbps * BYTES_PER_MEGABIT : undefined,
    tripMs: line.latencyMs,
    error: line.error || '',
  };
}

/** The lines under a test's cards: the way to the host (a client test), and the network the client was on. */
export function detailsOf(test, path) {
  const link = test?.clientHost || {};
  const lost = link.lost ? ` · ${link.lost} of ${link.sent} hellos lost` : '';
  const many = Number.isFinite(link.downManyBps) ? ` · ${mbps(link.downManyBps)} Mbps on ${link.streams} connections` : '';
  const network = [test?.device?.network?.type, test?.device?.network?.effectiveType, test?.clientInternet?.address].filter(Boolean).join(' · ');
  return {
    way: `${path || 'unknown'} · jitter ${millis(link.jitterMs)} ms${lost}${many}`,
    network: network || 'not said by this device',
  };
}

/**
 * What the host answered as its log, made safe to show: only entries that hold a test, each
 * once (a test sent twice because its answer was lost is one test), each with a key of its own.
 */
export function entriesOf(tests) {
  const seen = new Set();
  return (Array.isArray(tests) ? tests : []).flatMap((entry) => {
    if (!entry?.test || typeof entry.test !== 'object') return [];
    const key = `${entry.person}:${nameOf(entry.test)}`;
    if (seen.has(key)) return [];
    seen.add(key);
    return [{ ...entry, key }];
  });
}
