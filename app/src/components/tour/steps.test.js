// node --test src/components/tour/steps.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { TOURS, overviewSteps } from './steps.js';

// Every section in lib/sections.js, in wheel order.
const SECTION_IDS = ['home', 'storage', 'ai', 'arcade', 'theater', 'comms', 'contacts', 'wallet', 'links', 'clones', 'phoenix', 'network', 'transfers', 'calendar', 'apps', 'invites', 'security', 'settings'];
const MAX_STEPS = 4;
const MAX_TEXT = 170; // few words per step: nobody reads walls of text

test('every section has a short tutorial', () => {
  for (const id of SECTION_IDS) {
    const steps = TOURS[id] || [];
    assert.ok(steps.length >= 2 && steps.length <= MAX_STEPS, `${id}: ${steps.length} steps`);
    assert.equal(new Set(steps.map((s) => s.id)).size, steps.length, `${id}: step ids repeat`);
    for (const s of steps) {
      assert.ok(s.title && s.title.split(/\s+/).length <= 4, `${id}/${s.id}: title "${s.title}"`);
      assert.ok(s.text && s.text.length <= MAX_TEXT, `${id}/${s.id}: text is ${s.text.length} chars`);
      assert.ok(!s.text.includes('!'), `${id}/${s.id}: no exclamation marks`);
    }
  }
});

test('storage describes the core-folder design', () => {
  const words = TOURS.storage.map((s) => s.text).join(' ');
  for (const folder of ['Documents', 'Games', 'Music', 'Photos', 'Videos', 'Shared']) assert.ok(words.includes(folder), folder);
});

test('the full tour only names sections the person may open', () => {
  const member = [{ id: 'home' }, { id: 'storage' }, { id: 'theater' }, { id: 'calendar' }];
  const steps = overviewSteps(member);
  assert.equal(steps[0].id, 'welcome');
  assert.equal(steps.at(-1).id, 'bye');
  assert.ok(steps.some((s) => s.id === 'hosting'));
  assert.deepEqual(steps.filter((s) => s.go).map((s) => s.go), ['home', 'storage', 'theater', 'calendar']);
  for (const hidden of ['clones', 'network', 'security', 'invites']) assert.ok(!steps.some((s) => s.go === hidden), hidden);
});

test('the full tour covers an admin completely, in order', () => {
  const steps = overviewSteps(SECTION_IDS.map((id) => ({ id })));
  assert.deepEqual(steps.filter((s) => s.go).map((s) => s.go), SECTION_IDS);
  for (const s of steps) assert.ok(s.text.length <= MAX_TEXT, `${s.id}: ${s.text.length} chars`);
});
