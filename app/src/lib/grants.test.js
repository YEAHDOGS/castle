// node --test src/lib/grants.test.js
//
// What a person may open, as the app reads it: the box enforces grants on every call; these
// tests hold the app to showing no more than they allow.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { cleanGrants, sameGrants, presetOf, presetGrants, PRESETS, DEFAULT_GRANTS, isHeld, visibleSections, mayOpen, storagePlaces, ruleInPlace, withApp, grantedApps, grantedSections, grantsLine, appKey } from './grants.js';

// The ids as lib/sections.js names them (that file pulls in icons, so the list is copied here).
const SECTIONS = [
  ...['home', 'storage', 'ai', 'arcade', 'theater', 'comms', 'contacts', 'wallet', 'links', 'clones', 'phoenix', 'network', 'transfers', 'calendar', 'security', 'settings'].map((id) => ({ id, label: id[0].toUpperCase() + id.slice(1) })),
  { id: 'invites', label: 'Invites', adminOnly: true },
];
const ids = (list) => list.map((s) => s.id);

test('grants are made whole, and anything not understood gives less', () => {
  assert.deepEqual(cleanGrants(null), { storage: { shared: 'none', home: 'none', folders: [] }, apps: [] });
  const g = cleanGrants({
    storage: { shared: 'admin', home: 'write', folders: [{ path: '\\Shared\\Photos\\', mode: 'write' }, { path: '../../etc', mode: 'owner' }, { path: 'Shared/Photos', mode: 'read' }, { path: '' }] },
    apps: ['storage', 'storage', 'app:money24', 'app:Money 24', 'Settings', '<script>', 42, 'app:'],
  });
  assert.deepEqual(g.storage, { shared: 'none', home: 'write', folders: [{ path: 'Shared/Photos', mode: 'write' }, { path: 'etc', mode: 'read' }] });
  assert.deepEqual(g.apps, ['storage', 'app:money24']);
  const many = cleanGrants({ storage: { folders: Array.from({ length: 40 }, (_, i) => ({ path: `F${i}`, mode: 'read' })) } });
  assert.equal(many.storage.folders.length, 24);
});

test('presets: named, compared regardless of order, copied fresh', () => {
  assert.equal(presetOf(DEFAULT_GRANTS), 'member');
  assert.equal(presetOf({ storage: { shared: 'write' }, apps: ['storage'] }), 'shared');
  assert.equal(presetOf({ storage: { shared: 'read', home: 'write' }, apps: ['calendar', 'theater', 'contacts', 'comms', 'storage'] }), 'member');
  // Shared (everyone's folder) is to look in until adding to it is given on purpose, as the box has it.
  assert.equal(DEFAULT_GRANTS.storage.shared, 'read');
  assert.equal(presetOf({ storage: { shared: 'write', home: 'write' }, apps: DEFAULT_GRANTS.apps }), 'custom');
  assert.ok(DEFAULT_GRANTS.apps.includes('theater'));
  assert.ok(!presetGrants('shared').apps.includes('theater'));
  assert.equal(presetOf({ storage: { shared: 'write' }, apps: ['storage', 'ai'] }), 'custom');
  assert.ok(sameGrants({ apps: ['a', 'b'] }, { apps: ['b', 'a'] }));
  const copy = presetGrants('look');
  copy.apps.push('theater');
  assert.equal(presetOf(PRESETS[0].grants), 'look'); // the preset itself is unchanged
  assert.deepEqual(presetGrants('nope'), cleanGrants(DEFAULT_GRANTS));
});

test('who is held: members, and every door session, the Owner included', () => {
  assert.equal(isHeld(null), false); // a box too old to say: as before
  assert.equal(isHeld({ admin: true, door: false }), false);
  assert.equal(isHeld({ admin: false, door: false }), true);
  assert.equal(isHeld({ admin: true, door: true }), false); // an admin is an admin on the web too
});

test('sections: only those granted, the same wherever they are opened from', () => {
  assert.deepEqual(ids(visibleSections(SECTIONS, { admin: true, door: false })), ids(SECTIONS));
  // Home and Settings are everyone's; the Owner's sections are never a member's, even when a
  // grant names one (the box refuses their calls anyway).
  const member = { admin: false, door: false, grants: { apps: ['storage', 'theater', 'settings', 'security', 'invites', 'app:money24'] } };
  assert.deepEqual(ids(visibleSections(SECTIONS, member)), ['home', 'storage', 'theater', 'settings']);
  assert.deepEqual(ids(visibleSections(SECTIONS, { admin: true, door: true })), ids(SECTIONS));
  const invited = { admin: false, door: true, grants: { apps: ['storage', 'network', 'calendar', 'invites', 'clones', 'links', 'ai', 'arcade', 'phoenix'] } };
  assert.deepEqual(ids(visibleSections(SECTIONS, invited)), ['home', 'storage', 'calendar', 'settings']);
  assert.equal(mayOpen(SECTIONS, invited, 'storage'), true);
  assert.equal(mayOpen(SECTIONS, invited, 'network'), false);
  assert.equal(mayOpen(SECTIONS, invited, 'security'), false);
  assert.equal(mayOpen(SECTIONS, invited, 'settings'), true);
  // The invite's default: a place of their own, and nothing of the box's.
  assert.deepEqual(ids(visibleSections(SECTIONS, { admin: false, door: true, grants: DEFAULT_GRANTS })), ['home', 'storage', 'theater', 'comms', 'contacts', 'calendar', 'settings']);
  // Nothing shows until the box has said what is theirs.
  assert.deepEqual(ids(visibleSections(SECTIONS, { admin: false, door: true, grants: null })), []);
  assert.deepEqual(ids(visibleSections(SECTIONS, { admin: false, door: true, grants: cleanGrants(null), unknown: true })), []);
});

test('Storage: the places granted, in order, each with its mode', () => {
  // Their own files first: that is where Storage opens.
  assert.deepEqual(storagePlaces(DEFAULT_GRANTS, 'ada'), [
    { id: 'People/ada', name: 'My files', mode: 'write', kind: 'home' },
    { id: 'Shared', name: 'Shared', mode: 'read', kind: 'shared' },
  ]);
  assert.deepEqual(storagePlaces(presetGrants('shared'), 'ada'), [{ id: 'Shared', name: 'Shared', mode: 'write', kind: 'shared' }]);
  const places = storagePlaces({ storage: { shared: 'read', home: 'write', folders: [{ path: 'Shared', mode: 'write' }, { path: 'Media/Films', mode: 'read' }] } }, 'ada');
  assert.deepEqual(places, [
    { id: 'People/ada', name: 'My files', mode: 'write', kind: 'home' },
    { id: 'Shared', name: 'Shared', mode: 'read', kind: 'shared' },
    { id: 'Media/Films', name: 'Films', mode: 'read', kind: 'folder' },
  ]);
  // No id known yet: no home folder to point at.
  assert.deepEqual(storagePlaces({ storage: { home: 'write' } }, ''), []);
});

test('Storage: with a storage root, Shared and the home folder are the root’s', () => {
  const files = { home: 'user/sam', shared: 'shared', private: 'People/p-sam' };
  const places = storagePlaces({ storage: { shared: 'read', home: 'write', folders: [{ path: 'shared', mode: 'write' }] } }, 'p-sam', files);
  assert.deepEqual(places, [
    { id: 'user/sam', name: 'My files', mode: 'write', kind: 'home' },
    { id: 'shared', name: 'Shared', mode: 'read', kind: 'shared' },
  ]);
});

test('Storage: a shared space is a place of its members, with no folder grant besides', () => {
  const spaces = [{ id: 'Spaces/family', name: 'Family' }];
  assert.deepEqual(storagePlaces(DEFAULT_GRANTS, 'ada', null, spaces).map((p) => [p.id, p.name, p.mode, p.kind]), [
    ['People/ada', 'My files', 'write', 'home'],
    ['Shared', 'Shared', 'read', 'shared'],
    ['Spaces/family', 'Family', 'write', 'space'],
  ]);
  // A folder grant on it that says less is what holds, and it is listed once.
  const less = { storage: { folders: [{ path: 'spaces/Family', mode: 'read' }] } };
  assert.deepEqual(storagePlaces(less, 'ada', null, spaces), [{ id: 'Spaces/family', name: 'Family', mode: 'read', kind: 'space' }]);
});

test('the folder rule is narrowed by the place it is in', () => {
  const rule = { rule: 'open', add: true, change: true };
  const places = storagePlaces({ storage: { shared: 'read', home: 'write' } }, 'ada');
  assert.deepEqual(ruleInPlace(rule, places, 'Shared'), { rule: 'open', add: false, change: false, held: 'read' });
  assert.deepEqual(ruleInPlace(rule, places, 'People/ada'), rule); // write means write, deleting included
  assert.deepEqual(ruleInPlace(rule, places, 'Elsewhere'), rule);
});

test('apps on the box: switched on and off, and named in a line', () => {
  let g = withApp(presetGrants('shared'), appKey('money24'), true);
  assert.deepEqual(grantedApps(g), ['money24']);
  g = withApp(g, 'theater', true);
  assert.deepEqual(grantedSections(g), ['storage', 'theater']);
  assert.equal(grantsLine(g, SECTIONS, [{ id: 'money24', title: 'Money24' }]), 'Shared: add · Theater · Money24');
  // A section that is the Owner's is not named as something a person has.
  assert.equal(grantsLine(withApp(g, 'security', true), SECTIONS, [{ id: 'money24', title: 'Money24' }]), 'Shared: add · Theater · Money24');
  assert.equal(grantsLine(DEFAULT_GRANTS, SECTIONS), 'Shared: look · own folder · Theater, Comms, Contacts, Calendar');
  g = withApp(g, appKey('money24'), false);
  assert.deepEqual(grantedApps(g), []);
  assert.equal(grantsLine(null), 'Nothing yet');
  assert.equal(grantsLine({ storage: { shared: 'read', home: 'read', folders: [{ path: 'a' }, { path: 'b' }] } }), 'Shared: look · own folder (look) · 2 more folders');
});
