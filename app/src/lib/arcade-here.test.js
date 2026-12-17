import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { piecesOf, patiently, fetchSet, sendSaves, fetchSaves, playHere, planFor, playableAlone, gameOf, saveName, isHere, isSpent, isStopped, isUnreachable } from './arcade-here.js';

const CASTLE = 'c'.repeat(32);
const KEY = 'a'.repeat(32);
const SYSTEM = 'Nintendo - Game Boy Advance';
const sha = (bytes) => createHash('sha256').update(bytes).digest('hex');
const bytesOf = (text) => new TextEncoder().encode(text);
const refuse = (status, error = 'no') => Object.assign(new Error(error), { status, body: { error } });
const offline = () => Object.assign(new Error('unreachable'), { unreachable: true });
const wait = async () => {};

/** A castle with made-up files: sets by id, each a list of [path, text]. */
function fakeBox(sets, saves = {}) {
  const run = (id) => bytesOf(sets[id].map(([, text]) => text).join(''));
  const versions = new Map(Object.values(saves).map((text) => [sha(bytesOf(text)), bytesOf(text)]));
  const box = {
    stamp: 'one',
    asked: [],
    drive: { ...saves },
    versions,
    trouble: null, // (what) => throws, to break a call
    async arcadeHereFiles(id, stamp) {
      box.trouble?.('files', id);
      if (stamp !== box.stamp) throw refuse(412);
      return { stamp, files: sets[id].map(([path, text]) => ({ path, size: bytesOf(text).length, modified: 1 })) };
    },
    async arcadeHerePiece(id, stamp, at, size) {
      box.asked.push([id, at, size]);
      box.trouble?.('piece', id, at);
      if (stamp !== box.stamp) throw refuse(412);
      const bytes = run(id).slice(at, at + size);
      return { bytes, hash: sha(bytes) };
    },
    async arcadeHereSave(hash) {
      return { bytes: versions.get(hash) };
    },
    async arcadeHereSavePut({ place, hash, base, replace }, bytes) {
      box.trouble?.('put', place);
      assert.equal(sha(bytes), hash);
      versions.set(hash, bytes);
      const now = place in box.drive ? sha(bytesOf(box.drive[place])) : '';
      if (now === hash) return { kept: 'same' };
      if (now !== base && !replace) return { kept: 'aside' };
      box.drive[place] = new TextDecoder().decode(bytes);
      return { kept: 'current' };
    },
    async arcadeHerePlan(system, game) {
      box.trouble?.('plan');
      if (game !== 3) throw refuse(409, 'no such game');
      return box.planNow();
    },
    async arcadeGames() {
      return [{ id: 1, title: 'Another' }, { id: 3, title: 'Small Game' }];
    },
    planNow: () => ({
      castle: CASTLE, system: SYSTEM, title: 'Small Game', label: '', emulator: 'retroarch', core: 'mgba', key: KEY, rom: 'Small Game.gba',
      sets: Object.keys(sets).map((id) => ({ id, kind: id.split(':')[0], name: id, stamp: box.stamp, bytes: run(id).length, files: sets[id].length })),
      saves: Object.entries(box.drive).map(([place, text]) => ({ place, kind: 'battery', hash: sha(bytesOf(text)) })),
    }),
  };
  return box;
}

/** The desktop app's half, kept in memory (app/src-tauri/src/arcade_here.rs does it on disk). */
function fakeLaptop() {
  const slots = new Map();
  const saves = new Map(); // place -> { text, base }
  const laptop = {
    slots,
    saves_: saves,
    played: [],
    damage: 0,
    async state() {
      return { kept: [...slots.values()].map(({ about, whole }) => ({ ...about, whole })) };
    },
    async begin(castle, about, files) {
      assert.equal(castle, CASTLE);
      const slot = about.kind === 'game' ? `game-${about.key}` : about.kind === 'core' ? `core-${about.core}` : `${about.kind}-${about.emulator}`;
      const bytes = files.reduce((n, f) => n + f.size, 0);
      assert.equal(bytes, about.bytes);
      const own = slots.get(slot)?.about.stamp === about.stamp ? slots.get(slot) : { about, whole: false, got: [], at: 0 };
      slots.set(slot, own);
      return { slot, have: own.at, bytes, runs: own.at < bytes ? [[own.at, bytes]] : [] };
    },
    async piece(castle, slot, at, hash, bytes) {
      const own = slots.get(slot);
      assert.equal(at, own.at, 'in order');
      if (laptop.damage-- > 0) throw 'a piece did not arrive as the castle sent it';
      assert.equal(sha(bytes), hash);
      own.got.push(...bytes);
      own.at += bytes.length;
      return own.at;
    },
    async finish(castle, slot) {
      const own = slots.get(slot);
      assert.equal(own.at, own.about.bytes);
      own.whole = true;
    },
    async saves(castle, emulator) {
      if (emulator !== 'retroarch') return [];
      return [...saves].map(([place, { text, base }]) => ({ emulator, place, hash: sha(bytesOf(text)), base, changed: sha(bytesOf(text)) !== base }));
    },
    async saveRead(castle, emulator, place) {
      return bytesOf(saves.get(place).text);
    },
    async savePut(castle, emulator, place, hash, bytes) {
      saves.set(place, { text: new TextDecoder().decode(bytes), base: hash });
    },
    async saveSent(castle, emulator, place, hash) {
      saves.get(place).base = hash;
    },
    async play(...args) {
      laptop.played.push(args);
    },
    text: (slot) => new TextDecoder().decode(new Uint8Array(slots.get(slot).got)),
  };
  return laptop;
}

const SETS = { 'emulator:retroarch': [['retroarch.exe', 'the program'], ['info/a', 'b']], 'core:mgba': [['cores/mgba_libretro.dll', 'core']], [`game:${SYSTEM}:3:0`]: [['Small Game.gba', 'abcdefghijklmnopqrstuvwxyz']] };
const PLACE = 'saves/mGBA/Small Game.srm';

test('runs are cut into pieces', () => {
  assert.deepEqual(piecesOf([[0, 10], [20, 23]], 4), [{ at: 0, size: 4 }, { at: 4, size: 4 }, { at: 8, size: 2 }, { at: 20, size: 3 }]);
  assert.deepEqual(piecesOf([], 4), []);
});

test('a castle out of reach is asked again, one that refuses is not', async () => {
  let asked = 0;
  assert.equal(await patiently(async () => { if (++asked < 4) throw offline(); return 'here'; }, { wait }), 'here');
  for (const err of [refuse(403), refuse(412), Object.assign(refuse(429, "This castle has used today's share. It opens again tomorrow."))]) {
    asked = 0;
    await assert.rejects(patiently(async () => { asked += 1; throw err; }, { wait }), (e) => e === err);
    assert.equal(asked, 1, String(err.status));
  }
  asked = 0;
  await assert.rejects(patiently(async () => { asked += 1; throw refuse(429, 'too many requests'); }, { wait, tries: 3 }));
  assert.equal(asked, 4);
  assert.ok(isSpent(refuse(429, "This castle has used today's share.")) && !isSpent(refuse(429, 'slow down')) && isUnreachable(offline()));
});

test('a try that goes quiet is given up on and asked again', async () => {
  let asked = 0;
  const answer = await patiently((signal) => (++asked > 1 ? 'here' : new Promise((_, no) => signal.addEventListener('abort', () => no(new Error('quiet'))))), { wait, ms: 20 });
  assert.equal(answer, 'here');
});

test('play here fetches everything once, in order, and starts the game', async () => {
  const box = fakeBox(SETS, { [PLACE]: 'the castle save' });
  const laptop = fakeLaptop();
  const steps = [];
  const play = () => playHere({ box, laptop, plan: () => box.arcadeHerePlan(SYSTEM, 3), on: (s) => steps.push(s), piece: 5, wait });
  await play();
  assert.equal(laptop.text('emulator-retroarch'), 'the programb');
  assert.equal(laptop.text(`game-${KEY}`), 'abcdefghijklmnopqrstuvwxyz');
  assert.equal(laptop.saves_.get(PLACE).text, 'the castle save');
  assert.deepEqual(laptop.played, [[CASTLE, 'retroarch', 'mgba', KEY]]);
  const fetching = steps.filter((s) => s.step === 'fetching');
  assert.deepEqual([fetching[0].have, fetching.at(-1).have, fetching.at(-1).bytes], [0, 42, 42]);
  assert.ok(fetching.every((s, i) => !i || s.have >= fetching[i - 1].have));
  assert.equal(steps.at(-1).step, 'starting');

  box.asked = [];
  await play();
  assert.deepEqual(box.asked, [], 'nothing is fetched twice');
});

test('a fetch that breaks off carries on from there', async () => {
  const box = fakeBox(SETS);
  const laptop = fakeLaptop();
  box.trouble = (what, id, at) => { if (what === 'piece' && id.startsWith('game') && at >= 10) throw offline(); };
  const play = () => playHere({ box, laptop, plan: () => box.arcadeHerePlan(SYSTEM, 3), piece: 5, wait, tries: 2 });
  await assert.rejects(play(), isUnreachable);
  assert.equal(laptop.text(`game-${KEY}`), 'abcdefghij');
  assert.equal(laptop.played.length, 0);
  box.trouble = null;
  box.asked = [];
  await play();
  assert.deepEqual(box.asked[0], [`game:${SYSTEM}:3:0`, 10, 5]);
  assert.equal(laptop.text(`game-${KEY}`), 'abcdefghijklmnopqrstuvwxyz');
});

test('a damaged piece is fetched again, and one that stays damaged ends it', async () => {
  const box = fakeBox(SETS);
  const laptop = fakeLaptop();
  const about = { kind: 'core', emulator: 'retroarch', core: 'mgba', id: 'core:mgba', stamp: 'one', bytes: 4 };
  laptop.damage = 2;
  await fetchSet({ box, laptop, castle: CASTLE, about, wait });
  assert.equal(laptop.text('core-mgba'), 'core');
  laptop.slots.clear();
  laptop.damage = 99;
  await assert.rejects(fetchSet({ box, laptop, castle: CASTLE, about, wait }), (e) => /did not arrive/.test(e));
});

test('stop stops, and leaves what is there', async () => {
  const box = fakeBox(SETS);
  const laptop = fakeLaptop();
  const stop = new AbortController();
  const about = { kind: 'game', emulator: 'retroarch', key: KEY, id: `game:${SYSTEM}:3:0`, stamp: 'one', bytes: 26 };
  await assert.rejects(fetchSet({ box, laptop, castle: CASTLE, about, piece: 5, wait, signal: stop.signal, onHave: (have) => { if (have >= 10) stop.abort(); } }), isStopped);
  assert.equal(laptop.text(`game-${KEY}`), 'abcdefghij');
});

test('files that changed on the castle midway are planned again', async () => {
  const box = fakeBox(SETS);
  const laptop = fakeLaptop();
  let plans = 0;
  const plan = async () => {
    const now = box.planNow();
    if (++plans === 1) box.stamp = 'two';
    return now;
  };
  await playHere({ box, laptop, plan, wait });
  assert.equal(plans, 3);
  assert.equal(laptop.played.length, 1);
});

test('a save played here goes back as the newest', async () => {
  const box = fakeBox(SETS, { [PLACE]: 'one' });
  const laptop = fakeLaptop();
  laptop.saves_.set(PLACE, { text: 'two', base: sha(bytesOf('one')) });
  laptop.saves_.set('states/mGBA/Small Game.state1', { text: 'new', base: '' });
  const done = await sendSaves({ box, laptop, castle: CASTLE, choose: () => assert.fail('nothing to choose'), wait });
  assert.deepEqual(done, { sent: 2, aside: 0, refused: [] });
  assert.equal(box.drive[PLACE], 'two');
  assert.ok((await laptop.saves(CASTLE, 'retroarch')).every((s) => !s.changed));
});

test('when both changed, both are kept and the person chooses', async () => {
  for (const [mine, plays] of [[true, 'laptop'], [false, 'castle']]) {
    const box = fakeBox(SETS, { [PLACE]: 'castle' });
    const laptop = fakeLaptop();
    laptop.saves_.set(PLACE, { text: 'laptop', base: sha(bytesOf('older')) });
    const asked = [];
    await playHere({ box, laptop, plan: () => box.arcadeHerePlan(SYSTEM, 3), choose: async (save) => { asked.push(save.place); return mine; }, wait });
    assert.deepEqual(asked, [PLACE]);
    assert.equal(box.drive[PLACE], plays);
    assert.equal(laptop.saves_.get(PLACE).text, plays);
    assert.ok(box.versions.has(sha(bytesOf('laptop'))) && box.versions.has(sha(bytesOf('castle'))));
  }
});

test('a save the castle will not take stays here, and the rest still go', async () => {
  const box = fakeBox(SETS, { [PLACE]: 'castle' });
  const laptop = fakeLaptop();
  laptop.saves_.set(PLACE, { text: 'laptop', base: 'x' });
  laptop.saves_.set('saves/mGBA/Other.srm', { text: 'other', base: '' });
  box.trouble = (what, place) => { if (what === 'put' && place === PLACE) throw refuse(409, 'not a save this castle keeps'); };
  const done = await sendSaves({ box, laptop, castle: CASTLE, wait });
  assert.equal(done.sent, 1);
  assert.equal(done.refused[0].save.place, PLACE);
  await fetchSaves({ box, laptop, plan: box.planNow(), wait });
  assert.equal(laptop.saves_.get(PLACE).text, 'laptop');
  box.trouble = () => { throw offline(); };
  await assert.rejects(sendSaves({ box, laptop, castle: CASTLE, wait, tries: 1 }), isUnreachable);
});

test('a kept game is found again after its number moved', async () => {
  const box = fakeBox(SETS);
  const kept = { id: `game:${SYSTEM}:1:0`, key: KEY, title: 'Small Game' };
  assert.equal((await planFor({ box, kept, wait })).key, KEY);
  assert.equal(await planFor({ box, kept: { ...kept, key: 'b'.repeat(32) }, wait }), null);
  assert.deepEqual(gameOf('game:Odd: name:12:1'), { system: 'Odd: name', game: 12, disc: 1 });
});

test('a game plays without the castle only with all it needs', () => {
  const game = { kind: 'game', key: KEY, emulator: 'retroarch', core: 'mgba', whole: true, bytes: 5 };
  const emulator = { kind: 'emulator', emulator: 'retroarch', whole: true };
  const core = { kind: 'core', emulator: 'retroarch', core: 'mgba', whole: true };
  const any = (k) => k.key === KEY;
  assert.equal(playableAlone([game, emulator, core], any), game);
  assert.equal(playableAlone([game, emulator], any), null);
  assert.equal(playableAlone([{ ...game, whole: false }, emulator, core], any), null);
  const plan = { key: KEY, emulator: 'retroarch', core: 'mgba' };
  assert.ok(isHere([game], plan, { kind: 'game', bytes: 5 }) && !isHere([game], plan, { kind: 'game', bytes: 6 }));
  assert.equal(saveName('states/mGBA/Small Game (USA).state1'), 'Small Game (USA)');
  assert.equal(saveName(PLACE), 'Small Game');
});

test('a second aside leaves this computer’s choice open', async () => {
  const box = fakeBox(SETS, { [PLACE]: 'castle' });
  const laptop = fakeLaptop();
  laptop.saves_.set(PLACE, { text: 'mine', base: 'old' });
  const put = box.arcadeHereSavePut;
  box.arcadeHereSavePut = (q, bytes) => put({ ...q, replace: false }, bytes);
  const choose = () => true;
  const done = await sendSaves({ box, laptop, castle: CASTLE, choose });
  assert.equal(done.sent, 0);
  assert.match(done.refused[0].why, /version/);
  assert.ok((await laptop.saves(CASTLE, 'retroarch'))[0].changed);
  await assert.rejects(playHere({ box, laptop, plan: box.planNow, choose }), /version/);
  assert.equal(laptop.played.length, 0);
  assert.equal(laptop.saves_.get(PLACE).text, 'mine');
});

test('a save written during the download is the one played', async () => {
  const box = fakeBox(SETS, { [PLACE]: 'old' });
  const laptop = fakeLaptop();
  box.trouble = (what) => {
    if (what === 'piece') {
      box.drive[PLACE] = 'new';
      box.versions.set(sha(bytesOf('new')), bytesOf('new'));
    }
  };
  await playHere({ box, laptop, plan: box.planNow });
  assert.equal(laptop.saves_.get(PLACE).text, 'new');
});

test('a different game at the same number never supplies saves', async () => {
  const box = fakeBox(SETS, { [PLACE]: 'old' });
  const laptop = fakeLaptop();
  const plan = () => ({ ...box.planNow(), key: box.asked.length ? 'b'.repeat(32) : KEY });
  await assert.rejects(playHere({ box, laptop, plan }), /game/i);
  assert.equal(laptop.saves_.size, 0);
  assert.equal(laptop.played.length, 0);
});

test('a corrected game of the same size is fetched again', async () => {
  const sets = structuredClone(SETS);
  const box = fakeBox(sets);
  const laptop = fakeLaptop();
  await playHere({ box, laptop, plan: box.planNow });
  box.stamp = 'two';
  sets[`game:${SYSTEM}:3:0`][0][1] = 'ABCDEFGHIJKLMNOPQRSTUVWXYZ';
  await playHere({ box, laptop, plan: box.planNow });
  assert.equal(laptop.text(`game-${KEY}`), 'ABCDEFGHIJKLMNOPQRSTUVWXYZ');
});
