import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  spread, grow, pings, timedRead, firstUpload, readTrace, deviceDetails, whereabouts, keep, mbps, millis, placeOf, pathOf,
  numbersOf, detailsOf, entriesOf, clientInternetLeg, clientHostLeg, measure, KINDS, STEP_WORDS,
} from './network-test.js';

const HOST_URL = 'https://castle.example.ts.net';

/** A localStorage that lasts as long as the test. */
function memory() {
  const kept = new Map();
  return { getItem: (k) => (kept.has(k) ? kept.get(k) : null), setItem: (k, v) => kept.set(k, String(v)), removeItem: (k) => kept.delete(k), size: () => kept.size };
}

/** An answer whose body arrives as `pieces` of `size` bytes, each after the clock moved `ms`. */
function trickle(clock, pieces, size, ms) {
  let sent = 0;
  const body = new ReadableStream({
    pull(controller) {
      if (sent === pieces) return controller.close();
      sent += 1;
      clock.now += ms;
      controller.enqueue(new Uint8Array(size));
    },
  }, { highWaterMark: 0 }); // a piece is made when it is read, so the clock moves in step with the reader
  return new Response(body);
}

/** A stand-in Castle host: answers hello and filler, takes uploads, counts what it was asked. */
function fakeHost(over = {}) {
  const asked = [];
  return {
    url: HOST_URL,
    asked,
    async call(path, init = {}) {
      asked.push(`${init.method || 'GET'} ${path.split('?')[0]}`);
      if (over[path.split('?')[0]]) return over[path.split('?')[0]](path, init);
      return new Response(new Uint8Array(path.startsWith('/link/down') ? 4096 : 2));
    },
    networkSpeedTest: async () => ({ at: 1, downMbps: 900, upMbps: 40, latencyMs: 11 }),
    ...over.methods,
  };
}

test('round trips give their median, their extremes and how much one differs from the next', () => {
  assert.deepEqual(spread([40, 50, 45, 200, 44]), { pingMs: 45, minMs: 40, maxMs: 200, jitterMs: (10 + 5 + 155 + 156) / 4 });
  assert.equal(spread([10, 20, 30, 40]).pingMs, 25, 'an even count takes the middle two');
  assert.deepEqual(spread([12]), { pingMs: 12, minMs: 12, maxMs: 12, jitterMs: 0 });
  assert.deepEqual(spread([]), { pingMs: 0, minMs: 0, maxMs: 0, jitterMs: 0 });
});

test('a hello that fails is counted as lost, and only none at all is a failure', async () => {
  let n = 0;
  let clock = 0;
  const lossy = await pings(async () => { n += 1; clock += 100; if (n % 3 === 0) throw new Error('lost'); }, () => clock);
  assert.equal(lossy.sent, 8);
  assert.equal(lossy.lost, 3, 'hellos 3, 6 and 9 of the nine sent; the first of all is not counted either way');
  assert.equal(lossy.pingMs, 100);
  await assert.rejects(pings(async () => { throw new Error('down'); }), /No answer/);
});

test('a download is read for a time, from its first byte, and then stopped', async () => {
  // 100 pieces of 1000 bytes, one every 100 ms: 10,000 bytes a second.
  const clock = { now: 0 };
  let stopped = false;
  const slow = await timedRead(async (signal) => { signal.addEventListener('abort', () => (stopped = true)); clock.now += 5000; return trickle(clock, 100, 1000, 100); }, 2000, undefined, () => clock.now);
  assert.equal(slow.bps, 10_000, 'the five seconds before the first byte are not counted');
  assert.equal(slow.bytes, 21_000, 'it stopped at the window, not at the end');
  assert.ok(stopped, 'what was not read is not left downloading');

  const all = await timedRead(async () => trickle(clock, 3, 1000, 100), 60_000, undefined, () => clock.now);
  assert.deepEqual([all.bps, all.bytes], [10_000, 3000], 'an answer that ends first is timed to its end');
});

test('a download that breaks part way still gives what it gave, and one that never starts fails', async () => {
  const clock = { now: 0 };
  let sent = 0;
  const cut = new Response(new ReadableStream({ pull(c) { sent += 1; clock.now += 100; if (sent > 5) return c.error(new Error('cut')); c.enqueue(new Uint8Array(1000)); } }, { highWaterMark: 0 }));
  const part = await timedRead(async () => cut, 60_000, undefined, () => clock.now);
  assert.deepEqual([part.bps, part.bytes], [10_000, 5000]);
  await assert.rejects(timedRead(async () => { throw new TypeError('refused'); }, 1000), TypeError);

  const whole = { body: null, arrayBuffer: async () => { clock.now += 2000; return new ArrayBuffer(4000); } };
  const timed = await timedRead(async () => whole, 1000, undefined, () => clock.now);
  assert.deepEqual([timed.bps, timed.bytes], [2000, 4000], 'an answer handed over whole is timed as a whole');
});

test('an upload grows until it takes long enough, never past its limit, and keeps its last good go', async () => {
  // A line of 1000 bytes a second, on a clock the test moves.
  let clock = 0;
  const asked = [];
  const slow = await grow(async (bytes) => { asked.push(bytes); clock += bytes; return bytes; }, { first: 100, most: 100_000 }, () => clock);
  assert.deepEqual(asked, [100, 400, 1600]);
  assert.deepEqual([slow.bps, slow.bytes, slow.used], [1000, 1600, 2100]);

  asked.length = 0;
  const fast = await grow(async (bytes) => { asked.push(bytes); clock += 1; return bytes; }, { first: 100, most: 1600 }, () => clock);
  assert.deepEqual(asked, [100, 400, 1600], 'a line too fast to time stops at the limit');

  const broke = await grow(async (bytes) => { if (bytes > 100) throw new Error('too big'); clock += 50; return bytes; }, { first: 100, most: 1600 }, () => clock);
  assert.deepEqual([broke.bps, broke.used], [2000, 100], 'the go before the failure is the result');
  await assert.rejects(grow(async () => { throw new Error('refused'); }, { first: 100, most: 1600 }), /refused/);
});

test('the first upload is sized from the down speed, so a thin line is not left waiting', () => {
  assert.equal(firstUpload(1875), 16 * 1024, '15 kbit/s: the least, under ten seconds to send');
  assert.equal(firstUpload(250_000), 125_000);
  assert.equal(firstUpload(125_000_000), 1024 * 1024, 'a gigabit: the most a first go is');
  assert.equal(firstUpload(undefined), 16 * 1024);
});

test("Cloudflare's trace says the public address, the country and the nearest site", () => {
  assert.deepEqual(readTrace('fl=1\nip=203.0.113.9\nhttp=http/3\nloc=MX\ncolo=QRO\n'), { address: '203.0.113.9', country: 'MX', site: 'QRO', protocol: 'http/3' });
  assert.deepEqual(readTrace(''), { address: '', country: '', site: '', protocol: '' });
});

test('a device says what little it knows of its network, and nothing it does not', () => {
  const phone = deviceDetails({ userAgent: 'UA', language: 'en-US', onLine: true, connection: { type: 'cellular', effectiveType: '3g', downlink: 1.4, rtt: 350, saveData: true } }, 'Castle app');
  assert.equal(phone.app, 'Castle app');
  assert.deepEqual(phone.network, { type: 'cellular', effectiveType: '3g', downlinkMbps: 1.4, rttMs: 350, saveData: true });
  assert.deepEqual(deviceDetails({}).network, { type: '', effectiveType: '', downlinkMbps: null, rttMs: null, saveData: false });
});

test('where the device is: its own answer, or null when it will not say or never answers', async () => {
  const says = { getCurrentPosition: (ok) => ok({ coords: { latitude: 20.5, longitude: -86.95, accuracy: 18.4 } }) };
  assert.deepEqual(await whereabouts(says), { latitude: 20.5, longitude: -86.95, accuracyM: 18 });
  assert.equal(await whereabouts({ getCurrentPosition: (_ok, no) => no(new Error('denied')) }), null);
  assert.equal(await whereabouts({ getCurrentPosition() {} }, 20), null, 'a prompt left open does not hold the test');
  assert.equal(await whereabouts(null), null);
});

test("the client's own line is timed against the speed-test service, without a preflight", async () => {
  const asked = [];
  const send = async (url, init = {}) => {
    asked.push(`${init.method || 'GET'} ${new URL(url).pathname} ${init.headers?.['Content-Type'] || ''}`.trim());
    if (url.endsWith('/cdn-cgi/trace')) return new Response('ip=203.0.113.9\nloc=US\ncolo=DFW\n');
    return new Response(new Uint8Array(1024));
  };
  const leg = await clientInternetLeg(send);
  assert.equal(leg.error, undefined);
  assert.deepEqual([leg.address, leg.site, leg.lost], ['203.0.113.9', 'DFW', 0]);
  assert.ok(leg.downBps > 0 && leg.upBps > 0 && leg.usedBytes > 1024);
  assert.equal(asked[0], 'GET /cdn-cgi/trace');
  assert.ok(asked.includes('POST /__up text/plain;charset=UTF-8'), 'a plain body is sent with no question first');
});

test('a leg keeps what it measured before something failed, and says what failed in plain words', async () => {
  const blocked = await clientInternetLeg(async () => { throw new TypeError('Failed to fetch'); });
  assert.match(blocked.error, /browser page is not allowed/);
  assert.equal(blocked.usedBytes, 0);

  const half = await clientInternetLeg(async (url) => {
    if (url.endsWith('/cdn-cgi/trace')) return new Response('ip=203.0.113.9\nloc=MX\ncolo=QRO\n');
    if (url.includes('bytes=0')) return new Response('');
    return new Response('no', { status: 429 });
  });
  assert.match(half.error, /answered 429/);
  assert.deepEqual([half.address, half.site], ['203.0.113.9', 'QRO'], 'the place and the round trip were measured, and are kept');
  assert.ok(Number.isFinite(half.pingMs));
  assert.equal(half.downBps, undefined);
});

test('the client to host leg reads down on one connection and on several, then sends up', async () => {
  const host = fakeHost();
  const leg = await clientHostLeg(host);
  assert.equal(leg.error, undefined);
  assert.equal(leg.streams, 4);
  assert.ok(leg.downBps > 0 && leg.downManyBps > 0 && leg.upBps > 0);
  assert.equal(host.asked.filter((call) => call === 'GET /link/down').length, 5, 'one alone, then four at once');
  assert.ok(host.asked.includes('POST /link/up'));

  const noUp = await clientHostLeg(fakeHost({ '/link/up': async () => { throw Object.assign(new Error('The box took too long'), { slow: true }); } }));
  assert.match(noUp.error, /took too long/);
  assert.ok(noUp.downBps > 0, 'the download before the failed upload is kept');

  const away = await clientHostLeg(fakeHost({ '/hello': async () => { throw new Error('unreachable'); } }));
  assert.match(away.error, /No answer/);
  assert.equal(away.downBps, undefined);
});

test('each kind of test measures its own line and nothing else', async (t) => {
  t.mock.method(globalThis, 'navigator', undefined, { getter: true });
  Object.defineProperty(globalThis, 'navigator', { value: { userAgent: 'test' }, configurable: true });
  const send = async (url) => new Response(url.endsWith('/trace') ? 'ip=203.0.113.9\nloc=US\ncolo=DFW\n' : new Uint8Array(512));
  const steps = [];
  const host = fakeHost();

  const client = await measure(host, { kind: 'client', note: `  deck 11 ${'x'.repeat(300)}`, route: 'Through Tailscale', app: 'Castle app', onStep: (s) => steps.push(s), send });
  assert.deepEqual(steps, ['where', 'clientHost', 'clientInternet']);
  assert.equal(client.kind, 'client');
  assert.equal(client.note.length, 200, 'a note is trimmed and cut');
  assert.equal(client.clientHost.route, 'Through Tailscale');
  assert.equal(client.usedBytes, client.clientHost.usedBytes + client.clientInternet.usedBytes);

  host.asked.length = 0;
  const internet = await measure(host, { kind: 'internet', send });
  assert.deepEqual(host.asked, [], 'the host is not part of a client to internet test');
  assert.ok(internet.clientInternet.downBps > 0);
  assert.equal(internet.clientHost, undefined);

  const hostTest = await measure(host, { kind: 'host', send });
  assert.deepEqual([hostTest.hostInternet.downMbps, hostTest.clientInternet, hostTest.where], [900, undefined, undefined]);

  const failing = fakeHost({ methods: { networkSpeedTest: async () => { throw new Error('The box could not be reached'); } } });
  assert.equal((await measure(failing, { kind: 'host' })).hostInternet.error, 'The box could not be reached');
});

test('only one test runs at a time on a client', async () => {
  Object.defineProperty(globalThis, 'navigator', { value: { userAgent: 'test' }, configurable: true });
  let release;
  const slow = fakeHost({ methods: { networkSpeedTest: () => new Promise((done) => (release = () => done({ downMbps: 1 }))) } });
  const first = measure(slow, { kind: 'host' });
  await assert.rejects(measure(slow, { kind: 'host' }), /already running/);
  release();
  await first;
  await measure(fakeHost(), { kind: 'host' });
});

test('a test the host cannot take waits on the client and goes with the next one, oldest first', async () => {
  const storage = memory();
  const taken = [];
  const away = { url: HOST_URL, saveNetworkTest: async () => { throw Object.assign(new Error('unreachable'), { unreachable: true }); } };
  const old = { url: HOST_URL, saveNetworkTest: async () => { throw Object.assign(new Error('not found'), { status: 404 }); } };
  const home = { url: HOST_URL, saveNetworkTest: async (t) => taken.push(t.at) };

  assert.deepEqual(await keep(away, { at: 1, kind: 'client' }, storage), { kept: false, waiting: 1, denied: false, refused: false });
  assert.equal((await keep(old, { at: 2, kind: 'client' }, storage)).waiting, 2, 'a host from before the log: still waiting');
  assert.equal((await keep(away, null, storage)).waiting, 2, 'only looking changes nothing');
  assert.equal((await keep(away, { at: 2, kind: 'client' }, storage)).waiting, 2, 'the same test is not queued twice');
  assert.deepEqual(await keep(home, { at: 3, kind: 'host' }, storage), { kept: true, waiting: 0, denied: false, refused: false });
  assert.deepEqual(taken, [1, 2, 3]);
  assert.equal(storage.size(), 0);
});

test('tests wait for the host they were taken for, and no other', async () => {
  const storage = memory();
  const taken = [];
  await keep({ url: 'https://a.example', saveNetworkTest: async () => { throw new Error('unreachable'); } }, { at: 1, kind: 'client' }, storage);
  await keep({ url: 'https://b.example', saveNetworkTest: async (t) => taken.push(t.at) }, { at: 2, kind: 'client' }, storage);
  assert.deepEqual(taken, [2], "a test with host A's address and place is not handed to host B");
  assert.equal((await keep({ url: 'https://a.example', saveNetworkTest: async (t) => taken.push(t.at) }, null, storage)).waiting, 0);
  assert.deepEqual(taken, [2, 1]);
});

test('a test the host will never take does not hold up the ones after it, and a member queues nothing', async () => {
  const storage = memory();
  const taken = [];
  const picky = { url: HOST_URL, saveNetworkTest: async (t) => { if (t.bad) throw Object.assign(new Error('too large'), { status: 400 }); taken.push(t.at); } };
  const away = { url: HOST_URL, saveNetworkTest: async () => { throw new Error('unreachable'); } };
  await keep(away, { at: 1, kind: 'client', bad: true }, storage);
  assert.deepEqual(await keep(picky, { at: 2, kind: 'client' }, storage), { kept: true, waiting: 0, denied: false, refused: false });
  assert.deepEqual(taken, [2]);
  assert.equal((await keep(picky, { at: 3, kind: 'client', bad: true }, storage)).refused, true);

  const member = { url: HOST_URL, saveNetworkTest: async () => { throw Object.assign(new Error('admins only'), { status: 403 }); } };
  assert.deepEqual(await keep(member, { at: 4, kind: 'client' }, storage), { kept: false, waiting: 0, denied: true, refused: false });
});

test('a test queued by another tab meanwhile is not lost, and storage that fails loses nothing but the wait', async () => {
  const storage = memory();
  const key = `castle-network-tests-unsent:${HOST_URL}`;
  const home = { url: HOST_URL, saveNetworkTest: async () => storage.setItem(key, JSON.stringify([{ at: 9, kind: 'client' }])) };
  assert.equal((await keep(home, { at: 1, kind: 'client' }, storage)).waiting, 1);
  assert.deepEqual(JSON.parse(storage.getItem(key)), [{ at: 9, kind: 'client' }]);

  const broken = { getItem() { throw new Error('blocked'); }, setItem() { throw new Error('full'); }, removeItem() { throw new Error('blocked'); } };
  assert.deepEqual(await keep({ url: HOST_URL, saveNetworkTest: async () => {} }, { at: 1, kind: 'client' }, broken), { kept: true, waiting: 0, denied: false, refused: false });
  storage.setItem(key, '{"not":"a list"}');
  assert.equal((await keep({ url: HOST_URL, saveNetworkTest: async () => {} }, null, storage)).waiting, 0);
});

test('speeds and times read the same everywhere, round before they choose their places, and a failed leg reads blank', () => {
  assert.equal(mbps(125_000), '1.00');
  assert.equal(mbps(1_875), '0.015', '15 kbit/s still says something');
  assert.equal(mbps(6_250_000), '50.0');
  assert.equal(mbps(125_000_000), '1000');
  assert.equal(mbps(12_495_000), '100', '99.96 is 100, not 100.0');
  assert.equal(mbps(1_249_500), '10.0', '9.996 is 10.0, not 10.00');
  assert.equal(mbps(0), '0.000');
  assert.equal(mbps(undefined), '—');
  assert.equal(mbps(Infinity), '—');
  assert.equal(millis(4.25), '4.3');
  assert.equal(millis(9.96), '10');
  assert.equal(millis(148.6), '149');
  assert.equal(millis(undefined), '—');
});

test('a test is placed by its note, else by what the network or the device said; a host test is at the host', () => {
  assert.equal(placeOf({ note: 'deck 11', clientInternet: { site: 'MIA', country: 'US' } }), 'deck 11');
  assert.equal(placeOf({ kind: 'internet', note: '', clientInternet: { site: 'QRO', country: 'MX' } }), 'QRO · MX');
  assert.equal(placeOf({ clientInternet: { error: 'blocked' }, where: { latitude: 20.5123, longitude: -86.9491 } }), '20.51, -86.95');
  assert.equal(placeOf({ where: { latitude: 'north' } }), '', 'a place that is not numbers is no place');
  assert.equal(placeOf({ kind: 'host', note: '' }), 'At the host');
  assert.equal(placeOf({ kind: 'host', note: 'after the fiber upgrade' }), 'after the fiber upgrade');
  assert.equal(placeOf({}), '');
});

test("the way to the host is Tailscale's own word when the host asked it", () => {
  assert.equal(pathOf({ path: { kind: 'direct' }, test: { clientHost: { route: 'Through Tailscale' } } }), 'Tailscale · direct');
  assert.equal(pathOf({ path: { kind: 'relay', relay: 'mia' }, test: {} }), 'Tailscale · relay mia');
  assert.equal(pathOf({ path: { kind: 'peer-relay' }, test: {} }), 'Tailscale · peer relay');
  assert.equal(pathOf({ test: { clientHost: { route: 'Over the internet' } } }), 'Over the internet');
  assert.equal(pathOf(undefined), '');
});

test('there are three tests, each named for the line it measures, and every step has its words', () => {
  assert.deepEqual(KINDS.map((k) => [k.id, k.label]), [['client', 'CLIENT → HOST'], ['internet', 'CLIENT → INTERNET'], ['host', 'HOST → INTERNET']]);
  for (const kind of KINDS) assert.ok(kind.about && kind.short, kind.id);
  for (const step of ['where', 'clientInternet', 'clientHost', 'hostInternet', 'save']) assert.ok(STEP_WORDS[step], step);
});

test('a card or a row reads the line its test is about, in the same units for every kind', () => {
  const client = numbersOf({ kind: 'client', clientHost: { downBps: 250_000, upBps: 125_000, pingMs: 180 }, clientInternet: { downBps: 500_000, upBps: 60_000, pingMs: 90 } });
  assert.deepEqual([client.label, client.downBps, client.upBps, client.tripMs], ['CLIENT → HOST', 250_000, 125_000, 180]);
  assert.equal(client.own.downBps, 500_000);

  const internet = numbersOf({ kind: 'internet', clientInternet: { downBps: 500_000, upBps: 60_000, pingMs: 90 } });
  assert.deepEqual([internet.label, internet.downBps, internet.upBps, internet.tripMs, internet.own], ['CLIENT → INTERNET', 500_000, 60_000, 90, undefined]);

  const host = numbersOf({ kind: 'host', hostInternet: { downMbps: 912.4, upMbps: 40, latencyMs: 11.2 } });
  assert.deepEqual([host.label, host.downBps, host.upBps, host.tripMs, host.own], ['HOST → INTERNET', 114_050_000, 5_000_000, 11.2, undefined]);
  assert.equal(mbps(host.downBps), '912');

  assert.equal(numbersOf({ kind: 'host', hostInternet: { error: 'could not reach the speed-test service' } }).error, 'could not reach the speed-test service');
  assert.equal(numbersOf({ clientHost: { error: 'unreachable' } }).error, 'unreachable', 'a test with no kind is a client test');
  assert.equal(numbersOf(undefined).label, 'CLIENT → HOST');
  assert.deepEqual([numbersOf({ kind: 'moon' }).label, numbersOf({ kind: 'moon' }).downBps], ['MOON', undefined], 'a kind from a newer app reads blank, not wrong');
});

test('the lines under a client test say the way home and the network it was on', () => {
  const said = detailsOf({ device: { network: { type: 'wifi', effectiveType: '4g' } }, clientInternet: { address: '203.0.113.9' }, clientHost: { jitterMs: 41.2, sent: 8, lost: 2, downManyBps: 500_000, streams: 3 } }, 'Tailscale · relay mia');
  assert.equal(said.way, 'Tailscale · relay mia · jitter 41 ms · 2 of 8 hellos lost · 4.00 Mbps on 3 connections');
  assert.equal(said.network, 'wifi · 4g · 203.0.113.9');
  assert.deepEqual(detailsOf({}, ''), { way: 'unknown · jitter — ms', network: 'not said by this device' });
});

test("the host's log is made safe to show: only tests, each once, each with a key", () => {
  const log = [
    { savedAt: 5, person: 'owner', test: { at: 1, kind: 'client' } },
    { savedAt: 6, person: 'owner', test: { at: 1, kind: 'client' } },
    { savedAt: 6, person: 'owner', test: { at: 1, kind: 'host' } },
    { savedAt: 7, person: 'sam', test: { at: 1, kind: 'client' } },
    null, 7, 'x', { savedAt: 8 }, { test: null }, { test: 'fast' },
  ];
  const shown = entriesOf(log);
  assert.deepEqual(shown.map((e) => e.savedAt), [5, 6, 7], 'a test sent twice is shown once');
  assert.equal(new Set(shown.map((e) => e.key)).size, 3);
  assert.deepEqual(entriesOf(undefined), []);
  assert.deepEqual(entriesOf({ tests: 'no' }), []);
});
