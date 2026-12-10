// node --test src/lib/upload-pieces.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { sendInPieces, isNoPieces, backoff } from './upload-pieces.js';

const bytes = (n) => new Blob([new Uint8Array(n).map((_, i) => i % 251)]);
const fail = (status, body = {}) => Object.assign(new Error(body.error || `Box error ${status}`), { status, body });
const ok = (value) => ({ json: async () => value });

/**
 * A box that takes pieces the way castled/src/parts.rs does. `trouble(n, at)` may break the
 * n-th piece: 'drop' (nothing arrives, the request fails), a number (that many bytes arrive,
 * then it breaks off).
 */
function fakeBox({ size, trouble = () => null, finishing = 0, missing = false } = {}) {
  const box = { got: 0, received: [], pieces: 0, starts: [], finishingLeft: finishing };
  box.call = async (path, init = {}) => {
    if (path === '/upload/parts/start') {
      if (missing) throw fail(404, { error: 'not found' });
      box.starts.push(JSON.parse(init.body));
      return ok({ id: 'abc', got: 0 });
    }
    const status = () => {
      if (box.got < size) return { got: box.got, size, finishing: false, done: false };
      if (box.finishingLeft > 0) {
        box.finishingLeft -= 1;
        return { got: box.got, size, finishing: true, done: false };
      }
      return { got: box.got, size, done: true, node: { id: 'Shared/film.mkv' } };
    };
    if (!init.method) return ok(status());
    const at = Number(new URL(path, 'http://x').searchParams.get('at'));
    box.pieces += 1;
    if (at !== box.got) throw fail(409, { error: 'send from where the box is', got: box.got });
    const piece = new Uint8Array(await init.body.arrayBuffer());
    const t = trouble(box.pieces, at);
    if (t === 'drop') throw new Error('The box did not answer');
    if (typeof t === 'number') {
      box.received.push(...piece.slice(0, t));
      box.got += t;
      throw fail(400, { error: 'the piece broke off', got: box.got });
    }
    box.received.push(...piece);
    box.got += piece.length;
    return ok(box.got === size ? status() : { got: box.got });
  };
  return box;
}

const quick = { wait: async () => {}, piece: 100 };

test('a file goes up piece by piece and lands whole', async () => {
  const file = bytes(350);
  const box = fakeBox({ size: 350 });
  const node = await sendInPieces({ call: box.call, file, start: { parent: 'Shared', name: 'film.mkv', size: 350, batch: 'b', batchName: 'Films', route: 'vault' }, ...quick });
  assert.deepEqual(node, { id: 'Shared/film.mkv' });
  assert.equal(box.pieces, 4);
  assert.deepEqual(box.received, [...new Uint8Array(await file.arrayBuffer())]);
  assert.deepEqual(box.starts[0], { parent: 'Shared', name: 'film.mkv', size: 350, batch: 'b', batchName: 'Films', route: 'vault' });
});

test('a piece that breaks off is sent again from where the box is', async () => {
  const file = bytes(300);
  const box = fakeBox({ size: 300, trouble: (n) => (n === 2 ? 40 : n === 3 ? 'drop' : null) });
  const node = await sendInPieces({ call: box.call, file, start: { size: 300 }, ...quick });
  assert.equal(node.id, 'Shared/film.mkv');
  assert.deepEqual(box.received, [...new Uint8Array(await file.arrayBuffer())]);
});

test('a file the box is still putting away is waited for', async () => {
  const box = fakeBox({ size: 50, finishing: 3 });
  const waits = [];
  const node = await sendInPieces({ call: box.call, file: bytes(50), start: { size: 50 }, piece: 100, finishingEvery: 7, wait: async (ms) => waits.push(ms) });
  assert.equal(node.id, 'Shared/film.mkv');
  assert.ok(waits.filter((ms) => ms === 7).length >= 2, `${waits}`);
});

test('it gives up after a few failed tries with nothing arriving', async () => {
  const box = fakeBox({ size: 300, trouble: () => 'drop' });
  const waits = [];
  await assert.rejects(sendInPieces({ call: box.call, file: bytes(300), start: { size: 300 }, piece: 100, tries: 3, wait: async (ms) => waits.push(ms) }), /did not answer/);
  assert.deepEqual(waits, [1000, 2000, 4000]);
});

test('an answer that sending again will not change ends it at once', async () => {
  const call = async (path) => {
    if (path === '/upload/parts/start') return ok({ id: 'abc', got: 0 });
    throw fail(422, { error: 'it arrived as 10 bytes, not 20' });
  };
  await assert.rejects(sendInPieces({ call, file: bytes(20), start: { size: 20 }, ...quick }), /not 20/);
});

test('an error the box reports for the upload ends it', async () => {
  const call = async (path, init = {}) => {
    if (path === '/upload/parts/start') return ok({ id: 'abc', got: 0 });
    if (init.method) throw fail(500, { error: 'storage error' });
    return ok({ got: 0, size: 20, error: 'the disk is full' });
  };
  await assert.rejects(sendInPieces({ call, file: bytes(20), start: { size: 20 }, ...quick }), /disk is full/);
});

test('a box too old for pieces is told apart', async () => {
  const box = fakeBox({ size: 10, missing: true });
  const err = await sendInPieces({ call: box.call, file: bytes(10), start: { size: 10 }, ...quick }).catch((e) => e);
  assert.ok(isNoPieces(err));
});

test('the wait between tries grows to at most 30 seconds', () => {
  assert.deepEqual([1, 2, 3, 6, 9].map(backoff), [1000, 2000, 4000, 30_000, 30_000]);
});
