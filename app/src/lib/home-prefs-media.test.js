import test from 'node:test';
import assert from 'node:assert/strict';
import { approvedPictures, pictureChoices, verifiedHome } from './home-prefs-media.js';
import { homePrefsKey } from './home-prefs.js';

const root = 'user/Sam/Pictures';
const key = homePrefsKey('https://box.test', 'p1');
const files = { home: 'user/Sam', shared: 'shared', private: 'People/p1' };
const access = { person: { id: 'p1' }, admin: false, door: true, castle: 'box', grants: { apps: ['storage'], storage: { home: 'read' } } };
const me = { ...access, files };

test('a fresh matching account and personal storage permission are needed for Memories', () => {
  assert.deepEqual(verifiedHome(access, me, files), { pictures: root });
  for (const patch of [ { person: { id: 'p2' } }, { admin: true }, { door: false }, { castle: 'other' },
    { files: null }, { grants: null }, { grants: { apps: [] } } ]) {
    assert.equal(verifiedHome(access, { ...me, ...patch }, files), null);
  }
  assert.equal(verifiedHome({ ...access, unknown: true }, me, files), null);
  for (const grants of [{ apps: [] }, { apps: ['storage'], storage: { shared: 'write' } }]) {
    assert.deepEqual(verifiedHome({ ...access, grants }, { ...me, grants }, files), { pictures: '' });
  }
  for (const home of ['shared', 'Spaces/Travel', 'user/..', 'user/other/Sam', 'People/p1']) {
    const bad = { ...files, home };
    assert.deepEqual(verifiedHome(access, { ...me, files: bad }, bad), { pictures: '' });
  }
});

const node = (name, parentId = root, extra = {}) => ({
  name, id: parentId + '/' + name, parentId, kind: 'file', mime: 'image/jpeg',
  modified: 55, size: 12, trashed: false, shared: false, ...extra,
});

test('only direct, unshared, current image files and personal albums are eligible', () => {
  const photo = node('Mine.jpg');
  const album = node('Trip', root, { kind: 'folder' });
  const nodes = [photo, album, node('.castle'), node('../file'), node('a\\b'), node('foreign', 'shared'),
    ...[{ id: 'host:x' }, { shared: true }, { trashed: true }, { kind: 'link' }, { size: 0 }, { mime: 'image/svg+xml' }].map((p) => ({ ...photo, ...p }))];
  const choices = pictureChoices(nodes, root, key, true);
  assert.deepEqual(choices.photos.map((p) => p.id), [photo.id]);
  assert.deepEqual(choices.albums.map((a) => a.id), [album.id]);
  assert.equal(pictureChoices(nodes, root, key, false).albums.length, 0);
});

test('approval resolves through fresh personal listings and excludes changed or newly added photos', async () => {
  const trip = node('Trip', root, { kind: 'folder' });
  const photo = node('beach.jpg', trip.id);
  const tokens = pictureChoices([photo], trip.id, key, false).photos.map((p) => p.token);
  const controller = new AbortController();
  let children = [photo, node('unapproved.jpg', trip.id)];
  let listing = [trip];
  const calls = [];
  const box = { async listChildren(path) { calls.push(path); return path === root ? listing : children; } };
  const get = (ids = tokens, scope = key) => approvedPictures(box, root, scope, ids, controller.signal);
  assert.deepEqual(await get([]), []);
  assert.deepEqual(calls, []);
  assert.deepEqual((await get()).map((p) => p.id), [photo.id]);
  assert.deepEqual(calls, [root, trip.id]);
  assert.deepEqual(await get(tokens, homePrefsKey('https://box.test', 'p2')), []);
  for (const patch of [{ shared: true }, { modified: 56 }, { size: 13 }, { trashed: true }]) {
    children = [{ ...photo, ...patch }];
    assert.deepEqual(await get(), []);
  }
  children = [photo];
  listing = [{ ...trip, shared: true }];
  assert.deepEqual(await get(), []);
  listing = [trip];
  controller.abort();
  assert.deepEqual(await get(), []);
});
