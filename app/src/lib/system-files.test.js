import { test } from 'node:test';
import assert from 'node:assert/strict';
import { gatherSystem, groupParent, isSystemGroup, systemOnly, SYSTEM_GROUP } from './system-files.js';

const folder = (name, rule, modified = 1) => ({ id: `host:/d/${name}`, name, kind: 'folder', rule, modified });

test('system folders are gathered into one System files folder and kept apart from the rest', () => {
  const items = [folder('Music', 'sealed'), folder('$RECYCLE.BIN', 'system', 5), folder('LOST.DIR', 'system', 9), { id: 'host:/d/a.txt', name: 'a.txt', kind: 'file', rule: 'system' }];
  const shown = gatherSystem(items, 'host:/d');
  assert.deepEqual(shown.map((n) => n.name), ['Music', 'a.txt', 'System files']);
  const group = shown.at(-1);
  assert.equal(group.id, `${SYSTEM_GROUP}host:/d`);
  assert.equal(group.count, 2);
  assert.equal(group.modified, 9);
  assert.ok(isSystemGroup(group.id));
  assert.equal(groupParent(group.id), 'host:/d');
  assert.deepEqual(systemOnly(items).map((n) => n.name), ['$RECYCLE.BIN', 'LOST.DIR']);
});

test('a folder with no system folders is shown as it is', () => {
  const items = [folder('Music', 'sealed')];
  assert.equal(gatherSystem(items, 'host:/d'), items);
  assert.equal(isSystemGroup('host:/d'), false);
});
