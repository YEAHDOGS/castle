// node --test src/lib/host-setup.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { recommendDrive, castleFolderOn, startingSetup, flip, isOn, summary, castleName, boxApi, waitFor, isSystemDrive, healthParts, healthSettling, wayInStep } from './host-setup.js';

const drive = (path, free, extra = {}) => ({ path, free, total: free * 2, kind: 'fixed', removable: false, readOnly: false, ...extra });

test('the biggest drive that is not the system and not a stick is offered first', () => {
  const drives = [drive('C:\\', 900), drive('D:\\', 400), drive('E:\\', 2000, { removable: true, kind: 'removable' }), drive('F:\\', 500)];
  assert.equal(recommendDrive(drives).path, 'F:\\');
  assert.equal(recommendDrive([drive('C:\\', 100), drive('E:\\', 900, { removable: true })]).path, 'C:\\', 'the system drive before a stick');
  assert.equal(recommendDrive([drive('/', 50), drive('/mnt/big', 10)]).path, '/mnt/big');
  assert.equal(recommendDrive([drive('D:\\', 9, { readOnly: true })]), null);
  assert.ok(isSystemDrive({ path: '/' }) && isSystemDrive({ path: 'C:\\' }) && !isSystemDrive({ path: 'D:\\' }));
});

test('a castle folder sits at the top of its drive', () => {
  assert.equal(castleFolderOn({ path: 'D:\\' }, '\\'), 'D:\\Castle');
  assert.equal(castleFolderOn({ path: '/mnt/big' }, '/'), '/mnt/big/Castle');
  assert.equal(castleFolderOn({ path: '' }), '');
});

test('the wizard starts from what is saved, else what the box recommends', () => {
  const recommended = { computer: false, usb: 'ask', remote: true, phones: false, stable: true, updates: true, places: [], theater: [] };
  assert.deepEqual(startingSetup({ saved: false, recommended, setup: { computer: true } }).computer, false);
  assert.equal(startingSetup({ saved: true, setup: { ...recommended, computer: true }, recommended }).computer, true);
  const s = startingSetup({ recommended });
  assert.equal(isOn(s, 'storage'), true);
  assert.equal(isOn(s, 'usb'), true);
  assert.equal(isOn(flip(s, 'usb'), 'usb'), false);
  assert.equal(flip(s, 'storage'), s, 'chosen storage cannot be switched off');
  assert.equal(flip(s, 'phones').phones, true);
});

test('the summary says plainly what Castle can reach', () => {
  const lines = summary({ places: [{ path: 'D:\\Films' }], computer: false, usb: 'off', remote: true, stable: false, phones: false, updates: true }, { vault: 'C:\\Castle', name: 'sams-place' });
  assert.deepEqual(lines, ['Files: C:\\Castle, D:\\Films', 'The rest of this computer: no', 'USB drives: no', 'From anywhere: castle.dogs.red/sams-place', 'Updates: automatic']);
});

test('a castle name comes from its shown name', () => {
  assert.deepEqual(castleName("Sam's Place"), { name: 'sams-place', problem: '' });
  assert.equal(castleName('ab').problem, 'Use at least 4 characters.');
  assert.equal(castleName('').problem, 'Name it');
  assert.equal(castleName('pair').problem, 'That name is reserved by Castle.');
});

test('calls to the box carry its token and say what went wrong', async () => {
  const seen = [];
  const api = boxApi({ url: 'http://127.0.0.1:8787', token: 'tok' }, async (url, init) => {
    seen.push([url, init.method, init.headers.Authorization, init.body]);
    if (url.endsWith('/bad')) return { ok: false, status: 400, json: async () => ({ error: 'no' }) };
    return { ok: true, status: 200, json: async () => ({ ok: true }) };
  });
  assert.deepEqual(await api.put('/setup', { setup: {} }), { ok: true });
  assert.deepEqual(seen[0], ['http://127.0.0.1:8787/api/v1/setup', 'PUT', 'Bearer tok', '{"setup":{}}']);
  await assert.rejects(api.get('/bad'), /no/);
  const down = boxApi({ url: 'x', token: '' }, async () => {
    throw new Error('refused');
  });
  await assert.rejects(down.get('/setup'), /not answering/);
});

test('waiting gives up after its time and goes on through errors', async () => {
  let t = 0;
  let asked = 0;
  const opts = { every: 10, within: 50, sleep: async (ms) => (t += ms), now: () => t };
  assert.equal(await waitFor(async () => ++asked === 3, opts), true);
  assert.equal(await waitFor(async () => { throw new Error('down'); }, opts), false);
});

test('the Health line says plainly what works', () => {
  const good = healthParts({
    health: { service: 'running', awake: true, wayIn: { on: true, serving: true } },
    pair: { state: 'paired', uplink: true, online: true },
    updates: { key: true, auto: true, ready: null },
  });
  assert.deepEqual(good.map((p) => p.text), ['Runs 24/7', 'Never sleeps', 'Online', 'Backup way in']);
  assert.ok(good.every((p) => p.ok));
  const bad = healthParts({ health: { service: 'missing', awake: false, wayIn: { on: false } }, pair: { state: 'paired', uplink: true, online: false }, updates: { key: false } });
  assert.deepEqual(bad.map((p) => [p.text, p.fix]), [['Runs only while signed in', 'service'], ['May sleep', 'awake'], ['castle.dogs.red can’t reach it', undefined], ['No backup way in', 'wayin'], ['Updates by hand', undefined]]);
  assert.deepEqual(healthParts({ updates: { key: true, auto: true, ready: { tag: 'box-12' } } }).map((p) => p.text), ['Update ready: box-12']);
  assert.deepEqual(healthParts({ health: { service: 'none', awake: null } }), [], 'Linux and macOS: nothing it cannot tell');
  assert.deepEqual(healthParts(), []);
});

test('public door listener readiness is counted in Health and keeps polling while settling', () => {
  // Listener listening + online = Online (settled).
  const ready = healthParts({ pair: { state: 'paired', uplink: true, listener: 'listening', online: true } });
  assert.deepEqual(ready, [{ ok: true, text: 'Online' }]);
  assert.equal(healthSettling({ health: { service: 'running' }, pair: { state: 'paired', uplink: true, listener: 'listening', online: true } }), false);

  // Listener failed: distinct failure message, never Online even if online were true, and not settling.
  const failed = healthParts({ pair: { state: 'paired', uplink: true, listener: 'failed', online: false } });
  assert.deepEqual(failed, [{ ok: false, text: 'Public door could not start' }]);
  assert.deepEqual(healthParts({ pair: { state: 'paired', uplink: true, listener: 'failed', online: true } }), [{ ok: false, text: 'Public door could not start' }]);
  assert.equal(healthSettling({ health: { service: 'running' }, pair: { state: 'paired', uplink: true, listener: 'failed', online: false } }), false);

  // Listener starting or restarting: not Online, keeps settling.
  assert.deepEqual(healthParts({ pair: { state: 'paired', uplink: true, listener: 'starting', online: false } }), [{ ok: false, text: 'Starting public door' }]);
  assert.equal(healthSettling({ health: { service: 'running' }, pair: { state: 'paired', uplink: true, listener: 'starting', online: false } }), true);
  assert.deepEqual(healthParts({ pair: { state: 'paired', restart: true } }), [{ ok: false, text: 'Restarting public door' }]);
  assert.equal(healthSettling({ health: { service: 'running' }, pair: { state: 'paired', restart: true } }), true);

  // Listener listening but uplink offline: distinct from listener failure, keeps settling briefly.
  assert.deepEqual(healthParts({ pair: { state: 'paired', uplink: true, listener: 'listening', online: false } }), [{ ok: false, text: 'castle.dogs.red can’t reach it' }]);
  assert.equal(healthSettling({ health: { service: 'running' }, pair: { state: 'paired', uplink: true, listener: 'listening', online: false } }), true);

  // Older boxes that do not send `listener` stay backward compatible.
  assert.deepEqual(healthParts({ pair: { state: 'paired', uplink: true, online: true } }), [{ ok: true, text: 'Online' }]);
  assert.deepEqual(healthParts({ pair: { state: 'paired', uplink: true, online: false } }), [{ ok: false, text: 'castle.dogs.red can’t reach it' }]);

  // Service starting or box momentarily unreachable while service runs: keeps settling.
  assert.equal(healthSettling({ health: { service: 'starting' }, pair: null }), true);
  assert.equal(healthSettling({ health: { service: 'running' }, pair: null }), true);
  assert.equal(healthSettling({ health: { service: 'stopped' }, pair: null }), false);
});

test('the backup way in goes install, sign in, serve', () => {
  assert.equal(wayInStep(null), 'install');
  assert.equal(wayInStep({ installed: true }), 'signin');
  assert.equal(wayInStep({ installed: true, busy: 'signing-in' }), 'wait');
  assert.equal(wayInStep({ installed: true, on: true }), 'serve');
  assert.equal(wayInStep({ installed: true, on: true, serving: true }), 'done');
});
