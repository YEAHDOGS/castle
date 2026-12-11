import { test } from 'node:test';
import assert from 'node:assert/strict';
import { sectionForKey, sectionsForLetter } from './dial-keys.js';

const LIST = [
  { id: 'home', label: 'Home' },
  { id: 'storage', label: 'Storage' },
  { id: 'theater', label: 'Theater' },
  { id: 'comms', label: 'Comms' },
  { id: 'contacts', label: 'Contacts' },
  { id: 'transfers', label: 'Transfers' },
  { id: 'calendar', label: 'Calendar' },
  { id: 'settings', label: 'Settings' },
  { id: 'security', label: 'Security' },
];

test('sections that share a letter come in alphabetical order', () => {
  assert.deepEqual(sectionsForLetter(LIST, 'c').map((s) => s.id), ['calendar', 'comms', 'contacts']);
  assert.deepEqual(sectionsForLetter(LIST, 'S').map((s) => s.id), ['security', 'settings', 'storage']);
});

test('pressing a letter again turns to the next section with it, round and round', () => {
  assert.equal(sectionForKey('t', LIST, 'home').section.id, 'theater');
  assert.equal(sectionForKey('t', LIST, 'theater').section.id, 'transfers');
  assert.equal(sectionForKey('T', LIST, 'transfers').section.id, 'theater');
  assert.equal(sectionForKey('t', LIST, 'home').more, true);
});

test('a letter only one section has opens it at once', () => {
  assert.deepEqual(sectionForKey('h', LIST, 'storage'), { section: LIST[0], more: false });
});

test('digits, the comma, and keys with no section', () => {
  assert.equal(sectionForKey('2', LIST, 'home').section.id, 'storage');
  assert.equal(sectionForKey(',', LIST, 'home').section.id, 'settings');
  assert.equal(sectionForKey('z', LIST, 'home'), null);
  assert.equal(sectionForKey('9', LIST.slice(0, 3), 'home'), null);
  assert.equal(sectionForKey('Enter', LIST, 'home'), null);
  assert.equal(sectionForKey('-', LIST, 'home'), null);
});
