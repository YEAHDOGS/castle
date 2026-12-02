import { test } from 'node:test';
import assert from 'node:assert/strict';
import { textWords, lookInside, foundLine, insideNote, parentOf } from './inside-search.js';

test('the words of a search are lower case, unique and not single letters', () => {
  assert.deepEqual(textWords('  Tax  RETURN tax a 2025 '), ['tax', 'return', '2025']);
  assert.deepEqual(textWords('a b'), []);
  assert.equal(textWords('one two three four five six seven eight nine').length, 8);
});

test('a text matches when it holds every word, and shows the lines they are on', () => {
  const text = 'Shopping list\r\nmilk and Bread\n\nCall the plumber on Tuesday\n';
  assert.deepEqual(lookInside(text, textWords('bread plumber')), [
    { line: 2, text: 'milk and Bread' },
    { line: 4, text: 'Call the plumber on Tuesday' },
  ]);
  assert.equal(lookInside(text, textWords('bread electrician')), null);
  assert.equal(lookInside(undefined, textWords('bread')), null);
  assert.equal(lookInside('tax\n'.repeat(9), ['tax']).length, 3);
});

test('a long line is cut around the word', () => {
  const [hit] = lookInside(`${'x'.repeat(300)}needle${'y'.repeat(300)}`, ['needle']);
  assert.ok(hit.text.startsWith('…') && hit.text.endsWith('…') && hit.text.includes('needle'));
  assert.ok([...hit.text].length <= 162);
});

test('the line under a result, the note above them, and a parent folder', () => {
  assert.equal(foundLine([{ line: 4, text: 'Call the plumber' }]), 'Line 4: Call the plumber');
  assert.equal(foundLine([]), '');
  assert.match(insideNote({ complete: false, more: true, read: 4000, results: [] }), /Stopped after reading 4000 files/);
  assert.match(insideNote({ complete: true, more: true, read: 900, results: new Array(50) }), /first 50 files/);
  assert.match(insideNote({ complete: true, more: false, read: 12, results: [] }), /12 read/);
  assert.equal(insideNote({ complete: true, more: false, read: 12, results: [{}] }), '');
  assert.equal(parentOf('Shared/Lists/shopping.md'), 'Shared/Lists');
  assert.equal(parentOf('notes.txt'), '');
  assert.equal(parentOf('D:\\Docs\\plan.md'), 'D:\\Docs');
});
