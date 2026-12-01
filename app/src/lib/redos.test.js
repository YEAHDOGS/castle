// Security gate 7: no regular expression in the app hangs on hostile text (ReDoS).
// Every regex literal in src is found, compiled and run against long runs of the
// characters that make backtracking blow up, each ending in a character that makes
// the match fail late. One that takes too long fails the test with its file and line.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

const SRC = join(dirname(fileURLToPath(import.meta.url)), '..');
const LONG = 20000;
const BUDGET_MS = 250;
// A regex literal comes after one of these (or a keyword); a slash anywhere else is division.
const BEFORE = /(?:^|[=(,:!&|?{};[\n]|\breturn|\btypeof)\s*$/;
const LITERAL = /\/((?:\\.|\[(?:\\.|[^\]\\\n])*\]|[^/\\\n[*])(?:\\.|\[(?:\\.|[^\]\\\n])*\]|[^/\\\n[])*)\/([dgimsuvy]*)/g;
const RUNS = [' ', '\t', 'a', '1', '-', '|', ':', '.', '/', '\\', '_', '*', '#', '`', '"', "'", '<', '(', '[', '=', '+', ',', 'é', 'a ', '- ', ': ', '| -', '0.'];
const ENDS = ['', '!', '\n', '\u0000', 'x', ' '];

function sources(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return entry.name === 'node_modules' ? [] : sources(path);
    return /\.(js|svelte)$/.test(entry.name) && !entry.name.endsWith('.test.js') ? [path] : [];
  });
}

function literals(file) {
  const text = readFileSync(file, 'utf8');
  const found = [];
  for (const m of text.matchAll(LITERAL)) {
    if (!BEFORE.test(text.slice(Math.max(0, m.index - 12), m.index))) continue;
    let regex;
    try {
      regex = new RegExp(m[1], m[2].replace(/[gy]/g, ''));
    } catch {
      continue; // not a regex after all
    }
    found.push({ regex, where: `${relative(SRC, file)}:${text.slice(0, m.index).split('\n').length}` });
  }
  return found;
}

test('the app has regexes to check', () => {
  const all = sources(SRC).flatMap(literals);
  assert.ok(all.length > 50, `found only ${all.length}`);
});

test('no regex in the app hangs on long hostile text', () => {
  const slow = [];
  for (const { regex, where } of sources(SRC).flatMap(literals)) {
    for (const run of RUNS) {
      const body = run.repeat(Math.ceil(LONG / run.length));
      for (const end of ENDS) {
        const started = performance.now();
        regex.test(body + end);
        regex.test(`${end}${body}${end}`);
        const took = performance.now() - started;
        if (took > BUDGET_MS) slow.push(`${where} ${regex} took ${Math.round(took)} ms on ${JSON.stringify(run)} x ${LONG} + ${JSON.stringify(end)}`);
      }
    }
  }
  assert.deepEqual(slow, []);
});
