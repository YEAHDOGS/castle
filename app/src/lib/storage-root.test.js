import { test } from 'node:test';
import assert from 'node:assert/strict';
import { FOLDERS, cleanFiles, cleanHidden, canHide, tileOf, tileRank, railFor, placeOf } from './storage-root.js';

test('the eight folders are the ones the box makes, in order', () => {
  assert.deepEqual(FOLDERS, ['Documents', 'Music', 'Videos', 'Pictures', 'Games', 'Projects', 'Downloads', 'Backups']);
});

test('files from the box are kept only when they make sense', () => {
  assert.equal(cleanFiles(null), null);
  assert.equal(cleanFiles('user/sam'), null);
  assert.equal(cleanFiles({ home: 'user/sam' }), null, 'no shared folder: no storage root');
  assert.deepEqual(cleanFiles({ home: 'user/sam', shared: 'shared', private: 'People/sam', extra: 1 }), { home: 'user/sam', shared: 'shared', private: 'People/sam', hidden: [] });
  assert.deepEqual(cleanFiles({ shared: 'shared', home: 5, private: '' }), { home: null, shared: 'shared', private: null, hidden: [] });
  assert.equal(cleanFiles({ shared: 'x'.repeat(513) }), null);
});

test('a tile is one of the kinds the box marks', () => {
  assert.equal(tileOf({ tile: 'shared' }), 'shared');
  assert.equal(tileOf({ tile: 'backups' }), 'backups');
  assert.equal(tileOf({ tile: 'folder' }), 'folder');
  assert.equal(tileOf({ tile: 'other' }), null);
  assert.equal(tileOf({}), null);
  assert.equal(tileOf(null), null);
});

test('the rail lights Private or Shared from where the trail goes', () => {
  const files = { home: 'user/sam', shared: 'shared', private: 'People/sam' };
  const top = { id: 'root', name: 'My Drive' };
  assert.equal(railFor(files, [top]), 'drive');
  assert.equal(railFor(files, [top, { id: 'People/sam' }, { id: 'People/sam/a' }]), 'private');
  assert.equal(railFor(files, [top, { id: 'shared' }]), 'shared');
  assert.equal(railFor(files, [top, { id: 'user/sam/Music' }]), 'drive');
  assert.equal(railFor(null, [top, { id: 'shared' }]), 'drive');
});

test('a tile shows where it lives, or nothing', () => {
  assert.equal(placeOf({ place: '/srv/castle/drives/big/Castle/user/sam/Documents' }), '/srv/castle/drives/big/Castle/user/sam/Documents');
  assert.equal(placeOf({ place: 7 }), '');
  assert.equal(placeOf(undefined), '');
});

test('the tiles keep their order at the top, Shared last, whatever the sort', () => {
  const tiles = [...FOLDERS.map((name) => ({ name, tile: name === 'Backups' ? 'backups' : 'folder' })), { name: 'Shared', tile: 'shared' }];
  const shuffled = [...tiles].sort((a, b) => b.name.localeCompare(a.name));
  shuffled.sort((a, b) => tileRank(a) - tileRank(b));
  assert.deepEqual(shuffled.map((t) => t.name), [...FOLDERS, 'Shared']);
  assert.equal(tileRank({ name: 'notes.txt' }), -1);
  assert.equal(tileRank({ name: 'Documents', tile: 'nonsense' }), -1);
});

test('the folders a person hid are only ever names of the eight, in order', () => {
  assert.deepEqual(cleanHidden(['Projects', 'Games', 'Shared', 'games', 7, 'Games']), ['Games', 'Projects']);
  assert.deepEqual(cleanHidden('Games'), []);
  assert.deepEqual(cleanFiles({ shared: 'shared', hidden: ['Backups'] }).hidden, ['Backups']);
});

test('only the eight can be hidden, Shared never', () => {
  assert.equal(canHide({ name: 'Games', tile: 'folder' }), true);
  assert.equal(canHide({ name: 'Backups', tile: 'backups' }), true);
  assert.equal(canHide({ name: 'Shared', tile: 'shared' }), false);
  assert.equal(canHide({ name: 'Games' }), false);
});
