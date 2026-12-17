import { test } from 'node:test';
import assert from 'node:assert/strict';
import { FOLDERS, cleanFiles, cleanHidden, cleanSpaces, canHide, tileOf, tileRank, railFor, placeOf, sharedItems, sharedRank, SPACE_ROW } from './storage-root.js';
import { demoFiles, demoNodes, demoHiding } from './demo.js';
import { LocalStorageAdapter } from './adapter.js';

test('the eight folders are the ones the box makes, in order', () => {
  assert.deepEqual(FOLDERS, ['Documents', 'Music', 'Videos', 'Pictures', 'Games', 'Projects', 'Downloads', 'Backups']);
});

test('files from the box are kept only when they make sense', () => {
  assert.equal(cleanFiles(null), null);
  assert.equal(cleanFiles('user/sam'), null);
  assert.equal(cleanFiles({ home: 'user/sam' }), null, 'no shared folder: no storage root');
  assert.deepEqual(cleanFiles({ home: 'user/sam', shared: 'shared', private: 'People/sam', extra: 1 }), { home: 'user/sam', shared: 'shared', private: 'People/sam', backups: 'user/sam/Backups', hidden: [], spaces: [] });
  assert.deepEqual(cleanFiles({ shared: 'shared', home: 5, private: '' }), { home: null, shared: 'shared', private: null, backups: null, hidden: [], spaces: [] });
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

test('the shared spaces from the box are only Spaces/<one name>, each once, with a name', () => {
  assert.deepEqual(cleanSpaces([
    { id: 'Spaces/trip', name: ' Trip ' },
    { id: 'Spaces/trip', name: 'Again' },
    { id: 'Spaces/a/b', name: 'Too deep' },
    { id: 'People/sam', name: 'Not a space' },
    { id: 'Spaces/plain' },
    null,
    'Spaces/text',
  ]), [{ id: 'Spaces/trip', name: 'Trip' }, { id: 'Spaces/plain', name: 'plain' }]);
  assert.deepEqual(cleanSpaces('Spaces/trip'), []);
  assert.deepEqual(cleanFiles({ shared: 'shared', spaces: [{ id: 'Spaces/trip', name: 'Trip' }] }).spaces, [{ id: 'Spaces/trip', name: 'Trip' }]);
});

test('the rail lights Backups and each shared space from where the trail goes', () => {
  const files = cleanFiles({ home: 'user/sam', shared: 'shared', private: 'People/sam', spaces: [{ id: 'Spaces/trip', name: 'Trip' }] });
  const top = { id: 'root', name: 'My Drive' };
  assert.equal(railFor(files, [top, { id: 'user/sam/Backups' }, { id: 'user/sam/Backups/phone' }]), 'backups');
  assert.equal(railFor(files, [top, { id: 'Spaces/trip' }, { id: 'Spaces/trip/a' }]), SPACE_ROW + 'Spaces/trip');
  assert.equal(railFor(files, [top, { id: 'Spaces/other' }]), 'drive', 'a space the box did not name lights nothing of its own');
});

test('Shared in one place: the shared folder, the spaces, the links, then the rest, nothing twice', () => {
  const n = (id, extra = {}) => ({ id, name: id.split('/').pop(), kind: 'folder', parentId: 'root', shared: false, trashed: false, ...extra });
  const nodes = [
    n('shared', { name: 'Shared', tile: 'shared' }),
    n('Spaces/trip', { name: 'trip' }),
    n('user/sam/Documents/plan.txt', { kind: 'file' }),
    n('user/sam/Documents/old.txt', { kind: 'file', trashed: true }),
    n('user/sam/Music/marked.mp3', { kind: 'file', shared: true }),
    n('user/sam/Documents', { tile: 'folder' }),
  ];
  const got = sharedItems(nodes, {
    shared: 'shared',
    spaces: [{ id: 'Spaces/trip', name: 'Trip' }, { id: 'Spaces/not-mine', name: 'Not mine' }],
    links: ['user/sam/Documents/plan.txt', 'user/sam/Documents/old.txt', 'user/alex/secret.txt', 'Spaces/trip'],
  });
  assert.deepEqual(got.map((x) => [x.id, x.sharedAs]), [
    ['shared', 'folder'],
    ['Spaces/trip', 'space'],
    ['user/sam/Documents/plan.txt', 'link'],
    ['user/sam/Music/marked.mp3', 'marked'],
  ]);
  assert.equal(got[0].name, 'World');
  assert.equal(got[0].where, 'Members of this Castle');
  assert.equal(got[1].where, 'Selected members only');
  assert.equal(got[2].where, 'Anyone with the link');
  assert.equal(got[1].name, 'Trip', 'a space shows its own name, not its folder\'s');
  assert.ok(got.every((x) => x.shared));
  const shuffled = [...got].reverse().sort((a, b) => sharedRank(a) - sharedRank(b));
  assert.deepEqual(shuffled.map((x) => x.id), got.map((x) => x.id));
  assert.deepEqual(sharedItems(null), []);
});

test('the demo shows a storage root with Backups, a space and Private, as a box does', async () => {
  const files = cleanFiles(demoFiles());
  assert.equal(files.backups, 'backups');
  assert.deepEqual(files.spaces, [{ id: 'Spaces/beach-trip', name: 'Beach trip' }]);
  const nodes = demoNodes();
  for (const id of [files.shared, files.private, files.backups, files.spaces[0].id]) assert.ok(nodes.some((x) => x.id === id), id);
  assert.ok(!nodes.some((x) => x.parentId === 'root' && x.id.startsWith('Spaces')), 'the space is not at the top');
  const guest = cleanFiles(demoFiles({ id: 'kim', name: 'Kim', role: 'Guest' }));
  assert.equal(guest.private, null);
  assert.deepEqual(guest.spaces, []);
  const sam = cleanFiles(demoFiles({ id: 'sam', name: 'Sam', role: 'Adult' }));
  const samNodes = demoNodes({ id: 'sam', name: 'Sam', role: 'Adult' });
  for (const id of [sam.shared, sam.private, sam.backups, sam.spaces[0].id]) assert.ok(samNodes.some((x) => x.id === id), id);
  // In Shared: the shared folder and the space, by the same rule as a box.
  const shared = sharedItems(nodes, { shared: files.shared, spaces: files.spaces });
  assert.deepEqual(shared.slice(0, 2).map((x) => x.id), ['shared', 'Spaces/beach-trip']);
});

test('the demo hides and shows the eight at the top, and only those', async () => {
  const adapter = demoHiding(new LocalStorageAdapter({ nodes: demoNodes() }));
  const top = async () => (await adapter.listChildren('root')).map((x) => x.name);
  assert.ok((await top()).includes('Games'));
  assert.deepEqual(await adapter.hideFolder('Games', true), { hidden: ['Games'] });
  assert.ok(!(await top()).includes('Games'));
  assert.ok((await adapter.all()).some((x) => x.name === 'Games'), 'still there for search');
  await assert.rejects(adapter.hideFolder('Shared', true));
  assert.deepEqual(await adapter.hideFolder('Games', false), { hidden: [] });
  assert.ok((await top()).includes('Games'));
});
