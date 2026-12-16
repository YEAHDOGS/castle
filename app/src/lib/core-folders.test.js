import { test } from 'node:test';
import assert from 'node:assert/strict';
import { categories, categoryOf, categoryParent, distinguishNames, moveTargets } from './core-folders.js';
import { DEFAULT_PRESET, presetGrants } from './grants.js';

test('Storage opens on the four categories and the move picker hides source tags', () => {
  assert.deepEqual(categories, ['Documents', 'Games', 'Music', 'Pictures']);
  const id = 'core:Pictures/shared/album/trip';
  assert.equal(categoryOf(id), 'Pictures');
  assert.equal(categoryParent(id), 'core:Pictures/shared/album');
  assert.equal(categoryParent(categoryParent(id)), 'core:Pictures');
  assert.equal(categoryParent('core:Pictures'), null);
});

test('moving keeps the existing source even with duplicate folder names', () => {
  const folders = ['shared', 'mine', 'fast'].map((source) => ({ id: 'core:Pictures/' + source + '/album' }));
  assert.deepEqual(moveTargets(['core:Documents/shared/note'], folders), [folders[0]]);
  assert.deepEqual(moveTargets(['core:Games/mine/a', 'core:Games/mine/b'], folders), [folders[1]]);
  assert.deepEqual(moveTargets(['core:Games/mine/a', 'core:Games/fast/b'], folders), []);
});

test('duplicate names are labelled without exposing filesystem paths', () => {
  const items = ['mine', 'shared', 'fast'].map((tag) => ({ id: 'core:Games/' + tag + '/save', name: 'save' }));
  items.push({ id: 'core:Games/mine/map', name: 'map' });
  distinguishNames(items);
  assert.deepEqual(items.map((item) => item.where), ['My files', 'Shared', 'Core', undefined]);
});

test('new member invitations get their own files and existing Shared presets stay limited', () => {
  assert.deepEqual(presetGrants(DEFAULT_PRESET), { storage: { home: 'write', shared: 'write', folders: [] }, apps: ['storage', 'theater', 'comms', 'contacts', 'calendar'] });
  assert.equal(presetGrants('shared').storage.home, 'none');
  assert.equal(presetGrants('look').storage.shared, 'read');
});
