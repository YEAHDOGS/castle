import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Frames, KIND, videoCodec, post, merge, Sender, NOTHING, BIT, MAX_PADS, padOf, dpadBits, stickAt, fromControls, fromGamepad, fromKeys, takesKey, MENU_CHORD, Beat } from './arcade-stream.js';

const frame = (kind, flags, stamp, data) => {
  const out = new Uint8Array(10 + data.length);
  const view = new DataView(out.buffer);
  view.setUint8(0, kind);
  view.setUint8(1, flags);
  view.setUint32(2, data.length);
  view.setUint32(6, stamp);
  out.set(data, 10);
  return out;
};
const held = (...names) => ({ buttons: names.reduce((all, name) => all | (1 << BIT[name]), 0), sticks: [0, 0, 0, 0] });

test('frames come out whole however the network cut them', () => {
  const all = [...frame(KIND.PICTURE, 1, 0x01020304, [9, 8, 7]), ...frame(KIND.STATE, 0, 5, []), ...frame(KIND.SOUND, 0, 6, [1])];
  for (const size of [1, 7, 11, all.length]) {
    const frames = new Frames();
    const got = [];
    for (let at = 0; at < all.length; at += size) got.push(...frames.push(new Uint8Array(all.slice(at, at + size))).map((f) => [f.kind, f.key, f.stamp, ...f.data]));
    assert.deepEqual(got, [[KIND.PICTURE, true, 0x01020304, 9, 8, 7], [KIND.STATE, false, 5], [KIND.SOUND, false, 6, 1]], `pieces of ${size}`);
  }
  assert.throws(() => new Frames().push(new Uint8Array([3, 0, 0xff, 0, 0, 0, 0, 0, 0, 0])));
});

test('the decoder is told the kind of H.264', () => {
  assert.equal(videoCodec(new Uint8Array([1, 0x4d, 0x40, 0x0a, 0xff])), 'avc1.4d400a');
});

// The same bytes castled/src/arcade_stream/wire.rs reads.
test('a post is the bytes the castle reads', () => {
  const body = post(256, [{ seq: 7, buttons: 0x0110, sticks: [1, -1, 0, -1 / 32767] }]);
  assert.deepEqual([...body], [1, 0, 0, 1, 0, 1, 0, 0, 0, 7, 0x01, 0x10, 0x7f, 0xff, 0x80, 0x01, 0, 0, 0xff, 0xff]);
});

/** A sender with a clock and a line the test moves. */
function line(gap = 25) {
  const at = { now: 0, posts: [], timers: [], lost: [] };
  const sender = new Sender({
    gap,
    send: (body) => new Promise((resolve, reject) => at.posts.push({ seqs: seqs(body), stamp: new DataView(body.buffer).getUint32(1), resolve, reject })),
    lost: (err) => at.lost.push(err),
    now: () => at.now,
    later: (fn, ms) => at.timers.push({ fn, when: at.now + ms }),
  });
  at.pass = async (ms) => {
    at.now += ms;
    const due = at.timers.filter((t) => t.when <= at.now);
    at.timers = at.timers.filter((t) => t.when > at.now);
    due.forEach((t) => t.fn());
    await new Promise(setImmediate);
  };
  return { sender, at };
}
function seqs(body) {
  const view = new DataView(body.buffer);
  return Array.from({ length: view.getUint8(5) }, (_, i) => view.getUint32(6 + i * 14));
}

test('the first press leaves at once, and a tap on its heels is not lost', async () => {
  const { sender, at } = line();
  sender.hold(held('a'));
  assert.deepEqual(at.posts[0].seqs, [1]);
  sender.hold(held('a')); // nothing new
  at.now = 5;
  sender.hold(held('a', 'b'));
  sender.hold(held('a'));
  assert.equal(at.posts.length, 1, 'not a post for each');
  await at.pass(25);
  assert.deepEqual(at.posts[1].seqs, [1, 2, 3], 'with the one the castle has not said it got');
  at.posts[1].resolve();
  at.posts[0].resolve();
  await at.pass(0);
  sender.hold(held());
  await at.pass(25);
  assert.deepEqual(at.posts[2].seqs, [4]);
  assert.equal(sender.echo(4), 0);
  assert.equal(sender.echo(3), null, 'older ones no longer matter');
});

test('a stick on the move sends where it is, not where it was', async () => {
  const { sender, at } = line();
  const stick = (x) => ({ buttons: 0, sticks: [x, 0, 0, 0] });
  sender.hold(stick(0.1));
  at.posts[0].resolve();
  await at.pass(1);
  for (const x of [0.2, 0.3, 0.4]) sender.hold(stick(x));
  await at.pass(25);
  assert.deepEqual(at.posts[1].seqs, [4]);
});

test('what a broken line lost goes again, and no more than three are under way', async () => {
  const { sender, at } = line();
  sender.hold(held('a'));
  at.posts[0].reject(new Error('gone'));
  await at.pass(30);
  assert.equal(at.lost.length, 1);
  assert.deepEqual(at.posts[1].seqs, [1]);
  for (const name of ['b', 'x', 'y', 'l']) {
    sender.hold(held(name));
    await at.pass(30);
  }
  assert.equal(at.posts.length, 4, 'one answered, three under way');
  at.posts[1].resolve();
  await at.pass(30);
  assert.equal(at.posts.length, 5);
  for (let i = 0; i < 100; i++) sender.hold(held(i % 2 ? 'a' : 'b'));
  at.posts[2].resolve();
  await at.pass(30);
  assert.ok(at.posts.at(-1).seqs.length <= MAX_PADS);
});

test('the castle hears which picture came last even when nothing is pressed', () => {
  const { sender, at } = line();
  sender.stamp = 40;
  sender.tick();
  assert.deepEqual(at.posts.map((p) => [p.stamp, p.seqs.length]), [[40, 0]]);
  at.now = 600;
  sender.tick();
  assert.equal(at.posts.length, 1, 'nothing new to say');
  sender.stamp = 41;
  sender.tick();
  assert.equal(at.posts.length, 2);
  sender.close();
  at.now = 1200;
  sender.stamp = 50;
  sender.tick();
  assert.equal(at.posts.length, 2);
});

test('each console has its own pad', () => {
  const nes = padOf('Nintendo - Nintendo Entertainment System');
  assert.deepEqual([nes.face.map((k) => k.label), nes.stick, nes.stick2, nes.left], [['B', 'A'], false, false, []]);
  const ps2 = padOf('Sony - PlayStation 2');
  assert.ok(ps2.stick && ps2.stick2 && ps2.left.length === 2 && ps2.right.length === 2);
  assert.equal(ps2.face.find((k) => k.label === '✕').bit, BIT.b);
  for (const system of ['Nintendo - Nintendo 64', 'Nintendo - GameCube', 'Sega - Mega Drive - Genesis', 'Nintendo - Wii', 'Nintendo - Nintendo DS']) {
    const pad = padOf(system);
    const places = pad.face.map((k) => k.at.join());
    assert.equal(new Set(places).size, places.length, `${system}: one button in each place`);
    const bits = [...pad.face, ...pad.left, ...pad.right, ...pad.middle].filter((k) => !k.stick).map((k) => k.bit);
    assert.equal(new Set(bits).size, bits.length, `${system}: each button once`);
  }
});

test('a thumb on the cross, and on a stick', () => {
  assert.equal(dpadBits(0.1, -0.1), 0);
  assert.equal(dpadBits(0.8, 0.1), 1 << BIT.right);
  assert.equal(dpadBits(-0.6, -0.5), (1 << BIT.left) | (1 << BIT.up));
  assert.deepEqual(stickAt(0.05, 0.05), [0, 0]);
  assert.deepEqual(stickAt(0, -3), [0, -1], 'past the edge is the edge');
  const [x, y] = stickAt(5, 5);
  assert.ok(Math.abs(Math.hypot(x, y) - 1) < 0.02, 'the gate is round');
});

test('fingers, a controller and the keyboard make the same states', () => {
  const n64 = padOf('Nintendo - Nintendo 64');
  const c = n64.face.find((k) => k.label === 'C▲');
  assert.deepEqual(fromControls([c, n64.middle[0]], 1 << BIT.up, [0.5, 0]), { buttons: (1 << BIT.start) | (1 << BIT.up), sticks: [0.5, 0, 0, -1] });
  const buttons = Array.from({ length: 17 }, () => ({ pressed: false, value: 0 }));
  buttons[0] = { pressed: true, value: 1 };
  buttons[7] = { pressed: false, value: 0.6 };
  assert.deepEqual(fromGamepad({ buttons, axes: [0, 1, 0.02, 0] }), { buttons: (1 << BIT.b) | (1 << BIT.r2), sticks: [0, 1, 0, 0] });
  assert.deepEqual(fromKeys(['ArrowUp', 'KeyZ']), held('up', 'b'));
  assert.deepEqual(fromKeys(['ArrowUp', 'KeyT', 'KeyL'], true), { buttons: 1 << BIT.up, sticks: [0, -1, 1, 0] });
  assert.ok(takesKey('Enter') && !takesKey('Escape') && !takesKey('F5') && !takesKey('constructor'));
  const both = merge(held('a'), { buttons: 2, sticks: [0.2, 0, 0, 0] }, { buttons: 0, sticks: [-1, 0, 0, 0.5] }, null);
  assert.deepEqual(both, { buttons: (1 << BIT.a) | 2, sticks: [-1, 0, 0, 0.5] });
  assert.equal(held('select', 'start').buttons, MENU_CHORD);
  assert.deepEqual(merge(), { ...NOTHING, sticks: [0, 0, 0, 0] });
});

test('sound runs on without gaps, and does not fall further and further behind', () => {
  const beat = new Beat();
  assert.equal(beat.at(1, 0.01), 1 + Beat.LEAD);
  assert.ok(Math.abs(beat.at(1.01, 0.01) - 1.06) < 1e-9, 'straight after the last');
  assert.equal(beat.at(2, 0.01), 2 + Beat.LEAD, 'after running out it starts a little ahead again');
  // A burst after a stall: what would play much later is left out.
  let kept = 0;
  for (let i = 0; i < 50; i++) if (beat.at(2, 0.01) !== null) kept++;
  assert.ok(kept >= 9 && kept <= 12, `${kept}`);
});
