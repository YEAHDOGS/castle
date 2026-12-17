// The player's side of AMR (lib/amr/play.js): which files it is for, and the WAV it hands on.
import test from 'node:test';
import assert from 'node:assert/strict';
import { isAmrMime, wavOf } from './play.js';

test('AMR is told by the type the box gives it', () => {
  for (const mime of ['audio/amr', 'audio/AMR', 'audio/amr-wb', 'audio/amr; codecs=x']) assert.ok(isAmrMime(mime), mime);
  for (const mime of ['audio/mpeg', 'audio/mp4', 'audio/amrx', 'video/3gpp', '', null, undefined]) assert.ok(!isAmrMime(mime), String(mime));
});

test('decoded sound becomes a WAV file every player reads', async () => {
  const wav = wavOf(new Float32Array([0, 1, -1, 0.5, 2, -2]), 8000);
  assert.equal(wav.type, 'audio/wav');
  const view = new DataView(await wav.arrayBuffer());
  const word = (at) => String.fromCharCode(...[0, 1, 2, 3].map((i) => view.getUint8(at + i)));
  assert.deepEqual([word(0), word(8), word(12), word(36)], ['RIFF', 'WAVE', 'fmt ', 'data']);
  assert.equal(view.byteLength, 44 + 12);
  assert.deepEqual([view.getUint32(4, true), view.getUint16(20, true), view.getUint16(22, true), view.getUint32(24, true), view.getUint32(28, true), view.getUint16(34, true), view.getUint32(40, true)], [48, 1, 1, 8000, 16000, 16, 12]);
  // Too loud is cut to the loudest there is, never wrapped round.
  assert.deepEqual([0, 1, 2, 3, 4, 5].map((i) => view.getInt16(44 + 2 * i, true)), [0, 32767, -32767, 16384, 32767, -32767]);
});
