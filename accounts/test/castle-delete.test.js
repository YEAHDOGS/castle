// A castle's owner deletes it at castle.dogs.red (POST /api/door/castle/delete, lib/db.js):
// only the approved owner, from the site's own page; every row of the castle goes from D1 and
// nothing of any other castle; the name can be taken again at once.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { doorApi } from '../lib/api.js';
import { CASTLE_TABLES, castleOwner, deleteCastle } from '../lib/db.js';
import { castleNameTaken, createInvite } from '../lib/door.js';
import { makeToken, startSession } from '../lib/sessions.js';
import { BOX_KEY, addCastle, addPerson, boxReq, makeD1, makeEdge, makeEnv, req } from './helpers.js';

const SITE = 'https://castle.dogs.red';
const KEY_A = 'cd'.repeat(32);
const KEY_B = 'ef'.repeat(32);

function api(env, path, init = {}) {
  const parts = path.split('?')[0].split('/').filter(Boolean);
  return doorApi({ request: req(`${SITE}/api/door/${path}`, init), env, params: { path: parts } });
}

async function signedIn(env, db, who) {
  const person = await addPerson(db, who);
  const cookie = (await startSession(env, person.id)).cookie.split(';')[0];
  return { person, headers: { Cookie: cookie, Origin: SITE } };
}

function world() {
  const db = makeD1();
  const env = makeEnv(db, { EDGE: makeEdge({ db, uplinkFetch: async () => Response.json({ ok: true }) }) });
  return { db, env };
}

/** A box pairs itself and `who` names the castle, as in self-host.test.js. */
async function pairAs(env, who, name, key = KEY_A) {
  const started = await (await api(env, 'pair/start', { method: 'POST', body: { key, host: 'test-box' } })).json();
  const done = await api(env, 'pair', { method: 'POST', headers: who.headers, body: { code: started.user_code, name, title: `The ${name}` } });
  assert.equal(done.status, 200, `pairing ${name}`);
  return started;
}

const remove = (env, headers, body) => api(env, 'castle/delete', { method: 'POST', headers, body });
const rowsOf = async (db, table, castle) => (await db.prepare(`SELECT COUNT(*) AS n FROM ${table} WHERE castle = ?`).bind(castle).first()).n;
const boxPing = async (env, castle, secretHex) =>
  (await doorApi({ request: await boxReq(`${SITE}/api/door/box/ping`, { method: 'GET', castle, secretHex }), env, params: { path: ['box', 'ping'] } })).status;

/** A castle with everything a castle can have in D1: a member, someone waiting, invites, a page. */
async function furnish(db, castle, people) {
  const at = Math.floor(Date.now() / 1000);
  const invite = await createInvite(db, castle, { expiresIn: 3600, maxUses: 5, onePerson: false, label: 'family' });
  await createInvite(db, castle, { expiresIn: 3600 });
  let status = 'approved';
  for (const person of people) {
    await db.prepare("INSERT INTO members (castle, person, status, role, invite, asked) VALUES (?, ?, ?, 'member', ?, ?)").bind(castle, person, status, invite.id, at).run();
    status = 'pending';
  }
  await db.prepare('INSERT INTO pages (castle, doc, updated) VALUES (?, ?, ?)').bind(castle, '{"title":"Hello"}', at).run();
  await db.prepare('INSERT INTO links (hash, castle, created, expires) VALUES (?, ?, ?, ?)').bind(`h-${castle}`, castle, at, at + 600).run();
}

test('the owner deletes their castle: every row of it goes and the name is free again', async () => {
  const { db, env } = world();
  const sam = await signedIn(env, db, { id: 'p_sam', name: 'Sam', handle: 'sam' });
  const alex = await signedIn(env, db, { id: 'p_alex', name: 'Alex', handle: 'alex' });
  await addPerson(db, { id: 'p_kit', name: 'Kit', handle: 'kit' });
  await pairAs(env, sam, 'ralph-vm');
  await furnish(db, 'ralph-vm', ['p_alex', 'p_kit']);
  assert.equal(await castleOwner(db, 'ralph-vm'), 'p_sam');
  assert.equal(await boxPing(env, 'ralph-vm', KEY_A), 200);
  assert.equal(await castleNameTaken(db, 'ralph-vm'), 'That name is taken.');

  const res = await remove(env, sam.headers, { castle: 'ralph-vm', confirm: 'ralph-vm' });
  assert.equal(res.status, 200);
  assert.deepEqual(await res.json(), { ok: true, castle: 'ralph-vm', removed: { members: 3, invites: 2, boxKeys: 1, pages: 1 } });

  assert.equal(await db.prepare('SELECT name FROM castles WHERE name = ?').bind('ralph-vm').first(), null);
  for (const table of CASTLE_TABLES) assert.equal(await rowsOf(db, table, 'ralph-vm'), 0, table);
  assert.equal(await castleOwner(db, 'ralph-vm'), null);
  // The people are still people; only their place in this castle went.
  assert.equal((await db.prepare('SELECT COUNT(*) AS n FROM people').first()).n, 3);
  const me = await (await api(env, 'me', { headers: sam.headers })).json();
  assert.deepEqual(me.castles, []);
  // The box's secret is not known here any more: its calls are no box's.
  assert.equal(await boxPing(env, 'ralph-vm', KEY_A), 401);
  // What happened is kept.
  const event = await db.prepare("SELECT person FROM events WHERE castle = ? AND what = 'castle.deleted'").bind('ralph-vm').first();
  assert.equal(event.person, 'p_sam');
  // Deleting it again: there is no such castle.
  assert.equal((await remove(env, sam.headers, { castle: 'ralph-vm', confirm: 'ralph-vm' })).status, 404);

  // The name is free: someone else pairs a new box as the same name, with its own secret.
  assert.equal(await castleNameTaken(db, 'ralph-vm'), '');
  await pairAs(env, alex, 'ralph-vm', KEY_B);
  assert.equal(await castleOwner(db, 'ralph-vm'), 'p_alex');
  assert.equal(await boxPing(env, 'ralph-vm', KEY_B), 200);
  assert.equal(await boxPing(env, 'ralph-vm', KEY_A), 401, 'the old box is not the new castle');
  assert.equal(await rowsOf(db, 'members', 'ralph-vm'), 1, 'nobody from the castle before is in the new one');
  assert.equal(await rowsOf(db, 'invites', 'ralph-vm'), 0);
});

test('nobody but the approved owner can delete a castle', async () => {
  const { db, env } = world();
  const sam = await signedIn(env, db, { id: 'p_sam', name: 'Sam', handle: 'sam' });
  const alex = await signedIn(env, db, { id: 'p_alex', name: 'Alex', handle: 'alex' });
  const kit = await signedIn(env, db, { id: 'p_kit', name: 'Kit', handle: 'kit' });
  const stranger = await signedIn(env, db, { id: 'p_zed', name: 'Zed', handle: 'zed' });
  await pairAs(env, sam, 'sams-place');
  await pairAs(env, stranger, 'zeds-place', KEY_B);
  await furnish(db, 'sams-place', ['p_alex', 'p_kit']);
  const before = {};
  for (const table of CASTLE_TABLES) before[table] = await rowsOf(db, table, 'sams-place');
  const body = { castle: 'sams-place', confirm: 'sams-place' };

  // An approved member, someone waiting, and the owner of another castle: each refused.
  for (const who of [alex, kit, stranger]) {
    const res = await remove(env, who.headers, body);
    assert.equal(res.status, 403, who.person.id);
    assert.match((await res.json()).error, /Only the owner/);
  }
  // Signed out.
  assert.equal((await remove(env, { Origin: SITE }, body)).status, 401);
  // From another site, with the owner's cookie (a forged form): refused before anything is read.
  assert.equal((await remove(env, { ...sam.headers, Origin: 'https://evil.example' }, body)).status, 403);
  assert.equal((await remove(env, { Cookie: sam.headers.Cookie }, body)).status, 403, 'a write that does not say where it comes from');
  // An app's token, even the owner's: deleting is done on the site's own page.
  const { token } = await makeToken(env, sam.person.id, 'Castle on a phone');
  const viaApp = await remove(env, { Authorization: `Bearer ${token}`, Origin: 'tauri://localhost' }, body);
  assert.equal(viaApp.status, 403);
  assert.equal((await remove(env, { Authorization: `Bearer ${token}` }, body)).status, 403);
  // A box, with its own secret: a box cannot delete its castle either.
  const boxed = await doorApi({
    request: await boxReq(`${SITE}/api/door/box/castle/delete`, { castle: 'sams-place', secretHex: KEY_A, body }),
    env,
    params: { path: ['box', 'castle', 'delete'] },
  });
  assert.equal(boxed.status, 404);

  // Nothing went.
  for (const table of CASTLE_TABLES) assert.equal(await rowsOf(db, table, 'sams-place'), before[table], table);
  assert.equal(await castleOwner(db, 'sams-place'), 'p_sam');
  assert.equal(await boxPing(env, 'sams-place', KEY_A), 200);
  const refused = await db.prepare("SELECT COUNT(*) AS n FROM events WHERE castle = ? AND what = 'castle.delete.refused'").bind('sams-place').first();
  assert.equal(refused.n, 3);
});

test('an owner whose claim the box has not confirmed is not the owner yet', async () => {
  const { db, env } = world();
  const sam = await signedIn(env, db, { id: 'p_sam', name: 'Sam', handle: 'sam' });
  await addCastle(db, 'tree-house', 'Tree House');
  await db.prepare('INSERT INTO box_keys (castle, key, created) VALUES (?, ?, unixepoch())').bind('tree-house', KEY_A).run();
  await db.prepare("INSERT INTO members (castle, person, status, role, invite, asked) VALUES (?, ?, 'pending', 'owner', NULL, unixepoch())").bind('tree-house', 'p_sam').run();
  assert.equal(await castleOwner(db, 'tree-house'), null);
  assert.equal((await remove(env, sam.headers, { castle: 'tree-house', confirm: 'tree-house' })).status, 403);
  assert.deepEqual(await deleteCastle(env, db, 'tree-house', 'p_sam'), { error: 'forbidden' });
  // The box confirms the claim: now they are.
  await db.prepare("UPDATE members SET status = 'approved' WHERE castle = ? AND person = ?").bind('tree-house', 'p_sam').run();
  assert.equal((await remove(env, sam.headers, { castle: 'tree-house', confirm: 'tree-house' })).status, 200);
  assert.equal(await castleNameTaken(db, 'tree-house'), '');
});

test('the name must be sent twice, and be a castle', async () => {
  const { db, env } = world();
  const sam = await signedIn(env, db, { id: 'p_sam', name: 'Sam', handle: 'sam' });
  await pairAs(env, sam, 'sams-place');
  for (const body of [{ castle: 'sams-place' }, { castle: 'sams-place', confirm: 'Sams-Place' }, { castle: 'sams-place', confirm: true }, { castle: 'sams-place', confirm: '' }]) {
    const res = await remove(env, sam.headers, body);
    assert.equal(res.status, 400, JSON.stringify(body));
    assert.match((await res.json()).error, /send its name again/);
  }
  // A form is not how this is asked.
  const form = await remove(env, { ...sam.headers, 'Content-Type': 'application/x-www-form-urlencoded' }, 'castle=sams-place&confirm=sams-place');
  assert.equal(form.status, 400);
  // No such castle, a name that cannot be one, a reserved name, something that is not a name.
  for (const castle of ['not-there', 'ab', 'pair', "x' OR '1'='1", '', 42, null, ['sams-place']]) {
    const res = await remove(env, sam.headers, { castle, confirm: castle });
    assert.equal(res.status, 404, JSON.stringify(castle));
  }
  assert.equal((await api(env, 'castle/delete', { headers: sam.headers })).status, 404, 'GET is not a way to delete');
  assert.equal(await castleOwner(db, 'sams-place'), 'p_sam');
  assert.equal(await rowsOf(db, 'box_keys', 'sams-place'), 1);
});

test("deleting one castle leaves every other castle's rows alone", async () => {
  const { db, env } = world();
  const sam = await signedIn(env, db, { id: 'p_sam', name: 'Sam', handle: 'sam' });
  await addPerson(db, { id: 'p_alex', name: 'Alex', handle: 'alex' });
  await pairAs(env, sam, 'first-castle');
  await pairAs(env, sam, 'first-castle-2', KEY_B);
  await furnish(db, 'first-castle', ['p_alex']);
  await furnish(db, 'first-castle-2', ['p_alex']);
  const before = {};
  for (const table of CASTLE_TABLES) before[table] = await rowsOf(db, table, 'first-castle-2');

  assert.equal((await remove(env, sam.headers, { castle: 'first-castle', confirm: 'first-castle' })).status, 200);

  for (const table of CASTLE_TABLES) {
    assert.equal(await rowsOf(db, table, 'first-castle'), 0, table);
    assert.equal(await rowsOf(db, table, 'first-castle-2'), before[table], `${table} of the other castle`);
    assert.ok(before[table] > 0, `${table} was there to lose`);
  }
  assert.deepEqual(await db.prepare('SELECT name, reach FROM castles').all(), { results: [{ name: 'first-castle-2', reach: 'uplink' }] });
  assert.equal(await boxPing(env, 'first-castle-2', KEY_B), 200);
  const me = await (await api(env, 'me', { headers: sam.headers })).json();
  assert.deepEqual(me.castles.map((c) => c.name), ['first-castle-2']);
});

test('a castle linked by hand (DOOR_BOX_KEYS) is not deleted here', async () => {
  const { db, env } = world();
  const sam = await signedIn(env, db, { id: 'p_sam', name: 'Sam', handle: 'sam' });
  await addCastle(db, 'home', 'Home');
  await db.prepare("INSERT INTO members (castle, person, status, role, invite, asked, decided) VALUES ('home', 'p_sam', 'approved', 'owner', NULL, unixepoch(), unixepoch())").run();
  await furnish(db, 'home', []);
  const res = await remove(env, sam.headers, { castle: 'home', confirm: 'home' });
  assert.equal(res.status, 409);
  assert.match((await res.json()).error, /linked by hand/);
  assert.deepEqual(await deleteCastle(env, db, 'home', 'p_sam'), { error: 'fixed' });
  assert.equal(await castleOwner(db, 'home'), 'p_sam');
  assert.equal(await rowsOf(db, 'invites', 'home'), 2);
  assert.equal(await rowsOf(db, 'pages', 'home'), 1);
  assert.equal(await boxPing(env, 'home', BOX_KEY), 200);
});

test('an ownership that changes while the castle is being deleted removes nothing', async () => {
  const { db, env } = world();
  const sam = await signedIn(env, db, { id: 'p_sam', name: 'Sam', handle: 'sam' });
  await addPerson(db, { id: 'p_alex', name: 'Alex', handle: 'alex' });
  await pairAs(env, sam, 'sams-place');
  await furnish(db, 'sams-place', ['p_alex']);
  const before = {};
  for (const table of CASTLE_TABLES) before[table] = await rowsOf(db, table, 'sams-place');
  // Between the look and the batch, the box turns the owner out.
  const racing = {
    prepare: (text) => db.prepare(text),
    batch: async (list) => {
      db.sql.exec("UPDATE members SET status = 'denied' WHERE castle = 'sams-place' AND person = 'p_sam'");
      return db.batch(list);
    },
  };
  const res = await doorApi({
    request: req(`${SITE}/api/door/castle/delete`, { method: 'POST', headers: sam.headers, body: { castle: 'sams-place', confirm: 'sams-place' } }),
    env: { ...env, DB: racing },
    params: { path: ['castle', 'delete'] },
  });
  assert.equal(res.status, 409);
  assert.match((await res.json()).error, /Nothing was removed/);
  for (const table of CASTLE_TABLES) assert.equal(await rowsOf(db, table, 'sams-place'), before[table], table);
  assert.ok(await db.prepare('SELECT name FROM castles WHERE name = ?').bind('sams-place').first());
  assert.equal((await db.prepare("SELECT COUNT(*) AS n FROM events WHERE what = 'castle.deleted'").first()).n, 0, 'nothing was deleted, so nothing says so');
  // They are no longer the owner, so asking again is refused outright.
  db.sql.exec("UPDATE members SET status = 'approved' WHERE castle = 'sams-place' AND person = 'p_sam'");
  assert.deepEqual(await deleteCastle(env, racing, 'sams-place', 'p_sam'), { error: 'changed' });
  assert.equal((await remove(env, sam.headers, { castle: 'sams-place', confirm: 'sams-place' })).status, 403);
});

test('deleteCastle refuses what is not a person or a castle', async () => {
  const { db, env } = world();
  const sam = await signedIn(env, db, { id: 'p_sam', name: 'Sam', handle: 'sam' });
  await pairAs(env, sam, 'sams-place');
  assert.deepEqual(await deleteCastle(env, db, 'sams-place', ''), { error: 'forbidden' });
  assert.deepEqual(await deleteCastle(env, db, 'sams-place', null), { error: 'forbidden' });
  assert.deepEqual(await deleteCastle(env, db, 'sams-place', 'p'.repeat(200)), { error: 'forbidden' });
  assert.deepEqual(await deleteCastle(env, db, 'SAMS-PLACE', 'p_sam'), { error: 'missing' });
  assert.deepEqual(await deleteCastle(env, db, 'account', 'p_sam'), { error: 'missing' });
  assert.deepEqual(await deleteCastle(env, db, 'nobody-home', 'p_sam'), { error: 'missing' });
  assert.equal(await castleOwner(db, 'sams-place'), 'p_sam');
  assert.equal(await castleOwner(db, 'not a name'), null);
});

test('a database from before a table was made still deletes what is there', async () => {
  const { db, env } = world();
  const sam = await signedIn(env, db, { id: 'p_sam', name: 'Sam', handle: 'sam' });
  await pairAs(env, sam, 'sams-place');
  db.sql.exec('DROP TABLE links');
  const done = await deleteCastle(env, db, 'sams-place', 'p_sam');
  assert.deepEqual(done, { castle: 'sams-place', removed: { members: 1, invites: 0, boxKeys: 1, pages: 0 } });
  assert.equal(await castleNameTaken(db, 'sams-place'), '');
});
