// Security gate 16 (prototype pollution): a file or answer that carries "__proto__" or
// "constructor" keys reaches no other object. Run: node --test src/lib/prototype.test.js
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { parseCatalog, catalogText, CATALOG_KIND } from './catalog.js';

const HOSTILE = { __proto__: { polluted: 'yes' }, constructor: { prototype: { polluted: 'yes' } } };

const clean = () => {
  assert.equal({}.polluted, undefined, 'Object.prototype was changed');
  assert.equal(Object.prototype.polluted, undefined);
};

test('a catalog file with __proto__ and constructor keys pollutes nothing', () => {
  const text = JSON.stringify({ kind: CATALOG_KIND, ...hostile(), tracks: [{ id: 'a', title: 'A', ...hostile() }] })
    .replace(/"__proto_x__"/g, '"__proto__"');
  assert.ok(text.includes('"__proto__"'), 'the test file really carries the key');
  const catalog = parseCatalog(text);
  assert.equal(catalog.tracks.length, 1);
  clean();
  // Written back out and read again, still nothing.
  parseCatalog(catalogText(catalog));
  clean();
});

test('spreading a parsed answer into an object keeps the key to that object', () => {
  const parsed = JSON.parse('{"__proto__": {"polluted": "yes"}, "name": "x"}');
  const merged = { ...{ theme: 'dark' }, ...parsed };
  assert.equal(merged.name, 'x');
  clean();
});

// JSON.stringify drops a real __proto__ key, so the test writes it under another name first.
function hostile() {
  return { __proto_x__: HOSTILE.__proto__, constructor: HOSTILE.constructor };
}
