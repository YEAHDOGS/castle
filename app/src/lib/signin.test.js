// node --test src/lib/signin.test.js
//
// The app's sign-in against a pretend castle.dogs.red and a pretend castle door: every call goes
// through a mocked fetch, so the wire shapes of the accounts contract are what is tested.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createCloud, enterDoor, linkAddress, cleanDoor, providerWords, personPage, formatCastleName, castleNameProblem, isValidCastleName, ACCOUNT_URL, WORDS } from './cloud.js';
import { SignIn, SIGNIN_WORDS, castleNote } from './signin.js';

// A castle's door lives under its own path on castle.dogs.red (the edge forwards it to the box).
const DOOR = 'https://castle.dogs.red/home';
const json = (status, body) => ({ ok: status >= 200 && status < 300, status, json: async () => body });

/** A castle.dogs.red and a door that answer from a script, and remember what they were asked. */
function world(script = {}) {
  const asked = [];
  let clock = 1_000_000;
  let kept = script.kept || null;
  const opened = [];
  const polls = [...(script.polls || [{ status: 'pending' }, { status: 'approved', token: 'app-token-1', person: { id: 'p1', name: 'Ada' } }])];
  const fetcher = async (url, init = {}) => {
    const body = init.body ? JSON.parse(init.body) : undefined;
    const auth = init.headers?.Authorization || '';
    asked.push({ url, method: init.method || 'GET', body, auth, credentials: init.credentials });
    const reply = script.reply?.(url, { body, auth });
    if (reply === 'offline') throw new TypeError('Failed to fetch');
    if (reply) return reply;
    if (url === 'https://castle.dogs.red/api/door/device/start') return json(200, { device_code: 'dev-code', user_code: 'BCDF-GHJK', url: 'https://castle.dogs.red/link?code=BCDF-GHJK', interval: 3, expires_in: 600 });
    if (url === 'https://castle.dogs.red/api/door/device/poll') {
      const next = polls.length > 1 ? polls.shift() : polls[0];
      if (next === 'offline') throw new TypeError('Failed to fetch');
      return next.http ? json(next.http, next.body || {}) : json(200, next);
    }
    if (url === 'https://castle.dogs.red/api/door/me') return json(200, { person: { id: 'p1', name: 'Ada' }, castles: script.castles || [{ name: 'home', title: 'Home', status: 'approved', role: 'member' }] });
    // Each castle's door is its own path (cloud.js cleanDoor refuses another castle's).
    if (url === 'https://castle.dogs.red/api/door/enter') return json(200, { door: `https://castle.dogs.red/${body.castle}`, ticket: 'ticket.sig' });
    if (url === 'https://castle.dogs.red/api/door/signout') return json(200, { ok: true });
    if (url === `${DOOR}/api/v1/enter`) return json(200, { nonce: 'a'.repeat(64) });
    if (url === `${DOOR}/api/v1/prove`) return json(200, { sessionId: 'id', session: 'door-session', person: { id: 'ada', name: 'Ada' }, castle: 'home', grants: { storage: { shared: 'write', home: 'none', folders: [] }, apps: ['storage'] } });
    return json(404, { error: 'not found' });
  };
  const entered = [];
  const states = [];
  const signIn = new SignIn({
    cloud: createCloud({ fetch: fetcher }),
    enterDoor: (door, ticket, options) => enterDoor(door, ticket, { ...options, fetch: fetcher, getKey: async () => ({ publicKey: "key", sign: async () => "proof" }), remember: async () => {} }),
    open: (url) => {
      opened.push(url);
      return script.browser !== false;
    },
    sleep: async (ms) => {
      clock += ms;
      script.onSleep?.(signIn);
    },
    now: () => clock,
    tokens: { read: () => kept, write: (v) => (kept = v), clear: () => (kept = null) },
    deviceName: () => 'Castle app on Windows',
    entered: async (e) => {
      entered.push(e);
    },
    onChange: (s) => states.push(s.phase),
  });
  return { signIn, asked, opened, entered, states, kept: () => kept, calls: (part) => asked.filter((a) => a.url.includes(part)) };
}

test('a provider button: codes, the browser, polling, the token, straight into the only castle', async () => {
  const w = world();
  await w.signIn.start('google');

  // The device is named, and nothing else is sent.
  assert.deepEqual(w.calls('/device/start')[0].body, { name: 'Castle app on Windows' });
  // The browser opens the page for that provider.
  assert.deepEqual(w.opened, ['https://castle.dogs.red/link?code=BCDF-GHJK&provider=google']);
  // Asked twice: pending, then approved. Only the device code goes with it.
  assert.equal(w.calls('/device/poll').length, 2);
  assert.deepEqual(w.calls('/device/poll')[0].body, { device_code: 'dev-code' });
  // The token is kept, and used as a bearer from then on. No cookie is ever sent.
  assert.equal(w.kept().token, 'app-token-1');
  assert.equal(w.calls('/api/door/me')[0].auth, 'Bearer app-token-1');
  assert.ok(w.asked.every((a) => a.credentials === 'omit'));
  // One castle, open to them: a ticket, then the door, then the app has its session.
  assert.deepEqual(w.calls('/api/door/enter')[0].body, { castle: 'home' });
  const atDoor = w.calls(`${DOOR}/api/v1/enter`)[0];
  assert.deepEqual(atDoor.body, { t: 'ticket.sig', mode: 'app', device: 'Castle app on Windows', publicKey: 'key' });
  assert.deepEqual(w.calls('/api/v1/prove')[0].body, { nonce: 'a'.repeat(64), signature: 'proof' });
  assert.equal(atDoor.auth, '', 'the app token never goes to the box');
  assert.equal(w.entered.length, 1);
  assert.deepEqual(
    { url: w.entered[0].url, session: w.entered[0].session, castle: w.entered[0].castle, title: w.entered[0].title, apps: w.entered[0].grants.apps },
    { url: DOOR, session: 'door-session', castle: 'home', title: 'Home', apps: ['storage'] },
  );
  assert.equal(w.signIn.state.phase, 'entered');
  assert.deepEqual([...new Set(w.states)], ['starting', 'waiting', 'loading', 'picking', 'entering', 'entered']);
});

test('"Use email or username": the same flow with no provider on the address', async () => {
  const w = world();
  await w.signIn.start('');
  assert.deepEqual(w.opened, ['https://castle.dogs.red/link?code=BCDF-GHJK']);
  assert.equal(w.signIn.state.phase, 'entered');
  assert.equal(linkAddress('https://castle.dogs.red/link', 'apple'), 'https://castle.dogs.red/link?provider=apple');
});

test('several castles: a list, and nothing is entered until one is picked', async () => {
  const castles = [
    { name: 'home', title: 'Home', status: 'approved', role: 'owner' },
    { name: 'cabin', title: 'The cabin', status: 'pending', role: 'member' },
    { name: 'office', title: 'Office', status: 'denied', role: 'member' },
  ];
  const w = world({ castles });
  await w.signIn.start('apple');
  assert.equal(w.signIn.state.phase, 'picking');
  assert.equal(w.entered.length, 0);
  assert.deepEqual(w.signIn.state.castles.map(castleNote), ['', 'Waiting for the owner to approve', 'The owner said no']);
  await w.signIn.enter('home');
  assert.equal(w.signIn.state.phase, 'entered');
  assert.equal(w.entered[0].title, 'Home');
});

test('one castle that is still waiting for approval is not entered', async () => {
  const w = world({ castles: [{ name: 'cabin', title: 'The cabin', status: 'pending', role: 'member' }] });
  await w.signIn.start('google');
  assert.equal(w.signIn.state.phase, 'picking');
  assert.equal(w.calls('/api/door/enter').length, 0);
});

test('no castles: says so', async () => {
  const w = world({ castles: [] });
  await w.signIn.start('facebook');
  assert.equal(w.signIn.state.phase, 'picking');
  assert.deepEqual(w.signIn.state.castles, []);
  assert.match(SIGNIN_WORDS.none, /invite link/);
});

test('the code runs out: at castle.dogs.red, and on this device\'s own clock', async () => {
  const said = world({ polls: [{ status: 'pending' }, { status: 'expired' }] });
  await said.signIn.start('google');
  assert.equal(said.signIn.state.phase, 'welcome');
  assert.equal(said.signIn.state.error, SIGNIN_WORDS.expired);
  assert.equal(said.kept(), null);

  // castle.dogs.red keeps saying pending: after ten minutes the app stops by itself.
  const never = world({ polls: [{ status: 'pending' }] });
  await never.signIn.start('google');
  assert.equal(never.signIn.state.error, SIGNIN_WORDS.expired);
  assert.equal(never.calls('/device/poll').length, 199); // every 3 seconds, stopping at the 600th

  // A code castle.dogs.red no longer knows (404) has run out too.
  const gone = world({ polls: [{ http: 404, body: { error: 'no such code' } }] });
  await gone.signIn.start('google');
  assert.equal(gone.signIn.state.error, SIGNIN_WORDS.expired);
});

test('denied in the browser', async () => {
  const w = world({ polls: [{ status: 'denied' }] });
  await w.signIn.start('google');
  assert.equal(w.signIn.state.phase, 'welcome');
  assert.equal(w.signIn.state.error, SIGNIN_WORDS.denied);
});

test('Cancel stops asking, and a late answer changes nothing', async () => {
  let cancelled = false;
  const w = world({
    polls: [{ status: 'pending' }, { status: 'approved', token: 'late', person: { id: 'p1', name: 'Ada' } }],
    onSleep: (signIn) => {
      if (!cancelled) {
        cancelled = true;
        signIn.cancel();
      }
    },
  });
  await w.signIn.start('google');
  assert.equal(w.signIn.state.phase, 'welcome');
  assert.equal(w.signIn.state.error, '');
  assert.equal(w.calls('/device/poll').length, 0);
  assert.equal(w.kept(), null);
});

test('offline: at the start, and for good while waiting; a blip while waiting is ridden out', async () => {
  const start = world({ reply: (url) => (url.endsWith('/device/start') ? 'offline' : null) });
  await start.signIn.start('google');
  assert.equal(start.signIn.state.phase, 'welcome');
  assert.equal(start.signIn.state.error, WORDS.offline);
  assert.deepEqual(start.opened, []);

  const blip = world({ polls: ['offline', 'offline', { status: 'approved', token: 't', person: { id: 'p1', name: 'Ada' } }] });
  await blip.signIn.start('google');
  assert.equal(blip.signIn.state.phase, 'entered');

  const down = world({ polls: ['offline'] });
  await down.signIn.start('google');
  assert.equal(down.signIn.state.phase, 'welcome');
  assert.equal(down.signIn.state.error, WORDS.offline);
  assert.equal(down.calls('/device/poll').length, 4);
});

test('too many tries is said plainly', async () => {
  const w = world({ reply: (url) => (url.endsWith('/device/start') ? json(429, { error: 'rate limited' }) : null) });
  await w.signIn.start('google');
  assert.equal(w.signIn.state.error, WORDS.busy);
});

test('the browser does not open: the address is shown to open by hand', async () => {
  const w = world({ browser: false, polls: [{ status: 'approved', token: 't', person: null }] });
  let seen = null;
  w.signIn.deps.onChange = (s) => {
    if (s.phase === 'waiting' && s.note) seen = { note: s.note, url: s.url, code: s.code };
  };
  await w.signIn.start('google');
  assert.equal(seen.note, SIGNIN_WORDS.noBrowser);
  assert.equal(seen.url, 'https://castle.dogs.red/link?code=BCDF-GHJK&provider=google');
  assert.equal(seen.code, 'BCDF-GHJK');
});

test('opening the app again: the kept token goes straight to the castles; a dead one is dropped', async () => {
  const again = world({ kept: { token: 'kept-token', person: { id: 'p1', name: 'Ada' } } });
  await again.signIn.loadCastles({ auto: true });
  assert.equal(again.calls('/device/start').length, 0);
  assert.equal(again.calls('/api/door/me')[0].auth, 'Bearer kept-token');
  assert.equal(again.signIn.state.phase, 'entered');

  const dead = world({ kept: { token: 'old', person: null }, reply: (url) => (url.endsWith('/api/door/me') ? json(401, { error: 'signed out' }) : null) });
  await dead.signIn.loadCastles({ auto: true });
  assert.equal(dead.signIn.state.phase, 'welcome');
  assert.equal(dead.signIn.state.error, WORDS.signedOut);
  assert.equal(dead.kept(), null);

  // No answer is not signed out: the token stays, and the list says what went wrong.
  const off = world({ kept: { token: 'kept-token', person: { id: 'p1', name: 'Ada' } }, reply: (url) => (url.endsWith('/api/door/me') ? 'offline' : null) });
  await off.signIn.loadCastles({ auto: true });
  assert.equal(off.signIn.state.phase, 'picking');
  assert.equal(off.signIn.state.error, WORDS.offline);
  assert.equal(off.kept().token, 'kept-token');
  assert.equal(off.signIn.state.person.name, 'Ada');

  const none = world();
  await none.signIn.loadCastles({ auto: true });
  assert.equal(none.signIn.state.phase, 'welcome');
  assert.equal(none.asked.length, 0);
});

test('entering: not approved, the box not answering, the box saying no', async () => {
  const kept = { token: 'kept-token', person: { id: 'p1', name: 'Ada' } };
  const castles = [{ name: 'home', title: 'Home', status: 'approved', role: 'member' }, { name: 'cabin', title: 'The cabin', status: 'approved', role: 'member' }];

  const refused = world({ kept, castles, reply: (url) => (url.endsWith('/api/door/enter') ? json(403, { error: 'not approved' }) : null) });
  await refused.signIn.loadCastles();
  await refused.signIn.enter('home');
  assert.equal(refused.signIn.state.phase, 'picking');
  assert.equal(refused.signIn.state.error, "Home's owner has not let you in yet.");
  assert.equal(refused.calls(DOOR).length, 0);

  const off = world({ kept, castles, reply: (url) => (url.startsWith('https://castle.dogs.red/cabin/') ? 'offline' : null) });
  await off.signIn.loadCastles();
  await off.signIn.enter('cabin');
  assert.equal(off.signIn.state.phase, 'picking');
  assert.equal(off.signIn.state.error, "The cabin's box is not answering. It may be off, or not online right now.");
  assert.equal(off.entered.length, 0);
  assert.equal(off.kept().token, 'kept-token', 'still signed in: another castle can be tried');

  const no = world({ kept, castles, reply: (url) => (url.startsWith(DOOR) ? json(403, { error: 'refused' }) : null) });
  await no.signIn.loadCastles();
  await no.signIn.enter('home');
  assert.match(no.signIn.state.error, /^Home did not let this device in/);

  const expired = world({ kept, castles, reply: (url) => (url.endsWith('/api/door/enter') ? json(401, { error: 'signed out' }) : null) });
  await expired.signIn.loadCastles();
  await expired.signIn.enter('home');
  assert.equal(expired.signIn.state.phase, 'welcome');
  assert.equal(expired.kept(), null);
});

test('a door address is followed only when it is https: its path kept, nothing else', async () => {
  assert.equal(cleanDoor('https://castle.dogs.red/home'), 'https://castle.dogs.red/home');
  assert.equal(cleanDoor('https://castle.dogs.red/home/?x=1#y'), 'https://castle.dogs.red/home');
  // Entering one castle, a door for another is refused.
  assert.equal(cleanDoor('https://castle.dogs.red/home', 'home'), 'https://castle.dogs.red/home');
  assert.throws(() => cleanDoor('https://castle.dogs.red/dogs', 'home'), /no door/);
  assert.equal(cleanDoor('https://box.tail1234.ts.net:8443'), 'https://box.tail1234.ts.net:8443');
  for (const bad of ['http://castle.dogs.red/home', 'javascript:alert(1)', 'https://user:pw@evil.example/home', '', null, 'file:///c:/x', 'https://castle.dogs.red/ho%20me', 'https://castle.dogs.red/a/b/c/d/e']) {
    assert.throws(() => cleanDoor(bad), /no door/, String(bad));
  }
  const kept = { token: 'kept-token', person: null };
  const w = world({ kept, reply: (url) => (url.endsWith('/api/door/enter') ? json(200, { door: 'http://192.168.1.1', ticket: 't' }) : null) });
  await w.signIn.loadCastles();
  await w.signIn.enter('home');
  assert.equal(w.signIn.state.phase, 'picking');
  assert.equal(w.asked.filter((a) => a.url.startsWith('http://')).length, 0, 'nothing was sent to a plain http address');
});

test('signing out ends the token at castle.dogs.red and forgets it here', async () => {
  const w = world({ kept: { token: 'kept-token', person: null } });
  assert.equal(await w.signIn.signOut(), true);
  assert.equal(w.kept(), null);
  assert.equal(w.calls('/api/door/signout')[0].auth, 'Bearer kept-token');
  assert.equal(w.signIn.state.phase, 'welcome');

  // castle.dogs.red not answering: forgotten here all the same, and the caller is told.
  const off = world({ kept: { token: 'kept-token', person: null }, reply: () => 'offline' });
  assert.equal(await off.signIn.signOut(), false);
  assert.equal(off.kept(), null);
});

test('how someone signed in is named, never shown', () => {
  assert.deepEqual(providerWords('google,apple'), ['Google', 'Apple']);
  assert.deepEqual(providerWords(['oauth_facebook', 'email_address', 'username', 'email', 'phone_number']), ['Facebook', 'Email', 'Username']);
  // An address or a number that arrived by mistake is not passed on.
  assert.deepEqual(providerWords('ada@example.com,+15550102030,google'), ['Google']);
  assert.deepEqual(providerWords(undefined), []);
});

test('the app token is replaced on each entry when castle.dogs.red sends a new one', async () => {
  const kept = { token: 'old-token', person: { id: 'p1', name: 'Ada', handle: 'ada' } };
  const castles = [{ name: 'home', title: 'Home', status: 'approved', role: 'member' }];
  const w = world({ kept, castles, reply: (url) => (url.endsWith('/api/door/enter') ? json(200, { door: DOOR, ticket: 't', token: 'new-token' }) : null) });
  await w.signIn.loadCastles();
  await w.signIn.enter('home');
  assert.equal(w.signIn.state.phase, 'entered');
  assert.equal(w.kept().token, 'new-token');
  assert.equal(w.calls('/api/door/enter')[0].auth, 'Bearer old-token');
  // The door's own calls go under its path.
  assert.equal(w.calls(`${DOOR}/api/v1/enter`).length, 1);
  assert.equal(w.entered[0].url, DOOR);
});

test("the account pages: castle.dogs.red/account, and a person's own page by handle", () => {
  assert.equal(ACCOUNT_URL, 'https://castle.dogs.red/account');
  assert.equal(personPage('ada'), 'https://castle.dogs.red/u/ada');
  assert.equal(personPage('Ada_1', 'devices'), 'https://castle.dogs.red/u/ada_1/devices');
  assert.equal(personPage('ada', '../escape'), 'https://castle.dogs.red/u/ada');
  for (const bad of ['', null, '../x', 'a/b', 'ada?x=1', 'a b']) assert.equal(personPage(bad), ACCOUNT_URL, String(bad));
});

test('castle names: 4..=30 chars, lowercase, spaces to hyphens, no outer or double hyphens, not reserved', () => {
  assert.equal(formatCastleName('  My   Family Castle! '), 'my-family-castle');
  assert.equal(formatCastleName('---North--Tower---'), 'north-tower');
  assert.equal(formatCastleName('A'.repeat(40)), 'a'.repeat(30));
  assert.equal(formatCastleName(`${'a'.repeat(29)}-b`), 'a'.repeat(29));

  assert.equal(isValidCastleName('home'), true);
  assert.equal(isValidCastleName('my-family-castle-01'), true);
  assert.equal(isValidCastleName('a'.repeat(30)), true);

  assert.match(castleNameProblem('abc'), /at least 4/);
  assert.match(castleNameProblem('a'.repeat(31)), /at most 30/);
  assert.match(castleNameProblem('My-Castle'), /lowercase/);
  assert.match(castleNameProblem('my castle'), /lowercase/);
  assert.match(castleNameProblem('-home'), /hyphen/);
  assert.match(castleNameProblem('home-'), /hyphen/);
  assert.match(castleNameProblem('my--home'), /two hyphens/);
  for (const reserved of ['account', 'demo', 'invite', 'apps', 'static', 'sso-callback', 'link', 'claim', 'assets']) {
    assert.match(castleNameProblem(reserved), /reserved/, reserved);
    assert.equal(isValidCastleName(reserved), false, reserved);
  }
});
