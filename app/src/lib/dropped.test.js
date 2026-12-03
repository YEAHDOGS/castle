// node --test src/lib/dropped.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { planFolders, folderOf, batchName, fromPicked } from './dropped.js';

const f = (name) => ({ name });

test('the folders a drop needs come each after the one it is in', () => {
  const items = [
    { file: f('a.jpg'), path: 'Trip/day 1/a.jpg' },
    { file: f('b.jpg'), path: 'Trip/b.jpg' },
    { file: null, path: 'Trip/empty' },
    { file: f('loose.zip'), path: 'loose.zip' },
  ];
  assert.deepEqual(planFolders(items), ['Trip', 'Trip/day 1', 'Trip/empty']);
  assert.equal(folderOf('Trip/day 1/a.jpg'), 'Trip/day 1');
  assert.equal(folderOf('loose.zip'), '');
});

test('a drop is named after its folder, or counted', () => {
  assert.equal(batchName([{ file: f('a'), path: 'Trip/a' }, { file: f('b'), path: 'Trip/x/b' }]), 'Trip');
  assert.equal(batchName([{ file: f('a.zip'), path: 'a.zip' }]), 'a.zip');
  assert.equal(batchName([{ file: f('a'), path: 'a' }, { file: f('b'), path: 'b' }]), '2 files');
  assert.equal(batchName([{ file: f('a'), path: 'Trip/a' }, { file: f('b'), path: 'b' }]), '1 folder and 1 file');
  assert.equal(batchName([{ file: f('a'), path: 'One/a' }, { file: f('b'), path: 'Two/b' }]), '2 folders');
});

test('a picked folder keeps each file’s place in it', () => {
  const picked = fromPicked([{ name: 'a.jpg', webkitRelativePath: 'Trip/day 1/a.jpg' }, { name: 'b.jpg', webkitRelativePath: '' }]);
  assert.deepEqual(picked.map((p) => p.path), ['Trip/day 1/a.jpg', 'b.jpg']);
});
