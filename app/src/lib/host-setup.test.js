// node --test src/lib/host-setup.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { recommendDrive, castleFolderOn, startingSetup, flip, isOn, summary, castleName, boxApi, waitFor, isSystemDrive } from './host-setup.js';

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
