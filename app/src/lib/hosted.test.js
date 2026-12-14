import { test } from 'node:test';
import assert from 'node:assert/strict';
import { NOT_HOSTED, notHosted } from './hosted.js';

test('the hosted Windows castle line is told apart from any other error', () => {
  assert.equal(notHosted(new Error(NOT_HOSTED)), true);
  assert.equal(notHosted(NOT_HOSTED), true);
  assert.equal(notHosted(new Error('Phoenix is not on this computer.')), false);
  assert.equal(notHosted(null), false);
  assert.equal(notHosted(''), false);
});

test('the line is the box\'s own, word for word', async () => {
  const { readFileSync } = await import('node:fs');
  const rust = readFileSync(new URL('../../../castled/src/service_paths.rs', import.meta.url), 'utf8');
  assert.ok(rust.includes(`pub const NOT_HOSTED: &str = "${NOT_HOSTED}";`));
});

test('each section that is off on a hosted castle shows the line', async () => {
  const { readFileSync } = await import('node:fs');
  for (const name of ['ArcadeSection', 'ClonesSection', 'PhoenixSection']) {
    const svelte = readFileSync(new URL(`../components/sections/${name}.svelte`, import.meta.url), 'utf8');
    assert.ok(svelte.includes("import { NOT_HOSTED } from '../../lib/hosted.js';"), name);
    assert.ok(svelte.includes('{NOT_HOSTED}</p>'), name);
  }
});
