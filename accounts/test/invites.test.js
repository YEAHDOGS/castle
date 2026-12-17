// Invites: ?k= only (ignoring all other params), legacy ?join= 301 redirect,
// POST box/invites & POST box/invites/edit (box-signed only), expiry/maxUses/onePerson
// atomic enforcement, and XSS escaping of note & summary.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { DAY_SECONDS } from '../lib/util.js';
import { doorApi } from '../lib/api.js';
import { castleHome, castleInvite, signInContext, ssoCallback } from '../lib/routes.js';
import { createInvite, liveInvite, useInvite } from '../lib/door.js';
import { startSession } from '../lib/sessions.js';
import { forgetKeys } from '../lib/clerk.js';
import { addCastle, addPerson, boxReq, extractCookie, fakeClerkFetch, makeD1, makeEnv, makeKeys, makeToken, nextFn, req } from './helpers.js';

test('POST box/invites validates bounds (max 90d, maxUses 1..50, onePerson default true) and POST box/invites/edit is box-signed only', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  await addCastle(db, 'home', 'Home');

  // Reject > 90 days and maxUses > 50.
  const tooLong = await doorApi({
    request: await boxReq('https://castle.dogs.red/api/door/box/invites', { body: { expiresIn: 91 * DAY_SECONDS } }),
    env,
    params: { path: ['box', 'invites'] },
  });
  assert.equal(tooLong.status, 400);

  const tooMany = await doorApi({
    request: await boxReq('https://castle.dogs.red/api/door/box/invites', { body: { expiresIn: 3600, maxUses: 51 } }),
    env,
    params: { path: ['box', 'invites'] },
  });
  assert.equal(tooMany.status, 400);

  // Create rich invite with defaults (maxUses=1, onePerson=true), note, label, summary.
  const made = await doorApi({
    request: await boxReq('https://castle.dogs.red/api/door/box/invites', {
      body: {
        expiresIn: 7 * DAY_SECONDS,
        label: 'Mom private label',
        note: 'Welcome to our family photos!',
        summary: ['Shared folder: add files', 'Money24 (needs approval of each device)'],
      },
    }),
    env,
    params: { path: ['box', 'invites'] },
  });
  assert.equal(made.status, 200);
  const created = await made.json();
  assert.equal(created.invite.maxUses, 1);
  assert.equal(created.invite.onePerson, true);
  assert.equal(created.invite.label, 'Mom private label');
  assert.equal(created.invite.note, 'Welcome to our family photos!');
  assert.deepEqual(created.invite.summary, ['Shared folder: add files', 'Money24 (needs approval of each device)']);
  assert.equal(created.url, `https://castle.dogs.red/home/invite?k=${created.invite.key}`);

  // Unsigned call to box/invites/edit is refused (401).
  const unsigned = await doorApi({
    request: req('https://castle.dogs.red/api/door/box/invites/edit', { method: 'POST', body: { id: created.invite.id, maxUses: 10 } }),
    env,
    params: { path: ['box', 'invites', 'edit'] },
  });
  assert.equal(unsigned.status, 401);

  // Box-signed edit updates fields cleanly.
  const edited = await doorApi({
    request: await boxReq('https://castle.dogs.red/api/door/box/invites/edit', {
      body: {
        id: created.invite.id,
        label: 'Updated label',
        maxUses: 5,
        onePerson: false,
        note: 'Updated note',
        summary: ['Shared folder: view only'],
      },
    }),
    env,
    params: { path: ['box', 'invites', 'edit'] },
  });
  assert.equal(edited.status, 200);
  const editedBody = await edited.json();
  assert.equal(editedBody.invite.label, 'Updated label');
  assert.equal(editedBody.invite.maxUses, 5);
  assert.equal(editedBody.invite.onePerson, false);
  assert.equal(editedBody.invite.note, 'Updated note');
  assert.deepEqual(editedBody.invite.summary, ['Shared folder: view only']);
});

test('invite page reads only ?k=, redirects legacy ?join=, hides owner label, and escapes XSS in note and summary', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  await addCastle(db, 'home', 'Home');

  const inv = await createInvite(db, 'home', {
    expiresIn: 3600,
    label: 'TOP-SECRET-OWNER-LABEL',
    note: 'Hi <img src=x onerror=alert(1)> & welcome!',
    summary: ['Shared <script>evil()</script>', 'Photos: view'],
  });

  // Legacy ?join= redirects 301 to /home/invite?k=... dropping extra params.
  const legacy = await castleHome({
    request: req(`https://castle.dogs.red/home?join=${inv.key}&role=owner&grants=all`),
    env,
    params: { name: 'home' },
    next: nextFn,
  });
  assert.equal(legacy.status, 301);
  assert.equal(legacy.headers.get('Location'), `/home/invite?k=${encodeURIComponent(inv.key)}`);

  // Invite page ignores injected query params, never leaks owner label, and escapes note + summary.
  const page = await castleInvite({
    request: req(`https://castle.dogs.red/home/invite?k=${inv.key}&grants=admin&note=INJECTED&role=owner`),
    env,
    params: { name: 'home' },
    next: nextFn,
  });
  assert.equal(page.status, 200);
  const html = await page.text();
  assert.ok(!html.includes('TOP-SECRET-OWNER-LABEL'), 'owner-only label must never appear on invite page');
  assert.ok(!html.includes('INJECTED'), 'query params other than ?k= must be ignored');
  assert.ok(!html.includes('<img src=x onerror=alert(1)>'), 'note HTML must be escaped');
  assert.ok(!html.includes('<script>evil()</script>'), 'summary HTML must be escaped');
  assert.match(html, /&#60;img src=x onerror=alert\(1\)&#62;/);
  assert.match(html, /Shared &#60;script&#62;evil\(\)&#60;\/script&#62;/);
  assert.match(html, /Photos: view/);
});

test('atomic onePerson binding, maxUses cap, and expiry prevent races and second-person use', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  await addCastle(db, 'home', 'Home');
  const p1 = await addPerson(db, { id: 'p_1', name: 'One', handle: 'personone' });
  const p2 = await addPerson(db, { id: 'p_2', name: 'Two', handle: 'persontwo' });
  const p3 = await addPerson(db, { id: 'p_3', name: 'Three', handle: 'personthree' });

  // onePerson = true with maxUses = 5: only the FIRST person can bind/use it!
  const onePersonInv = await createInvite(db, 'home', { expiresIn: 3600, maxUses: 5, onePerson: true });
  const [r1, r2] = await Promise.all([
    useInvite(db, onePersonInv, 'home', p1.id),
    useInvite(db, onePersonInv, 'home', p2.id),
  ]);
  const winners = [r1, r2].filter((s) => s === 'pending');
  const losers = [r1, r2].filter((s) => s === '');
  assert.equal(winners.length, 1, 'exactly one person wins the onePerson race');
  assert.equal(losers.length, 1, 'second person must be rejected even with maxUses=5');

  // For the loser visiting the invite page, it renders as ended (410).
  const loserId = r1 === '' ? p1.id : p2.id;
  const loserCookie = (await startSession(env, loserId)).cookie.split(';')[0];
  const endedPage = await castleInvite({
    request: req(`https://castle.dogs.red/home/invite?k=${onePersonInv.key}`, { headers: { Cookie: loserCookie } }),
    env,
    params: { name: 'home' },
    next: nextFn,
  });
  assert.equal(endedPage.status, 410);

  // maxUses = 1 with onePerson = false: only one person succeeds in a race.
  const db2 = makeD1();
  await addCastle(db2, 'home', 'Home');
  await addPerson(db2, { id: 'p_1', name: 'One', handle: 'one' });
  await addPerson(db2, { id: 'p_2', name: 'Two', handle: 'two' });
  await addPerson(db2, { id: 'p_3', name: 'Three', handle: 'three' });
  const capOne = await createInvite(db2, 'home', { expiresIn: 3600, maxUses: 1, onePerson: false });
  const results = await Promise.all([
    useInvite(db2, capOne, 'home', p1.id),
    useInvite(db2, capOne, 'home', p2.id),
    useInvite(db2, capOne, 'home', p3.id),
  ]);
  assert.equal(results.filter((s) => s === 'pending').length, 1);
  assert.equal(results.filter((s) => s === '').length, 2);

  // Expired invite cannot be used.
  const baseAt = Math.floor(Date.now() / 1000);
  const shortInv = await createInvite(db2, 'home', { expiresIn: 60, maxUses: 5, onePerson: false }, baseAt);
  assert.equal(await liveInvite(db2, 'home', shortInv.key, p3.id, baseAt + 61), null);
  assert.equal(await useInvite(db2, shortInv, 'home', p3.id, baseAt + 61), '');
});

test('POST box/invites with an email has Clerk send the invitation to the invite link, and never stores the address', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  await addCastle(db, 'home', 'Home');
  const sent = [];
  const realFetch = globalThis.fetch;
  globalThis.fetch = async (url, init = {}) => {
    if (String(url) !== 'https://api.clerk.com/v1/invitations') return new Response('not here', { status: 404 });
    const body = JSON.parse(init.body);
    sent.push({ auth: init.headers.Authorization, body });
    if (body.email_address === 'has@example.com') return Response.json({ errors: [{ code: 'form_identifier_exists' }] }, { status: 422 });
    return Response.json({ id: 'inv_1', status: 'pending' });
  };
  const make = async (body) => {
    const res = await doorApi({ request: await boxReq('https://castle.dogs.red/api/door/box/invites', { body }), env, params: { path: ['box', 'invites'] } });
    return { status: res.status, body: await res.json() };
  };
  try {
    const mailed = await make({ expiresIn: DAY_SECONDS, label: 'Mom', email: ' mom@example.com ' });
    assert.equal(mailed.status, 200);
    assert.equal(mailed.body.emailed, true);
    assert.equal(sent[0].auth, 'Bearer sk_test_not_a_real_key');
    assert.deepEqual(sent[0].body, { email_address: 'mom@example.com', redirect_url: mailed.body.url, notify: true, ignore_existing: true });

    const already = await make({ expiresIn: DAY_SECONDS, email: 'has@example.com' });
    assert.equal(already.status, 200, 'the invite is still made');
    assert.equal(already.body.emailed, false);
    assert.equal(already.body.emailExists, true);
    assert.match(already.body.emailError, /already have a Castle account/);

    const bad = await make({ expiresIn: DAY_SECONDS, email: 'not an address' });
    assert.equal(bad.body.emailed, false);
    assert.equal(bad.body.emailExists, false);
    assert.equal(sent.length, 2, 'a bad address never reaches Clerk');

    const plain = await make({ expiresIn: DAY_SECONDS });
    assert.equal(plain.body.emailed, undefined);
    assert.equal(sent.length, 2);
  } finally {
    globalThis.fetch = realFetch;
  }
  const tables = (await db.prepare("SELECT name FROM sqlite_master WHERE type = 'table'").all()).results.map((row) => row.name);
  for (const table of tables) {
    const rows = (await db.prepare(`SELECT * FROM "${table}"`).all()).results;
    assert.ok(!JSON.stringify(rows).includes('example.com'), `${table} keeps no address`);
  }
});

test('a failed join costs no use, and simultaneous retries by one person cost just one', async () => {
  const db = makeD1();
  await addCastle(db, 'home', 'Home');
  const { id } = await addPerson(db, { id: 'p_1', name: 'One', handle: 'one' });
  const invite = await createInvite(db, 'home', { expiresIn: 3600 });
  const join = () => useInvite(db, invite, 'home', id);
  db.sql.exec("CREATE TRIGGER fail BEFORE INSERT ON members BEGIN SELECT RAISE(ABORT, 'full'); END");
  await assert.rejects(join, /full/);
  assert.ok(await liveInvite(db, 'home', invite.key, id));
  db.sql.exec('DROP TRIGGER fail');
  assert.deepEqual(await Promise.all([join(), join()]), ['pending', 'pending']);
  assert.equal(await join(), 'pending');
  assert.equal(db.sql.prepare('SELECT uses FROM invites').get().uses, 1);
  db.sql.exec("UPDATE members SET status = 'denied', decided = 1");
  const fresh = await createInvite(db, 'home', { expiresIn: 3600, maxUses: 3 });
  const retry = () => useInvite(db, fresh, 'home', id);
  assert.deepEqual(await Promise.all([retry(), retry()]), ['pending', 'pending']);
  assert.equal(db.sql.prepare('SELECT uses FROM invites WHERE id = ?').get(fresh.id).uses, 1);
});

test('an already-signed-in browser sees which account will join before a one-use invite is spent', async () => {
  const db = makeD1();
  const env = makeEnv(db);
  await addCastle(db, 'home', 'Home');
  const inv = await createInvite(db, 'home', { expiresIn: 3600, maxUses: 1, onePerson: true });

  // 1. Signed-out invite page gives an already-signed-in Clerk browser confirm=1 (never silently spends).
  const anonPage = await castleInvite({
    request: req(`https://castle.dogs.red/home/invite?k=${inv.key}`),
    env,
    params: { name: 'home' },
    next: nextFn,
  });
  assert.equal(anonPage.status, 200);
  const anonHtml = await anonPage.text();
  assert.ok(anonHtml.includes(`confirmDone`), 'invite sign-in script includes confirmDone path');
  assert.ok(anonHtml.includes(`confirm=1`), 'confirmDone routes through confirm=1');
  assert.ok(anonHtml.includes('Sign out and create new account'), 'newcomer ticket offers sign-out choice if Clerk already has a session');

  // 2. /sso-callback?castle=home&k=...&confirm=1 parses confirm: true.
  const parsed = signInContext(new URL(`https://castle.dogs.red/sso-callback?castle=home&k=${inv.key}&confirm=1`).searchParams);
  assert.deepEqual(parsed, { castle: 'home', invite: inv.key, confirm: true });
  const cb = await ssoCallback({ request: req(`https://castle.dogs.red/sso-callback?castle=home&k=${inv.key}&confirm=1`), env });
  assert.equal(cb.status, 200);
  assert.match(await cb.text(), /"confirm":true/);

  // 3. Trading an existing Clerk session with confirm: true creates the Castle session WITHOUT spending the invite.
  const keys = await makeKeys();
  const realFetch = globalThis.fetch;
  globalThis.fetch = fakeClerkFetch(keys, {
    user_alice: { id: 'user_alice', username: 'alice', first_name: 'Alice', last_name: null, password_enabled: true, external_accounts: [] },
  });
  forgetKeys();
  try {
    const signed = await doorApi({
      request: req('https://castle.dogs.red/api/door/session', {
        method: 'POST',
        headers: { Origin: 'https://castle.dogs.red', Authorization: `Bearer ${await makeToken(keys, { sub: 'user_alice' })}` },
        body: { castle: 'home', invite: inv.key, confirm: true },
      }),
      env,
      params: { path: ['session'] },
    });
    assert.equal(signed.status, 200);
    const { next } = await signed.json();
    assert.equal(next, `/home/invite?k=${inv.key}`);
    const cookie = extractCookie(signed);
    assert.ok(cookie);
    assert.equal(db.sql.prepare('SELECT uses FROM invites WHERE id = ?').get(inv.id).uses, 0, 'invite is NOT spent before confirmation');
    assert.equal(db.sql.prepare('SELECT COUNT(*) AS n FROM members WHERE castle = ?').get('home').n, 0);

    // 4. Landing on the invite page signed in shows clearly which account will join, still without spending the invite.
    const confirmPage = await castleInvite({
      request: req(`https://castle.dogs.red/home/invite?k=${inv.key}`, { headers: { Cookie: cookie } }),
      env,
      params: { name: 'home' },
      next: nextFn,
    });
    assert.equal(confirmPage.status, 200);
    const confirmHtml = await confirmPage.text();
    assert.match(confirmHtml, /Join as Alice/);
    assert.match(confirmHtml, /@alice/);
    assert.match(confirmHtml, /action="\/api\/door\/join"/);
    assert.equal(db.sql.prepare('SELECT uses FROM invites WHERE id = ?').get(inv.id).uses, 0, 'GET confirm page never spends the invite');

    // 5. Submitting the explicit Join confirmation spends the invite once and creates the pending request.
    const joined = await doorApi({
      request: new Request('https://castle.dogs.red/api/door/join', {
        method: 'POST',
        headers: {
          Origin: 'https://castle.dogs.red',
          Cookie: cookie,
          'CF-Connecting-IP': '203.0.113.9',
          'Content-Type': 'application/x-www-form-urlencoded',
        },
        body: new URLSearchParams({ castle: 'home', k: inv.key }).toString(),
      }),
      env,
      params: { path: ['join'] },
    });
    assert.equal(joined.status, 303);
    assert.equal(db.sql.prepare('SELECT uses FROM invites WHERE id = ?').get(inv.id).uses, 1);
    assert.equal(db.sql.prepare('SELECT status FROM members WHERE castle = ?').get('home').status, 'pending');
  } finally {
    globalThis.fetch = realFetch;
    forgetKeys();
  }
});
