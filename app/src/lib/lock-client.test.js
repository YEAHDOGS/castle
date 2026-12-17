// Lock's calls from the app: every one of the box's, the upload's exact framing, what each
// refusal means, and that a passphrase or recovery key is kept nowhere (lib/lock-client.js).

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { LOCK_ERRORS, LockError, MAX_UPLOAD_LINE, createLockClient, lockPath, toLockError, uploadBody, waitSeconds } from './lock-client.js';

const PASSPHRASE = 'correct horse battery staple 7!';
const RECOVERY = 'ABCD-EFGH-JKLM-NPQR-STVW-XYZ2';

const answer = (body, status = 200) => ({ status, ok: true, json: async () => body });
const refusal = (status, error) => Object.assign(new Error(error || `Box error ${status}`), { status, body: error ? { error } : null });

/** A box that notes every call and answers from `routes` ("POST /lock/list" -> body, or a function, or an Error to throw). */
function fakeBox(routes = {}) {
  const calls = [];
  return {
    url: 'https://castle.dogs.red/home/',
    calls,
    routes,
    async call(path, init = {}) {
      const method = init.method || 'GET';
      calls.push({ method, path, init });
      const found = routes[`${method} ${path}`];
      const said = typeof found === 'function' ? await found(init) : found;
      if (said instanceof Error) throw said;
      if (typeof Response !== 'undefined' && said instanceof Response) return said;
      return answer(said === undefined ? null : said, said === undefined ? 204 : 200);
    },
  };
}

const sent = (call) => JSON.parse(call.init.body);
const OPEN = { setUp: true, unlocked: true, retryAfterSecs: 0, recoveryFingerprint: 'ab12', idleLeftSecs: 600, longestLeftSecs: 3600, holds: { files: 2, folders: 1, bytes: 30 } };
const SHUT = { setUp: true, unlocked: false, retryAfterSecs: 0, recoveryFingerprint: 'ab12', idleLeftSecs: null, longestLeftSecs: null, holds: null };
const ITEMS = [
  { name: 'Papers', path: 'Papers', kind: 'folder', entryId: '', mime: '', size: 0, created: 1, modified: 2 },
  { name: 'will.pdf', path: 'will.pdf', kind: 'file', entryId: 'e1', mime: 'application/pdf', size: 30, created: 1, modified: 2 },
];

test('every call the box has for Lock, each as the box reads it', async () => {
  const box = fakeBox({
    'GET /lock': OPEN,
    'POST /lock/setup/begin': { pendingId: 'pend1', recoveryKey: RECOVERY, recoveryFingerprint: 'ab12', expiresInSecs: 600 },
    'POST /lock/unlock': OPEN,
    'POST /lock/list': ITEMS,
    'POST /lock/delete': { files: 3 },
    'POST /lock/verify': { files: 2, bytes: 30, damaged: [], strays: 0 },
    'POST /lock/ticket': { ticket: 'tkt_1', expiresInSecs: 120 },
    'PUT /lock/upload': { entryId: 'e9', size: 5, sha256: 'ab'.repeat(32) },
    'POST /lock/move-in': OPEN,
  });
  const lock = createLockClient({ box });

  assert.deepEqual(await lock.status(), OPEN);
  assert.deepEqual((await lock.beginSetup(PASSPHRASE)).recoveryKey, RECOVERY);
  assert.equal(await lock.confirmSetup('pend1', RECOVERY), undefined);
  assert.deepEqual(await lock.unlock(PASSPHRASE), OPEN);
  assert.equal(await lock.recover(RECOVERY, 'a new passphrase'), undefined);
  assert.deepEqual(await lock.list('Papers/'), ITEMS);
  assert.equal(await lock.mkdir('Papers/2026'), undefined);
  assert.deepEqual(await lock.upload('Papers/will.pdf', new Uint8Array([1, 2, 3, 4, 5]), { mime: 'application/pdf' }), { entryId: 'e9', size: 5, sha256: 'ab'.repeat(32) });
  assert.equal(await lock.rename('Papers/will.pdf', 'Papers/will-2026.pdf'), undefined);
  assert.deepEqual(await lock.delete('Papers/old'), { files: 3 });
  assert.deepEqual(await lock.verify(), { files: 2, bytes: 30, damaged: [], strays: 0 });
  assert.deepEqual(await lock.ticket('Papers/will.pdf'), { ticket: 'tkt_1', expiresInSecs: 120, url: 'https://castle.dogs.red/home/api/v1/lock/open/tkt_1' });
  assert.equal(await lock.close(), undefined);
  await lock.close({ all: true });
  assert.equal(await lock.change('4821', '7035'), undefined);
  assert.deepEqual(await lock.moveIn(), OPEN);

  const shape = box.calls.map((c) => `${c.method} ${c.path}`);
  assert.deepEqual(shape, [
    'GET /lock',
    'POST /lock/setup/begin',
    'POST /lock/setup/confirm',
    'POST /lock/unlock',
    'POST /lock/recover',
    'POST /lock/list',
    'POST /lock/mkdir',
    'PUT /lock/upload',
    'POST /lock/rename',
    'POST /lock/delete',
    'POST /lock/verify',
    'POST /lock/ticket',
    'POST /lock/close',
    'POST /lock/close',
    'POST /lock/change',
    'POST /lock/move-in',
  ]);
  const [, begin, confirm, unlock, recover, list, mkdir, , rename, del, verify, ticket, close, closeAll, change, moveIn] = box.calls;
  assert.deepEqual(sent(begin), { passphrase: PASSPHRASE });
  assert.deepEqual(sent(confirm), { pendingId: 'pend1', recoveryKey: RECOVERY });
  assert.deepEqual(sent(unlock), { passphrase: PASSPHRASE });
  assert.deepEqual(sent(recover), { recoveryKey: RECOVERY, passphrase: 'a new passphrase' });
  assert.deepEqual(sent(list), { path: 'Papers' });
  assert.deepEqual(sent(mkdir), { path: 'Papers/2026' });
  assert.deepEqual(sent(rename), { from: 'Papers/will.pdf', to: 'Papers/will-2026.pdf' });
  assert.deepEqual(sent(del), { path: 'Papers/old' });
  assert.deepEqual(sent(verify), {});
  assert.deepEqual(sent(ticket), { path: 'Papers/will.pdf' });
  assert.deepEqual(sent(close), { all: false });
  assert.deepEqual(sent(closeAll), { all: true });
  assert.deepEqual(sent(change), { passphrase: '4821', next: '7035' });
  assert.deepEqual(sent(moveIn), {});
  for (const call of box.calls.filter((c) => c.method === 'POST')) assert.equal(call.init.headers['Content-Type'], 'application/json');
  // No name, passphrase or key is ever in an address.
  for (const call of box.calls) assert.match(call.path, /^\/lock(\/(setup\/begin|setup\/confirm|unlock|recover|close|list|mkdir|rename|delete|verify|ticket|upload|change|move-in))?$/);
  assert.equal(lock.remove, lock.delete);
});

test('an upload is one line of JSON, a newline, then the file byte for byte', async () => {
  // A file with newlines, zero bytes and every byte value in it.
  const file = new Uint8Array(600);
  for (let i = 0; i < file.length; i += 1) file[i] = i % 256;
  file[0] = 0x0a;
  file[1] = 0x0a;
  const body = uploadBody('Papers/will.pdf', file, 'application/pdf');
  assert.ok(body instanceof Blob);
  assert.equal(body.type, 'application/octet-stream');
  const bytes = new Uint8Array(await body.arrayBuffer());
  const end = bytes.indexOf(0x0a);
  const line = new TextDecoder().decode(bytes.subarray(0, end));
  assert.equal(line, '{"path":"Papers/will.pdf","mime":"application/pdf"}');
  assert.deepEqual(JSON.parse(line), { path: 'Papers/will.pdf', mime: 'application/pdf' });
  assert.deepEqual(bytes.subarray(end + 1), file, 'nothing added, nothing changed, nothing after');
  assert.equal(bytes.length, end + 1 + file.length);

  // A name with a newline, a quote and other alphabets still makes one line.
  const odd = uploadBody('Notes/line one\nline "two" – ñ 文件.txt', 'hello');
  const oddBytes = new Uint8Array(await odd.arrayBuffer());
  const oddEnd = oddBytes.indexOf(0x0a);
  assert.deepEqual(JSON.parse(new TextDecoder().decode(oddBytes.subarray(0, oddEnd))), { path: 'Notes/line one\nline "two" – ñ 文件.txt', mime: '' });
  assert.equal(new TextDecoder().decode(oddBytes.subarray(oddEnd + 1)), 'hello');

  // Every kind of file the app has: a Blob (its own type is used when none is given), a buffer, a view.
  const blob = new Blob([new Uint8Array([9, 8, 7])], { type: 'image/png' });
  const fromBlob = new Uint8Array(await uploadBody('pic.png', blob).arrayBuffer());
  assert.equal(new TextDecoder().decode(fromBlob.subarray(0, fromBlob.indexOf(0x0a))), '{"path":"pic.png","mime":"image/png"}');
  assert.deepEqual([...fromBlob.subarray(fromBlob.indexOf(0x0a) + 1)], [9, 8, 7]);
  const fromBuffer = new Uint8Array(await uploadBody('a.bin', new Uint8Array([1, 2]).buffer).arrayBuffer());
  assert.deepEqual([...fromBuffer.subarray(fromBuffer.indexOf(0x0a) + 1)], [1, 2]);
  const view = new DataView(new Uint8Array([0, 5, 6, 0]).buffer, 1, 2);
  const fromView = new Uint8Array(await uploadBody('b.bin', view).arrayBuffer());
  assert.deepEqual([...fromView.subarray(fromView.indexOf(0x0a) + 1)], [5, 6], 'only the part the view is of');
  // An empty file is a file.
  const empty = new Uint8Array(await uploadBody('empty.txt', new Uint8Array(0)).arrayBuffer());
  assert.equal(empty[empty.length - 1], 0x0a);

  // What is not an upload is refused before anything is sent.
  for (const [path, data] of [['', file], [null, file], ['/', file], ['a.txt', null], ['a.txt', 42], ['a.txt', { size: 3 }], [`${'x'.repeat(MAX_UPLOAD_LINE)}.txt`, file]]) {
    assert.throws(() => uploadBody(path, data), (err) => err instanceof LockError && err.kind === 'bad-input', JSON.stringify(path).slice(0, 40));
  }
});

test('the upload call sends that body, with the name in no address and no header', async () => {
  const box = fakeBox({ 'PUT /lock/upload': { entryId: 'e9', size: 3, sha256: 'cd'.repeat(32) } });
  const lock = createLockClient({ box });
  const stop = new AbortController();
  const stored = await lock.upload('\\Tax\\2026 secret-return.pdf', new Uint8Array([7, 7, 7]), { mime: 'application/pdf', signal: stop.signal });
  assert.equal(stored.sha256, 'cd'.repeat(32));
  const [call] = box.calls;
  assert.equal(call.method, 'PUT');
  assert.equal(call.path, '/lock/upload');
  assert.deepEqual(call.init.headers, { 'Content-Type': 'application/octet-stream' });
  assert.equal(call.init.signal, stop.signal);
  assert.ok(!JSON.stringify([call.path, call.init.headers]).includes('secret-return'));
  const bytes = new Uint8Array(await call.init.body.arrayBuffer());
  assert.equal(new TextDecoder().decode(bytes.subarray(0, bytes.indexOf(0x0a))), '{"path":"Tax/2026 secret-return.pdf","mime":"application/pdf"}');
  assert.deepEqual([...bytes.subarray(bytes.indexOf(0x0a) + 1)], [7, 7, 7]);
});

test('paths in Lock are written one way', () => {
  assert.equal(lockPath(''), '');
  assert.equal(lockPath(undefined), '');
  assert.equal(lockPath(null), '');
  assert.equal(lockPath('/'), '');
  assert.equal(lockPath('/Papers//2026/./will.pdf/'), 'Papers/2026/will.pdf');
  assert.equal(lockPath('Papers\\2026\\will.pdf'), 'Papers/2026/will.pdf');
  // `..` is the box's to refuse: it is passed on as it is, never quietly turned into a place.
  assert.equal(lockPath('Papers/../x'), 'Papers/../x');
  assert.throws(() => lockPath(7), LockError);
  assert.throws(() => lockPath({}), LockError);
});

test('each refusal is told apart: 403, 423, 429 and the rest', async () => {
  assert.deepEqual({ ...LOCK_ERRORS }, { 400: 'bad-input', 403: 'forbidden', 404: 'not-found', 409: 'conflict', 410: 'setup-expired', 413: 'too-large', 416: 'range', 423: 'locked', 429: 'wait' });
  const cases = [
    [403, 'the passphrase is not right', 'forbidden'],
    [423, 'Lock is shut', 'locked'],
    [429, 'too many wrong passphrases: try again in 3 min', 'wait'],
    [409, 'Lock is set up already', 'conflict'],
    [410, 'that set-up ran out', 'setup-expired'],
    [404, 'not in Lock', 'not-found'],
    [400, 'a name cannot be empty', 'bad-input'],
    [500, 'the box could not read its disk', 'failed'],
    [502, '', 'failed'],
  ];
  for (const [status, words, kind] of cases) {
    const box = fakeBox({ 'POST /lock/unlock': refusal(status, words) });
    const lock = createLockClient({ box });
    await assert.rejects(lock.unlock(PASSPHRASE), (err) => {
      assert.ok(err instanceof LockError, String(status));
      assert.equal(err.kind, kind);
      assert.equal(err.status, status);
      assert.equal(err.message, words || 'Locked could not do that. Try again.', 'the box\'s own words, or plain ones');
      assert.ok(!err.message.includes(PASSPHRASE) && !JSON.stringify(err).includes(PASSPHRASE), 'what was typed is in no error');
      assert.equal(err.retryAfterSecs, status === 429 ? 180 : 0);
      return true;
    });
  }
  // Too many tries with no time said: a minute, never zero (the page must not hammer the box).
  assert.equal(toLockError(refusal(429, 'slow down')).retryAfterSecs, 60);
  assert.equal(waitSeconds('too many wrong passphrases: try again in 12 min'), 720);
  assert.equal(waitSeconds('nothing about time'), 0);
  assert.equal(waitSeconds(undefined), 0);
  // The app's own "signed out" and "cannot be reached" keep their meaning.
  assert.equal(toLockError(Object.assign(new Error('Signed out'), { signedOut: true, status: 401 })).kind, 'signed-out');
  assert.equal(toLockError(Object.assign(new Error('The box cannot be reached'), { unreachable: true })).kind, 'unreachable');
  assert.equal(toLockError(new Error('boom')).kind, 'failed');
  assert.equal(toLockError(null).kind, 'failed');
  const same = new LockError('locked');
  assert.equal(toLockError(same), same);
  assert.equal(same.message, 'Locked is shut. Open it with your PIN.');
  // Words from the box are bounded.
  assert.equal(toLockError(refusal(409, 'x'.repeat(5000))).message.length, 300);
});

test('a 423 wipes what Lock showed and tells the page, once per call', async () => {
  const locked = [];
  const box = fakeBox({ 'POST /lock/list': ITEMS, 'POST /lock/ticket': { ticket: 'tkt_1', expiresInSecs: 120 }, 'GET /lock': OPEN });
  const lock = createLockClient({ box, onLocked: (err) => locked.push(err.kind) });
  await lock.status();
  await lock.list('');
  await lock.ticket('will.pdf');
  assert.deepEqual(lock.remembered(), { status: OPEN, listings: 1, tickets: 1, pendingSetup: false });
  assert.deepEqual(lock.cachedList('/'), ITEMS);

  box.routes['POST /lock/list'] = refusal(423, 'Lock is shut');
  await assert.rejects(lock.list('Papers'), (err) => err.kind === 'locked');
  assert.deepEqual(locked, ['locked']);
  assert.deepEqual(lock.remembered(), { status: null, listings: 0, tickets: 0, pendingSetup: false });
  assert.equal(lock.cachedList(''), null);

  // 403 and 429 are not "shut": nothing is wiped, the page is not sent back to the passphrase.
  box.routes['POST /lock/list'] = ITEMS;
  await lock.list('');
  box.routes['POST /lock/mkdir'] = refusal(403, 'not yours');
  await assert.rejects(lock.mkdir('x'), (err) => err.kind === 'forbidden');
  box.routes['POST /lock/mkdir'] = refusal(429, 'try again in 1 min');
  await assert.rejects(lock.mkdir('x'), (err) => err.kind === 'wait' && err.retryAfterSecs === 60);
  assert.equal(lock.remembered().listings, 1);
  assert.deepEqual(locked, ['locked']);
  // Signed out of the app altogether: wiped too.
  box.routes['POST /lock/verify'] = Object.assign(new Error('Signed out'), { signedOut: true, status: 401 });
  await assert.rejects(lock.verify(), (err) => err.kind === 'signed-out');
  assert.equal(lock.remembered().listings, 0);
});

test('wipeMemory drops the listing, the tickets and the recovery key that was shown', async () => {
  const box = fakeBox({
    'GET /lock': OPEN,
    'POST /lock/setup/begin': { pendingId: 'pend1', recoveryKey: RECOVERY, recoveryFingerprint: 'ab12', expiresInSecs: 600 },
    'POST /lock/list': () => ITEMS.map((item) => ({ ...item })),
    'POST /lock/ticket': { ticket: 'tkt_1', expiresInSecs: 120 },
  });
  const lock = createLockClient({ box });
  await lock.status();
  await lock.beginSetup(PASSPHRASE);
  const shown = await lock.list('');
  await lock.list('Papers');
  await lock.ticket('will.pdf');
  assert.deepEqual(lock.remembered(), { status: OPEN, listings: 2, tickets: 1, pendingSetup: true });

  lock.wipeMemory();

  assert.deepEqual(lock.remembered(), { status: null, listings: 0, tickets: 0, pendingSetup: false });
  assert.equal(lock.cachedList(''), null);
  assert.equal(lock.cachedList('Papers'), null);
  assert.equal(shown.length, 2, 'the page\'s own copy is the page\'s to drop when it leaves');
  // Twice is the same, and a client that never held anything has nothing to wipe.
  lock.wipeMemory();
  createLockClient({ box }).wipeMemory();
});

test('what the client remembers never holds a passphrase or, after set-up, the recovery key', async () => {
  const box = fakeBox({
    'GET /lock': OPEN,
    'POST /lock/setup/begin': { pendingId: 'pend1', recoveryKey: RECOVERY, recoveryFingerprint: 'ab12', expiresInSecs: 600 },
    'POST /lock/unlock': OPEN,
    'POST /lock/list': ITEMS,
  });
  const lock = createLockClient({ box });
  await lock.beginSetup(PASSPHRASE);
  await lock.confirmSetup('pend1', RECOVERY);
  await lock.unlock(PASSPHRASE);
  await lock.recover(RECOVERY, PASSPHRASE);
  await lock.unlock(PASSPHRASE);
  await lock.list('');
  const all = JSON.stringify([lock.remembered(), lock.cachedList('')]);
  assert.ok(!all.includes(PASSPHRASE));
  assert.ok(!all.includes(RECOVERY));
  assert.equal(lock.remembered().pendingSetup, false, 'confirmed: what was shown once is forgotten');
  // The client itself has no field that could hold one.
  assert.ok(!Object.keys(lock).some((name) => /pass|recovery|secret|key/i.test(name)));
  assert.ok(!JSON.stringify(lock).includes(PASSPHRASE));
});

test('nothing of Lock ever touches localStorage or sessionStorage', async () => {
  const touched = [];
  const spy = (which) => new Proxy({}, { get: (_, name) => (...args) => void touched.push([which, String(name), ...args]) });
  const had = { localStorage: Object.getOwnPropertyDescriptor(globalThis, 'localStorage'), sessionStorage: Object.getOwnPropertyDescriptor(globalThis, 'sessionStorage') };
  Object.defineProperty(globalThis, 'localStorage', { value: spy('local'), configurable: true });
  Object.defineProperty(globalThis, 'sessionStorage', { value: spy('session'), configurable: true });
  try {
    const box = fakeBox({
      'GET /lock': OPEN,
      'POST /lock/setup/begin': { pendingId: 'pend1', recoveryKey: RECOVERY, recoveryFingerprint: 'ab12', expiresInSecs: 600 },
      'POST /lock/unlock': OPEN,
      'POST /lock/list': ITEMS,
      'POST /lock/ticket': { ticket: 'tkt_1', expiresInSecs: 120 },
      'POST /lock/delete': { files: 1 },
      'POST /lock/verify': { files: 1, bytes: 1, damaged: [], strays: 0 },
      'PUT /lock/upload': { entryId: 'e', size: 1, sha256: 'ab'.repeat(32) },
    });
    const lock = createLockClient({ box });
    await lock.status();
    await lock.beginSetup(PASSPHRASE);
    await lock.confirmSetup('pend1', RECOVERY);
    await lock.unlock(PASSPHRASE);
    await lock.recover(RECOVERY, PASSPHRASE);
    await lock.list('');
    await lock.mkdir('a');
    await lock.upload('a/b.txt', 'x');
    await lock.rename('a/b.txt', 'a/c.txt');
    await lock.ticket('a/c.txt');
    await lock.delete('a');
    await lock.verify();
    lock.wipeMemory();
    await lock.close({ all: true });
    box.routes['POST /lock/unlock'] = refusal(403, 'the passphrase is not right');
    await assert.rejects(lock.unlock(PASSPHRASE));
  } finally {
    for (const [name, was] of Object.entries(had)) {
      if (was) Object.defineProperty(globalThis, name, was);
      else delete globalThis[name];
    }
  }
  assert.deepEqual(touched, []);
});

test('shutting Lock forgets here first, even when the box cannot be told', async () => {
  const box = fakeBox({ 'POST /lock/list': ITEMS, 'POST /lock/close': Object.assign(new Error('The box cannot be reached'), { unreachable: true }) });
  const lock = createLockClient({ box });
  await lock.list('');
  await assert.rejects(lock.close(), (err) => err.kind === 'unreachable');
  assert.deepEqual(lock.remembered(), { status: null, listings: 0, tickets: 0, pendingSetup: false });
  // The box said it shut by itself: what was shown goes then too.
  box.routes['GET /lock'] = OPEN;
  await lock.status();
  await lock.list('');
  box.routes['GET /lock'] = SHUT;
  assert.deepEqual(await lock.status(), SHUT);
  assert.deepEqual(lock.remembered(), { status: SHUT, listings: 0, tickets: 0, pendingSetup: false });
});

test('a change inside Lock drops the listings and tickets that may no longer be so', async () => {
  const box = fakeBox({ 'POST /lock/list': ITEMS, 'POST /lock/ticket': { ticket: 'tkt_1', expiresInSecs: 120 }, 'POST /lock/delete': { files: 1 }, 'PUT /lock/upload': { entryId: 'e', size: 1, sha256: 'ab'.repeat(32) } });
  const lock = createLockClient({ box });
  for (const change of [() => lock.mkdir('New'), () => lock.rename('a', 'b'), () => lock.delete('a'), () => lock.upload('a.txt', 'x')]) {
    await lock.list('');
    await lock.ticket('will.pdf');
    assert.equal(lock.remembered().listings, 1);
    await change();
    assert.equal(lock.remembered().listings, 0);
    assert.equal(lock.remembered().tickets, 0);
    assert.equal(lock.cachedList(''), null);
  }
  // A change the box refused changed nothing, so nothing is dropped.
  await lock.list('');
  box.routes['POST /lock/mkdir'] = refusal(409, 'that name is taken');
  await assert.rejects(lock.mkdir('Papers'), (err) => err.kind === 'conflict');
  assert.equal(lock.remembered().listings, 1);
});

test('what is missing is refused before the box is asked', async () => {
  const box = fakeBox();
  const lock = createLockClient({ box });
  const bad = (act) => assert.rejects(act, (err) => err instanceof LockError && err.kind === 'bad-input');
  await bad(lock.beginSetup(''));
  await bad(lock.beginSetup(undefined));
  await bad(lock.unlock(null));
  await bad(lock.unlock(12345678));
  await bad(lock.confirmSetup('', RECOVERY));
  await bad(lock.confirmSetup('pend1', ''));
  await bad(lock.recover('', PASSPHRASE));
  await bad(lock.recover(RECOVERY, ''));
  await bad(lock.mkdir(''));
  await bad(lock.rename('a', ''));
  await bad(lock.delete(''));
  await bad(lock.delete('/'));
  await bad(lock.ticket(''));
  await bad(lock.upload('', 'x'));
  await bad(lock.upload('a.txt', undefined));
  await bad(lock.list(5));
  assert.equal(box.calls.length, 0);
  assert.throws(() => createLockClient({}), TypeError);
  assert.throws(() => createLockClient(), TypeError);
});

test('a ticket opens by its own address, with no name in it', async () => {
  const box = fakeBox({ 'POST /lock/ticket': { ticket: 'tk/t 1?x', expiresInSecs: 60 } });
  const lock = createLockClient({ box });
  const shown = await lock.ticket('Papers/secret will.pdf');
  assert.equal(shown.url, 'https://castle.dogs.red/home/api/v1/lock/open/tk%2Ft%201%3Fx');
  assert.ok(!shown.url.includes('secret'));
  assert.equal((await lock.ticket('Papers/secret will.pdf', { download: true })).url, 'https://castle.dogs.red/home/api/v1/lock/open/tk%2Ft%201%3Fx?download=true');
  assert.equal(lock.openUrl('abc'), 'https://castle.dogs.red/home/api/v1/lock/open/abc');
  box.routes['POST /lock/ticket'] = { expiresInSecs: 60 };
  await assert.rejects(lock.ticket('x'), (err) => err.kind === 'failed');
  // An answer that is not JSON is a failure, not a crash.
  box.call = async () => ({ json: async () => { throw new SyntaxError('Unexpected end'); } });
  await assert.rejects(lock.status(), (err) => err instanceof LockError && err.kind === 'failed');
});

test('openBlob fetches through box.call (sealed door channel) and wipeMemory revokes URLs', async () => {
  const created = [];
  const revoked = [];
  const origCreate = URL.createObjectURL;
  const origRevoke = URL.revokeObjectURL;
  URL.createObjectURL = (blob) => {
    const url = `blob:castle/${created.length + 1}:${blob.size}`;
    created.push(url);
    return url;
  };
  URL.revokeObjectURL = (url) => {
    revoked.push(url);
  };
  try {
    const box = fakeBox({
      'GET /lock/open/tkt%201': () => new Response('secret bytes', { status: 200, headers: { 'content-type': 'application/pdf' } }),
      'GET /lock/open/tkt%201?download=true': () => new Response('dl bytes', { status: 200, headers: { 'content-type': 'application/octet-stream' } }),
      'POST /lock/list': refusal(423, 'Lock is shut'),
    });
    const lock = createLockClient({ box });
    const inline = await lock.openBlob('tkt 1');
    assert.equal(inline.mime, 'application/pdf');
    assert.equal(inline.url, 'blob:castle/1:12');
    assert.equal(await inline.blob.text(), 'secret bytes');

    const saved = await lock.openBlob('tkt 1', { download: true });
    assert.equal(saved.mime, 'application/octet-stream');
    assert.equal(saved.url, 'blob:castle/2:8');

    assert.deepEqual(
      box.calls.map((c) => `${c.method} ${c.path}`),
      ['GET /lock/open/tkt%201', 'GET /lock/open/tkt%201?download=true'],
    );
    assert.deepEqual(revoked, []);

    lock.wipeMemory();
    assert.deepEqual(revoked, ['blob:castle/1:12', 'blob:castle/2:8']);

    const third = await lock.openBlob('tkt 1');
    assert.equal(third.url, 'blob:castle/3:12');
    await assert.rejects(lock.list(''), (err) => err.kind === 'locked');
    assert.deepEqual(revoked, ['blob:castle/1:12', 'blob:castle/2:8', 'blob:castle/3:12']);
    await assert.rejects(lock.openBlob(''), (err) => err instanceof LockError && err.kind === 'bad-input');
  } finally {
    URL.createObjectURL = origCreate;
    URL.revokeObjectURL = origRevoke;
  }
});

test('a bare "not found" from the box is said in words', async () => {
  const { toLockError } = await import('./lock-client.js');
  const said = toLockError(Object.assign(new Error('x'), { status: 404, body: { error: 'not found' } }));
  assert.equal(said.kind, 'not-found');
  assert.equal(said.message, 'That is not in Locked.');
});

/** A box whose answers wait until they are let go, so something can happen in between. */
function slowBox(routes) {
  const waiting = [];
  const box = fakeBox(Object.fromEntries(Object.entries(routes).map(([call, said]) => [call, () => new Promise((resolve) => waiting.push(() => resolve(said)))])));
  return { box, answerAll: () => waiting.splice(0).forEach((go) => go()) };
}
const NOTHING = { status: null, listings: 0, tickets: 0, pendingSetup: false };

test('an answer that comes after Lock was shut here is not kept', async () => {
  const items = ITEMS.map((item) => ({ ...item }));
  const { box, answerAll } = slowBox({
    'GET /lock': OPEN,
    'POST /lock/list': items,
    'POST /lock/ticket': { ticket: 'tkt_1', expiresInSecs: 120 },
    'POST /lock/setup/begin': { pendingId: 'pend1', recoveryKey: RECOVERY, recoveryFingerprint: 'ab12', expiresInSecs: 600 },
    'POST /lock/unlock': OPEN,
    'POST /lock/move-in': OPEN,
  });
  const lock = createLockClient({ box });
  const shut = (err) => err instanceof LockError && err.kind === 'locked';
  // Names, and "it is open", are refused: the page must not go back to showing them.
  const refused = [assert.rejects(lock.list(''), shut), assert.rejects(lock.status(), shut)];
  // These are the caller's to have or let go; nothing of them stays here.
  const handed = [lock.ticket('will.pdf'), lock.beginSetup(PASSPHRASE), lock.unlock(PASSPHRASE), lock.moveIn()];
  lock.wipeMemory();
  answerAll();
  await Promise.all([...refused, ...handed]);
  assert.deepEqual(lock.remembered(), NOTHING);
  assert.equal(lock.cachedList(''), null);
  assert.equal(items.length, 0, 'the names that came too late are dropped');

  // Asked after it: kept as ever.
  const again = lock.ticket('will.pdf');
  answerAll();
  await again;
  assert.equal(lock.remembered().tickets, 1);
});

test('a late "it is shut" is still an answer, and is not kept either', async () => {
  const { box, answerAll } = slowBox({ 'GET /lock': SHUT });
  const lock = createLockClient({ box });
  const asked = lock.status();
  lock.wipeMemory();
  answerAll();
  assert.deepEqual(await asked, SHUT);
  assert.deepEqual(lock.remembered(), NOTHING);
});

test('no file opened in Lock keeps an address after it shut', async () => {
  const live = new Set();
  let made = 0;
  const { createObjectURL, revokeObjectURL } = URL;
  URL.createObjectURL = () => {
    made += 1;
    live.add(`blob:castle/${made}`);
    return `blob:castle/${made}`;
  };
  URL.revokeObjectURL = (url) => void live.delete(url);
  try {
    // It shut by itself after a change had dropped the listings and tickets.
    const box = fakeBox({ 'GET /lock/open/t1': () => new Response('synthetic'), 'GET /lock': SHUT });
    const lock = createLockClient({ box });
    await lock.openBlob('t1');
    await lock.mkdir('New');
    assert.equal(live.size, 1);
    await lock.status();
    assert.equal(live.size, 0);
    assert.deepEqual(lock.remembered().status, SHUT);

    // It was shut while the file was on its way: whoever asked has the bytes, with no address.
    const slow = slowBox({ 'GET /lock/open/t1': new Response('synthetic') });
    const other = createLockClient({ box: slow.box });
    const opening = other.openBlob('t1');
    other.wipeMemory();
    slow.answerAll();
    const late = await opening;
    assert.equal(late.url, '');
    assert.equal(await late.blob.text(), 'synthetic');
    assert.equal(live.size, 0);
  } finally {
    Object.assign(URL, { createObjectURL, revokeObjectURL });
  }
});
