// /<castle>/apps/<app>/...: what is passed on to the door, and what never is.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { appTarget } from '../lib/apppath.js';
import { localPath, isAppOrigin, corsHeaders } from '../lib/util.js';

const at = (path) => {
  const url = new URL(`https://castle.dogs.red${path}`);
  return appTarget(url.pathname, url.search);
};

test('a good app address keeps its prefixed path and query exactly, percent-encoding and all', () => {
  assert.deepEqual(at('/home/apps/money24'), { castle: 'home', app: 'money24', next: '/home/apps/money24/' });
  assert.deepEqual(at('/home/apps/money24/'), { castle: 'home', app: 'money24', next: '/home/apps/money24/' });
  assert.deepEqual(at('/home/apps/money24/desk/btc?range=1d&x=%2F'), { castle: 'home', app: 'money24', next: '/home/apps/money24/desk/btc?range=1d&x=%2F' });
  assert.deepEqual(at('/home/apps/money24/a%20b/c'), { castle: 'home', app: 'money24', next: '/home/apps/money24/a%20b/c' });
  assert.equal(at('/home/apps/money24/x?')?.next, '/home/apps/money24/x');
});

test('anything that could lead elsewhere is refused', () => {
  const bad = [
    '/home/apps',
    '/home/apps/',
    '/abc/apps/money24', // castle name < 4 chars
    '/a--b/apps/money24', // consecutive hyphens in castle name
    '/home/apps/Money24',
    '/home/apps/money_24',
    `/home/apps/${'a'.repeat(33)}`,
    '/home/apps/money24/%2F%2Fevil.example',
    '/home/apps/money24/a/%2F/b',
    '/home/apps/money24/%5Cevil',
    '/home/apps/money24/%00',
    '/home/apps/money24/%0d%0aSet-Cookie:x',
    '/home/apps/money24/https:%2F%2Fevil.example',
    '/home/apps/money24/javascript:alert(1)',
    '/home/apps/money24/%2e%2e/%2e%2e/api/v1/me',
    '/home/apps/money24/%E0%A4%A',
    `/home/apps/money24/${'a'.repeat(1025)}`,
    `/home/apps/money24/x?${'a'.repeat(1025)}`,
    '/home/apps/money24/x?next=https://evil.example',
    '/home/apps/money24/x?a=%5C',
  ];
  for (const path of bad) assert.equal(at(path), null, path);
  assert.equal(appTarget('/home/apps/money24//evil.example', ''), null);
  assert.equal(appTarget('/home/apps/money24/\\evil', ''), null);
  assert.equal(appTarget('/home/apps/money24/../../api', ''), null);
  assert.equal(appTarget('/home/apps/money24/a/%2e/b', ''), null);
  assert.equal(appTarget('/home/apps/money24/%2E%2E/x', ''), null);
  assert.equal(appTarget('/home/apps/money24/x', 'no-question-mark'), null);
  assert.equal(appTarget(`/home/apps/money24/${'a'.repeat(1024)}`, '')?.app, 'money24');
});

test('where a sign-in may go on to: this site only', () => {
  for (const good of ['/', '/account', '/u/samdoe', '/home', '/home/apps/money24/x?y=1']) assert.equal(localPath(good), good);
  for (const bad of ['', 'https://evil.example', '//evil.example', '/\\evil.example', '/%2F%2Fevil.example', '/%5Cevil', '/x\ny', '/javascript:alert(1)', '/%E0%A4%A', `/${'a'.repeat(3000)}`, null]) assert.equal(localPath(bad), '', String(bad));
});

test('the app origins that get CORS, and nobody else', () => {
  for (const good of ['tauri://localhost', 'http://tauri.localhost', 'https://tauri.localhost', 'https://box.tail1234.ts.net', 'https://box.tail1234.ts.net:8443']) assert.equal(isAppOrigin(good), true, good);
  for (const bad of ['https://evil.example', 'https://ts.net', 'https://tail1234.ts.net', 'https://box.tail1234.ts.net.evil.example', 'http://box.tail1234.ts.net', 'https://castle.dogs.red', 'null', '', 'tauri://localhost.evil']) assert.equal(isAppOrigin(bad), false, bad);
  const headers = corsHeaders('tauri://localhost');
  assert.equal(headers['Access-Control-Allow-Origin'], 'tauri://localhost');
  assert.equal(headers['Access-Control-Allow-Credentials'], undefined);
  assert.deepEqual(corsHeaders('https://evil.example'), {});
});
