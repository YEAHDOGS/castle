// Invites: ?k= only (ignoring all other params), legacy ?join= 301 redirect,
// POST box/invites & POST box/invites/edit (box-signed only), expiry/maxUses/onePerson
// atomic enforcement, and XSS escaping of note & summary.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { DAY_SECONDS } from '../lib/util.js';
import { doorApi } from '../lib/api.js';
import { castleHome, castleInvite } from '../lib/routes.js';
import { createInvite, liveInvite, useInvite } from '../lib/door.js';
import { startSession } from '../lib/sessions.js';
import { addCastle, addPerson, boxReq, makeD1, makeEnv, nextFn, req } from './helpers.js';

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
