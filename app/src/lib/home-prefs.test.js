// Home preferences are one account's on one castle, never shared, and personal things show
// only when it is plainly safe (lib/home-prefs.js).

import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  DENSITIES,
  HOME_DEFAULTS,
  HOME_SECTIONS,
  MAX_ALBUMS,
  MAX_ALBUM_CHARS,
  clearAllHomePrefs,
  clearHomePrefs,
  homeArtwork,
  homeDigest,
  homeTiles,
  homePrefsKey,
  loadHomePrefs,
  sanitizeHomePrefs,
  saveHomePrefs,
  shouldShowPersonalHomeContent,
  visibleHomeSections,
} from './home-prefs.js';

/** localStorage, as far as this uses it. */
function fakeStorage() {
  const kept = new Map();
  return {
    kept,
    get length() {
      return kept.size;
    },
    key: (i) => [...kept.keys()][i] ?? null,
    getItem: (k) => (kept.has(k) ? kept.get(k) : null),
    setItem: (k, v) => void kept.set(k, String(v)),
    removeItem: (k) => void kept.delete(k),
  };
}

const BOX = 'https://castle.dogs.red/home';
const defaults = () => ({ ...HOME_DEFAULTS, memoriesAlbums: [], sectionOrder: [...HOME_SECTIONS] });

test('a new account gets the defaults, with Memories off', () => {
  const store = fakeStorage();
  assert.deepEqual(loadHomePrefs(BOX, 'p_sam', store), defaults());
  assert.equal(HOME_DEFAULTS.showMemories, false, 'their photos are shown only once they say so');
  assert.equal(HOME_DEFAULTS.presentationMode, false);
  assert.equal(HOME_DEFAULTS.density, 'standard');
  assert.deepEqual(DENSITIES, ['simple', 'standard', 'advanced']);
  assert.equal(store.kept.size, 0, 'reading keeps nothing');
  // What is handed out is the caller's own to change.
  const mine = loadHomePrefs(BOX, 'p_sam', store);
  mine.memoriesAlbums.push('x');
  mine.sectionOrder.reverse();
  assert.deepEqual(loadHomePrefs(BOX, 'p_sam', store), defaults());
});

test('each account on each castle has its own Home', () => {
  const store = fakeStorage();
  saveHomePrefs(BOX, 'p_sam', { showMemories: true, memoriesAlbums: ['Summer 2026'], density: 'advanced' }, store);
  // Another person on the same browser and castle starts from the defaults.
  assert.deepEqual(loadHomePrefs(BOX, 'p_alex', store), defaults());
  // The same person on another castle too.
  assert.deepEqual(loadHomePrefs('https://castle.dogs.red/other', 'p_sam', store), defaults());
  assert.deepEqual(loadHomePrefs('http://127.0.0.1:8787', 'p_sam', store), defaults());
  // And theirs is still theirs.
  const sam = loadHomePrefs(BOX, 'p_sam', store);
  assert.equal(sam.density, 'advanced');
  assert.deepEqual(sam.memoriesAlbums, []);
  assert.ok(!JSON.stringify([...store.kept]).includes('Summer 2026'));

  saveHomePrefs(BOX, 'p_alex', { density: 'simple', showActivity: false }, store);
  assert.equal(loadHomePrefs(BOX, 'p_sam', store).density, 'advanced');
  assert.equal(loadHomePrefs(BOX, 'p_sam', store).showActivity, true);
  assert.equal(loadHomePrefs(BOX, 'p_alex', store).density, 'simple');
  assert.equal(store.kept.size, 2);
  // Ids that only look alike are different people.
  assert.notEqual(homePrefsKey(BOX, 'p_sam'), homePrefsKey(BOX, 'p_sam|x'));
  assert.notEqual(homePrefsKey(`${BOX}|p`, 'sam'), homePrefsKey(BOX, 'p|sam'));
});

test("the same castle is the same castle however its address is written", () => {
  assert.equal(homePrefsKey('https://Castle.Dogs.Red/home/', 'p_sam'), homePrefsKey(BOX, 'p_sam'));
  assert.equal(homePrefsKey(` ${BOX} `, ' p_sam '), homePrefsKey(BOX, 'p_sam'));
  assert.notEqual(homePrefsKey('https://castle.dogs.red/Home', 'p_sam'), homePrefsKey(BOX, 'p_sam'), 'a path keeps its case');
  assert.notEqual(homePrefsKey(BOX, 'P_SAM'), homePrefsKey(BOX, 'p_sam'), 'an id keeps its case');
});

test('with no account there is nothing to read and nothing is kept', () => {
  const store = fakeStorage();
  saveHomePrefs(BOX, 'p_sam', { density: 'simple' }, store);
  for (const [box, person] of [['', 'p_sam'], [BOX, ''], [null, null], [undefined, undefined], [BOX, 42], [{}, 'p_sam'], ['   ', 'p_sam'], [BOX, '  ']]) {
    assert.equal(homePrefsKey(box, person), '');
    assert.deepEqual(loadHomePrefs(box, person, store), defaults(), 'never another account\'s');
    const said = saveHomePrefs(box, person, { density: 'advanced' }, store);
    assert.equal(said.density, 'advanced', 'the answer still carries the change, for this visit');
    assert.equal(clearHomePrefs(box, person, store), false);
  }
  assert.equal(store.kept.size, 1, 'only the real account is kept');
  assert.equal(loadHomePrefs(BOX, 'p_sam', store).density, 'simple');
});

test('signing out or switching account forgets that account only', () => {
  const store = fakeStorage();
  store.setItem('castle-prefs-v1', '{"look.motion":"full"}');
  saveHomePrefs(BOX, 'p_sam', { memoriesAlbums: ['Family'], showMemories: true }, store);
  saveHomePrefs(BOX, 'p_alex', { density: 'simple' }, store);
  assert.equal(clearHomePrefs(BOX, 'p_sam', store), true);
  assert.deepEqual(loadHomePrefs(BOX, 'p_sam', store), defaults());
  assert.ok(![...store.kept.values()].some((v) => v.includes('Family')), 'no album name is left behind');
  assert.equal(loadHomePrefs(BOX, 'p_alex', store).density, 'simple');
  assert.equal(clearHomePrefs(BOX, 'p_sam', store), false, 'already forgotten');
  // Every account, when the device is handed on: nothing of Home is left, other settings stay.
  saveHomePrefs(BOX, 'p_sam', { density: 'advanced' }, store);
  assert.equal(clearAllHomePrefs(store), 2);
  assert.deepEqual([...store.kept.keys()], ['castle-prefs-v1']);
  assert.equal(clearAllHomePrefs(store), 0);
});

test('layout changes are account-scoped, only rearrange available tiles and do not store names', () => {
  const store = fakeStorage();
  const tiles = ['storage', 'calendar', 'settings', 'specs'].map((id) => ({ id }));
  const approval = homeDigest(BOX, 'Trips') + ':' + homeDigest('Personal.jpg');
  const prefs = saveHomePrefs(BOX, 'p_sam', {
    memoriesAlbums: ['Trips', approval, approval, 'Personal.jpg'],
    tileOrder: ['calendar', 'admin', 'storage', 'calendar'], hiddenTiles: ['specs', 'storage'],
  }, store);
  assert.deepEqual(homeTiles(tiles, prefs), [tiles[1], tiles[2]]);
  assert.deepEqual(homeTiles(tiles, prefs, true), [tiles[1], tiles[0], tiles[2], tiles[3]]);
  assert.deepEqual(homeTiles(tiles, loadHomePrefs(BOX, 'other', store)), tiles);
  assert.deepEqual(loadHomePrefs(BOX, 'p_sam', store).memoriesAlbums, [approval]);
  assert.doesNotMatch(JSON.stringify([...store.kept]), /Personal|Trips|p_sam/);
});

test('legacy album names are removed without opting into a new source', () => {
  const store = fakeStorage();
  const legacy = 'castle-home-prefs-v1:' + encodeURIComponent(BOX) + '|p_sam';
  store.setItem(legacy, JSON.stringify({ showActivity: false, showMemories: true, memoriesAlbums: ['Summer'] }));
  assert.deepEqual(loadHomePrefs(BOX, 'p_sam', store), { ...defaults(), showActivity: false });
  assert.equal(store.getItem(legacy), null);
  assert.doesNotMatch(JSON.stringify([...store.kept]), /Summer|p_sam/);
});

test('a patch changes only what it names', () => {
  const store = fakeStorage();
  saveHomePrefs(BOX, 'p_sam', { showBanner: false, sectionOrder: ['recent', 'folders', 'banner', 'memories', 'activity'] }, store);
  const next = saveHomePrefs(BOX, 'p_sam', { presentationMode: true }, store);
  assert.equal(next.showBanner, false);
  assert.equal(next.presentationMode, true);
  assert.deepEqual(next.sectionOrder, ['recent', 'folders', 'banner', 'memories', 'activity']);
  assert.deepEqual(loadHomePrefs(BOX, 'p_sam', store), next);
  // Not a patch: nothing changes.
  for (const bad of [null, undefined, 'density', 7, ['density']]) assert.deepEqual(saveHomePrefs(BOX, 'p_sam', bad, store), next);
});

test('what was kept is never trusted', () => {
  assert.deepEqual(sanitizeHomePrefs(null), defaults());
  assert.deepEqual(sanitizeHomePrefs('nope'), defaults());
  assert.deepEqual(sanitizeHomePrefs([]), defaults());
  const cleaned = sanitizeHomePrefs({
    showBanner: 'yes',
    showMemories: 1,
    showActivity: false,
    presentationMode: 'false',
    density: 'huge',
    memoriesAlbums: ['  Trips ', 'Trips', '', 7, null, 'x'.repeat(MAX_ALBUM_CHARS + 1), 'Family'],
    sectionOrder: ['recent', 'recent', 'nope', '__proto__', 'banner'],
    admin: true,
    __proto__: { polluted: true },
  });
  assert.deepEqual(cleaned, {
    showBanner: true,
    showMemories: false,
    memoriesAlbums: [],
    tileOrder: [],
    hiddenTiles: [],
    showActivity: false,
    sectionOrder: ['recent', 'banner', 'memories', 'activity', 'folders'],
    density: 'standard',
    presentationMode: false,
  });
  assert.equal(Object.keys(cleaned).includes('admin'), false);
  const tokens = Array.from({ length: 200 }, (_, i) => homeDigest(BOX, 'album') + ':' + homeDigest(i));
  assert.equal(sanitizeHomePrefs({ memoriesAlbums: tokens }).memoriesAlbums.length, MAX_ALBUMS);
  assert.deepEqual(sanitizeHomePrefs({ memoriesAlbums: 'Trips' }).memoriesAlbums, []);
  for (const density of DENSITIES) assert.equal(sanitizeHomePrefs({ density }).density, density);
  // Broken JSON in storage reads as a new account.
  const store = fakeStorage();
  store.setItem(homePrefsKey(BOX, 'p_sam'), '{"density":');
  assert.deepEqual(loadHomePrefs(BOX, 'p_sam', store), defaults());
});

test('storage that is blocked or full never throws', () => {
  const blocked = {
    get length() {
      throw new Error('blocked');
    },
    key() {
      throw new Error('blocked');
    },
    getItem() {
      throw new Error('blocked');
    },
    setItem() {
      throw new Error('full');
    },
    removeItem() {
      throw new Error('blocked');
    },
  };
  assert.deepEqual(loadHomePrefs(BOX, 'p_sam', blocked), defaults());
  assert.equal(saveHomePrefs(BOX, 'p_sam', { density: 'simple' }, blocked).density, 'simple');
  assert.equal(clearHomePrefs(BOX, 'p_sam', blocked), false);
  assert.equal(clearAllHomePrefs(blocked), 0);
  // No storage at all (Node has no localStorage): the defaults.
  assert.deepEqual(loadHomePrefs(BOX, 'p_sam'), defaults());
  assert.equal(clearHomePrefs(BOX, 'p_sam'), false);
});

test('personal things show only when all four are plainly so', () => {
  const ok = { tvMode: false, presentationMode: false, optedIn: true, authorized: true };
  assert.equal(shouldShowPersonalHomeContent(ok), true);
  // A TV, or Presentation Mode: never, whatever else is true.
  assert.equal(shouldShowPersonalHomeContent({ ...ok, tvMode: true }), false);
  assert.equal(shouldShowPersonalHomeContent({ ...ok, presentationMode: true }), false);
  assert.equal(shouldShowPersonalHomeContent({ ...ok, tvMode: true, presentationMode: true }), false);
  // No consent, or the box did not let this session see it.
  assert.equal(shouldShowPersonalHomeContent({ ...ok, optedIn: false }), false);
  assert.equal(shouldShowPersonalHomeContent({ ...ok, authorized: false }), false);
  // Every one of the sixteen ways the four can be: one yes.
  let yes = 0;
  for (let bits = 0; bits < 16; bits += 1) {
    const about = { tvMode: !!(bits & 1), presentationMode: !!(bits & 2), optedIn: !!(bits & 4), authorized: !!(bits & 8) };
    if (shouldShowPersonalHomeContent(about)) yes += 1;
    if (about.tvMode || about.presentationMode) assert.equal(shouldShowPersonalHomeContent(about), false);
  }
  assert.equal(yes, 1);
  // Missing, unknown or the wrong kind is a no: not knowing it is not a TV is not "not a TV".
  for (const name of ['tvMode', 'presentationMode', 'optedIn', 'authorized']) {
    for (const odd of [undefined, null, 0, 1, '', 'true', 'false', {}, []]) {
      assert.equal(shouldShowPersonalHomeContent({ ...ok, [name]: odd }), false, `${name}: ${JSON.stringify(odd)}`);
    }
    const without = { ...ok };
    delete without[name];
    assert.equal(shouldShowPersonalHomeContent(without), false, `no ${name}`);
  }
  for (const nothing of [undefined, null, {}, 'yes', true, 1]) assert.equal(shouldShowPersonalHomeContent(nothing), false);
});

test('a TV or Presentation Mode gets the neutral artwork and no personal section', () => {
  const mine = { showBanner: true, showMemories: true, memoriesAlbums: [homeDigest('Family') + ':' + homeDigest('Portrait')], showActivity: true };
  const here = { tvMode: false, authorized: true };
  assert.equal(homeArtwork(mine, here), 'personal');
  assert.equal(homeArtwork({ ...mine, memoriesAlbums: ['Family'] }, here), 'neutral');
  assert.equal(homeArtwork({ ...mine, memoriesAlbums: [] }, here), 'neutral');
  assert.deepEqual(visibleHomeSections(mine, here), ['banner', 'memories', 'activity', 'folders', 'recent']);

  for (const where of [{ tvMode: true, authorized: true }, { tvMode: false, authorized: false }, { authorized: true }, { tvMode: false }, {}, undefined]) {
    assert.equal(homeArtwork(mine, where), 'neutral', JSON.stringify(where));
    assert.deepEqual(visibleHomeSections(mine, where), ['banner', 'folders', 'recent'], JSON.stringify(where));
  }
  // Presentation Mode is the person's own switch, and it wins on any screen.
  const presenting = { ...mine, presentationMode: true };
  assert.equal(homeArtwork(presenting, here), 'neutral');
  assert.deepEqual(visibleHomeSections(presenting, here), ['banner', 'folders', 'recent']);
  // The banner section stays (it has the neutral artwork); it is only ever theirs to turn off.
  assert.deepEqual(visibleHomeSections({ ...presenting, showBanner: false }, here), ['folders', 'recent']);

  // Not opted in: no Memories, a neutral banner, and their activity only if they kept it on.
  assert.equal(homeArtwork({ ...mine, showMemories: false }, here), 'neutral');
  assert.deepEqual(visibleHomeSections({ ...mine, showMemories: false }, here), ['banner', 'activity', 'folders', 'recent']);
  assert.deepEqual(visibleHomeSections({ ...mine, showActivity: false }, here), ['banner', 'memories', 'folders', 'recent']);
  // Their order is kept.
  assert.deepEqual(visibleHomeSections({ ...mine, sectionOrder: ['recent', 'activity', 'banner', 'folders', 'memories'] }, here), ['recent', 'activity', 'banner', 'folders', 'memories']);
  // The defaults, anywhere: nothing personal but their own activity, and none of that on a TV.
  assert.deepEqual(visibleHomeSections(undefined, here), ['banner', 'activity', 'folders', 'recent']);
  assert.deepEqual(visibleHomeSections(undefined, { tvMode: true, authorized: true }), ['banner', 'folders', 'recent']);
});
