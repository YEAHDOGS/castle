import { test } from 'node:test';
import assert from 'node:assert/strict';
import { categories, categoryFolder, categoryOf, categoryParent, distinguishNames, isPersonalOnly, moveTargets, physicalCategory } from './core-folders.js';
import { DEFAULT_PRESET, presetGrants } from './grants.js';

test('Storage opens on the 9 personal roots and the move picker hides source tags', () => {
  assert.deepEqual(categories, ['Documents', 'Music', 'Photos', 'Videos', 'Projects', 'Games', 'Devices', 'Downloads', 'App Data']);
  assert.equal(physicalCategory('Photos'), 'Pictures');
  assert.equal(physicalCategory('Documents'), 'Documents');
  assert.equal(isPersonalOnly('App Data'), true);
  assert.equal(isPersonalOnly('Photos'), false);
  const id = 'core:Photos/shared/album/trip';
  assert.equal(categoryOf(id), 'Photos');
  assert.equal(categoryParent(id), 'core:Photos/shared/album');
  assert.equal(categoryParent(categoryParent(id)), 'core:Photos');
  assert.equal(categoryParent('core:Photos'), null);
  assert.equal(categoryOf('core:App Data/mine/cache'), 'App Data');
  assert.equal(categoryParent('core:App Data/mine/cache'), 'core:App Data');
});

test('moving keeps the existing source even with duplicate folder names and blocks shared into App Data', () => {
  const folders = ['shared', 'mine', 'fast'].map((source) => ({ id: 'core:Photos/' + source + '/album' }));
  assert.deepEqual(moveTargets(['core:Documents/shared/note'], folders), [folders[0]]);
  assert.deepEqual(moveTargets(['core:Games/mine/a', 'core:Games/mine/b'], folders), [folders[1]]);
  assert.deepEqual(moveTargets(['core:Games/mine/a', 'core:Games/fast/b'], folders), []);
  const appDataShared = [{ id: 'core:App Data/shared/nope' }, { id: 'core:App Data/mine/ok' }];
  assert.deepEqual(moveTargets(['core:Documents/shared/note'], appDataShared), []);
  assert.deepEqual(moveTargets(['core:Documents/mine/note'], appDataShared), [appDataShared[1]]);
});

test('Photos and Pictures open each other, in a drive that has only one of them', () => {
  const drive = (...names) => names.map((name) => ({ id: name, name, kind: 'folder' }));
  assert.equal(categoryFolder(drive('Documents', 'Pictures'), 'Photos').id, 'Pictures');
  assert.equal(categoryFolder(drive('Documents', 'Photos'), 'Pictures').id, 'Photos');
  // With both, the one with the name asked for; a file of that name is no folder; nothing is nothing.
  assert.equal(categoryFolder(drive('Pictures', 'Photos'), 'Photos').id, 'Photos');
  assert.equal(categoryFolder([{ id: 'f', name: 'Photos', kind: 'file' }], 'Photos'), null);
  assert.equal(categoryFolder(drive('Documents'), 'Music'), null);
  assert.equal(categoryFolder(drive('Documents'), 'Documents').id, 'Documents');
});

test('duplicate names are labelled without exposing filesystem paths', () => {
  const items = ['mine', 'shared', 'fast'].map((tag) => ({ id: 'core:Games/' + tag + '/save', name: 'save' }));
  items.push({ id: 'core:Games/mine/map', name: 'map' });
  distinguishNames(items);
  assert.deepEqual(items.map((item) => item.where), ['My files', 'Shared', 'Core', undefined]);
});

test('new member invitations get their own files and existing Shared presets stay limited', () => {
  assert.deepEqual(presetGrants(DEFAULT_PRESET), { storage: { home: 'write', shared: 'read', folders: [] }, apps: ['storage', 'theater', 'comms', 'contacts', 'calendar'] });
  assert.equal(presetGrants('shared').storage.home, 'none');
  assert.equal(presetGrants('look').storage.shared, 'read');
});
