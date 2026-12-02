import { test } from 'node:test';
import assert from 'node:assert/strict';
import { siteAddress, cleanFolder, siteState, ago } from './sites.js';

test('a site is opened by the name this device uses for the box, on the site port', () => {
  assert.equal(siteAddress('http://100.101.102.103:8080', 8400), 'http://100.101.102.103:8400/');
  assert.equal(siteAddress('https://castle.example.ts.net', 8401), 'http://castle.example.ts.net:8401/');
  assert.equal(siteAddress('http://[fd7a::1]:8080', 8400), 'http://[fd7a::1]:8400/');
  assert.equal(siteAddress('', 8400), '');
  assert.equal(siteAddress('not a url', 8400), '');
  assert.equal(siteAddress('http://box:8080', 0), '');
  assert.equal(siteAddress('http://box:8080', 70000), '');
});

test('a folder is cleaned the way the box takes it', () => {
  assert.equal(cleanFolder(' /Sites/recipes/ '), 'Sites/recipes');
  assert.equal(cleanFolder('Sites\\blog'), 'Sites/blog');
  assert.equal(cleanFolder(undefined), '');
});

test('a site says what it is doing', () => {
  assert.equal(siteState({ on: false, running: false }).word, 'OFF');
  assert.equal(siteState({ on: true, running: true }).word, 'ANSWERING');
  assert.equal(siteState({ on: true, running: false }).word, 'NOT ANSWERING');
});

test('times read as how long ago', () => {
  const now = 1_000_000_000;
  assert.equal(ago(0, now), 'never');
  assert.equal(ago(now - 5_000, now), 'just now');
  assert.equal(ago(now - 3 * 60_000, now), '3 min ago');
  assert.equal(ago(now - 5 * 3_600_000, now), '5 h ago');
  assert.equal(ago(now - 4 * 86_400_000, now), '4 days ago');
});
