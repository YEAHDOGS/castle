// The tutorials an account has had are kept with the account (GET and POST
// /api/door/tutorials): the same on every device, never another person's, and for good.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { doorApi } from '../lib/api.js';
import { startSession } from '../lib/sessions.js';
import { MIGRATIONS, addPerson, makeD1, makeEdge, makeEnv, req } from './helpers.js';

const SITE = 'https://castle.dogs.red';

function world() {
  const db = makeD1();
  return { db, env: makeEnv(db, { EDGE: makeEdge({ db }) }) };
}

const call = (env, init = {}) => doorApi({ request: req(`${SITE}/api/door/tutorials`, init), env, params: { path: ['tutorials'] } });

async function device(env, person) {
  const cookie = (await startSession(env, person.id)).cookie.split(';')[0];
  return { Cookie: cookie, Origin: SITE };
}

test('a tutorial had on one device is had on every other', async () => {
  const { db, env } = world();
  const mom = await addPerson(db, { id: 'person_mom', handle: 'mom' });
  const laptop = await device(env, mom);
  assert.deepEqual(await (await call(env, { headers: laptop })).json(), { all: false, seen: [] });
  for (const section of ['home', 'storage', 'home']) assert.equal((await call(env, { method: 'POST', headers: laptop, body: { section } })).status, 200);
  const phone = await device(env, mom);
  assert.deepEqual(await (await call(env, { headers: phone })).json(), { all: false, seen: ['home', 'storage'] });
});

test('skipping ends every tutorial for good, and nobody else\'s', async () => {
  const { db, env } = world();
  const mom = await device(env, await addPerson(db, { id: 'person_mom', handle: 'mom' }));
  const ralph = await device(env, await addPerson(db, { id: 'person_ralph', handle: 'ralph' }));
  assert.deepEqual(await (await call(env, { method: 'POST', headers: mom, body: { all: true } })).json(), { all: true, seen: [] });
  await call(env, { method: 'POST', headers: mom, body: { section: 'home' } });
  assert.equal((await (await call(env, { headers: mom })).json()).all, true, 'a later section does not undo it');
  assert.deepEqual(await (await call(env, { headers: ralph })).json(), { all: false, seen: [] });
});

test('only a signed-in person, from the site itself, with a section that could be one', async () => {
  const { db, env } = world();
  const mom = await device(env, await addPerson(db, { id: 'person_mom', handle: 'mom' }));
  assert.equal((await call(env)).status, 401);
  assert.equal((await call(env, { method: 'POST', headers: { ...mom, Origin: 'https://evil.example' }, body: { all: true } })).status, 403);
  for (const section of ['', 'all', 'two words', 'X', 7, 'a'.repeat(40)]) {
    assert.equal((await call(env, { method: 'POST', headers: mom, body: { section } })).status, 400, String(section));
  }
  assert.deepEqual(await (await call(env, { headers: mom })).json(), { all: false, seen: [] });
});

test('everyone who had an account before this has seen them all', async () => {
  const { db, env } = world();
  const old = await addPerson(db);
  const sql = readFileSync(join(MIGRATIONS, '0005_tutorials.sql'), 'utf8');
  await db.prepare(/UPDATE people[^;]+/.exec(sql)[0]).bind().run();
  assert.equal((await (await call(env, { headers: await device(env, old) })).json()).all, true);
});
