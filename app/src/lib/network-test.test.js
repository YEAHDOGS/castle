import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spread, grow, readTrace, deviceDetails, whereabouts, keep, mbps, millis, placeOf, pathOf, internetLeg } from './network-test.js';

/** A localStorage that lasts as long as the test. */
function memory() {
  const kept = new Map();
  return { getItem: (k) => (kept.has(k) ? kept.get(k) : null), setItem: (k, v) => kept.set(k, String(v)), removeItem: (k) => kept.delete(k) };
}

test('round trips give their middle, their extremes and how much one differs from the next', () => {
  assert.deepEqual(spread([40, 50, 45, 200, 44]), { pingMs: 45, minMs: 40, maxMs: 200, jitterMs: (10 + 5 + 155 + 156) / 4 });
  assert.deepEqual(spread([12]), { pingMs: 12, minMs: 12, maxMs: 12, jitterMs: 0 });
  assert.deepEqual(spread([]), { pingMs: 0, minMs: 0, maxMs: 0, jitterMs: 0 });
});

test('a transfer grows until it takes long enough, and never past its limit', async () => {
  // A line of 1000 bytes a second, on a clock the test moves.
  let clock = 0;
  const asked = [];
  const slow = await grow(async (bytes) => { asked.push(bytes); clock += bytes; return bytes; }, { first: 100, most: 100_000 }, () => clock);
  assert.deepEqual(asked, [100, 400, 1600]);
  assert.equal(slow.bps, 1000);
  assert.equal(slow.bytes, 1600);
  assert.equal(slow.used, 2100);

  asked.length = 0;
  const fast = await grow(async (bytes) => { asked.push(bytes); clock += 1; return bytes; }, { first: 100, most: 1600 }, () => clock);
  assert.deepEqual(asked, [100, 400, 1600], 'a line too fast to time stops at the limit');
  assert.equal(fast.used, 2100);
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

test('where the device is: its own answer, or null when it will not say', async () => {
  const says = { getCurrentPosition: (ok) => ok({ coords: { latitude: 20.5, longitude: -86.95, accuracy: 18.4 } }) };
  assert.deepEqual(await whereabouts(says), { latitude: 20.5, longitude: -86.95, accuracyM: 18 });
  assert.equal(await whereabouts({ getCurrentPosition: (_ok, no) => no(new Error('denied')) }), null);
  assert.equal(await whereabouts(null), null);
});

test('the internet leg is timed against the speed-test service and says how much it moved', async () => {
  const asked = [];
  const send = async (url, init = {}) => {
    asked.push(`${init.method || 'GET'} ${new URL(url).pathname}`);
    if (url.endsWith('/cdn-cgi/trace')) return new Response('ip=203.0.113.9\nloc=US\ncolo=DFW\n');
    const bytes = Number(new URL(url).searchParams.get('bytes') || 0);
    return new Response(new Uint8Array(Math.min(bytes, 1024)));
  };
  const leg = await internetLeg(send);
  assert.equal(leg.address, '203.0.113.9');
  assert.equal(leg.site, 'DFW');
  assert.ok(leg.downBps > 0 && leg.upBps > 0 && leg.usedBytes > 0);
  assert.equal(asked[0], 'GET /cdn-cgi/trace');
  assert.ok(asked.includes('POST /__up'));
  await assert.rejects(internetLeg(async () => new Response('no', { status: 403 })), /answered 403/);
});

test('a test the box cannot take waits on the device and goes with the next one, oldest first', async () => {
  const storage = memory();
  const taken = [];
  const away = { saveNetworkTest: async () => { throw Object.assign(new Error('unreachable'), { unreachable: true }); } };
  const old = { saveNetworkTest: async () => { throw Object.assign(new Error('not found'), { status: 404 }); } };
  const home = { saveNetworkTest: async (t) => taken.push(t.at) };

  assert.deepEqual(await keep(away, { at: 1 }, storage), { kept: false, waiting: 1 });
  assert.deepEqual(await keep(old, { at: 2 }, storage), { kept: false, waiting: 2 }, 'a box from before the log: still waiting');
  assert.deepEqual(await keep(away, null, storage), { kept: false, waiting: 2 }, 'only looking changes nothing');
  assert.deepEqual(await keep(home, { at: 3 }, storage), { kept: true, waiting: 0 });
  assert.deepEqual(taken, [1, 2, 3]);
  assert.deepEqual(await keep(home, null, storage), { kept: false, waiting: 0 });
});

test('a test the box refuses for good does not hold up the ones after it', async () => {
  const storage = memory();
  const taken = [];
  const picky = { saveNetworkTest: async (t) => { if (t.bad) throw Object.assign(new Error('too large'), { status: 400 }); taken.push(t.at); } };
  const away = { saveNetworkTest: async () => { throw new Error('unreachable'); } };
  await keep(away, { at: 1, bad: true }, storage);
  assert.deepEqual(await keep(picky, { at: 2 }, storage), { kept: true, waiting: 0 });
  assert.deepEqual(taken, [2]);
});

test('speeds and times read the same everywhere, and a failed leg reads blank', () => {
  assert.equal(mbps(125_000), '1.00');
  assert.equal(mbps(1_875), '0.01', '15 kbps still shows');
  assert.equal(mbps(6_250_000), '50.0');
  assert.equal(mbps(125_000_000), '1000');
  assert.equal(mbps(undefined), '—');
  assert.equal(millis(4.25), '4.3');
  assert.equal(millis(148.6), '149');
  assert.equal(millis(undefined), '—');
});

test('a test is placed by its note, else by what the network or the device said', () => {
  assert.equal(placeOf({ note: 'deck 11', internet: { site: 'MIA', country: 'US' } }), 'deck 11');
  assert.equal(placeOf({ note: '', internet: { site: 'QRO', country: 'MX' } }), 'QRO · MX');
  assert.equal(placeOf({ internet: { error: 'blocked' }, where: { latitude: 20.5123, longitude: -86.9491 } }), '20.51, -86.95');
  assert.equal(placeOf({}), '');
});

test("the way to the box is Tailscale's own word when the box asked it", () => {
  assert.equal(pathOf({ path: { kind: 'direct' }, test: { link: { route: 'Through Tailscale' } } }), 'Tailscale · direct');
  assert.equal(pathOf({ path: { kind: 'relay', relay: 'mia' }, test: {} }), 'Tailscale · relay mia');
  assert.equal(pathOf({ path: { kind: 'peer-relay' }, test: {} }), 'Tailscale · peer relay');
  assert.equal(pathOf({ test: { link: { route: 'Over the internet' } } }), 'Over the internet');
  assert.equal(pathOf(undefined), '');
});
