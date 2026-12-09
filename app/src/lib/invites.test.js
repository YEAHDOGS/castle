// node --test src/lib/invites.test.js
import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  INVITE_EXPIRY_PRESETS,
  INVITE_LABEL_MAX,
  INVITE_NOTE_MAX,
  INVITE_MAX_SECONDS,
  cleanInviteLabel,
  cleanInviteNote,
  cleanMaxUses,
  toDateTimeLocal,
  fromDateTimeLocal,
  buildInvitePayload,
  buildInviteEditPayload,
  inviteState,
  inviteJoiners,
  inviteBoundPerson,
  cleanInviteUrl,
} from './invites.js';

const NOW = 1_800_000_000_000; // fixed clock in ms
const NOW_S = Math.floor(NOW / 1000);

test('expiry presets cover 1h, 24h, 7d, 30d', () => {
  assert.deepEqual(
    INVITE_EXPIRY_PRESETS.map((p) => [p.id, p.seconds]),
    [
      ['1h', 3600],
      ['24h', 86400],
      ['7d', 7 * 86400],
      ['30d', 30 * 86400],
    ],
  );
});

test('buildInvitePayload validates and bounds label, note, maxUses, onePerson, expiry and grants', () => {
  const { payload, error } = buildInvitePayload(
    {
      label: `  Mum\u0007 ${'x'.repeat(100)}`,
      note: `Welcome!\r\nSecond line ${'y'.repeat(400)}`,
      expiryMode: '24h',
      maxUses: 3,
      onePerson: true,
      grants: { storage: { shared: 'write', home: 'none', folders: [] }, apps: ['storage', 'app:money24', 'BAD'] },
    },
    NOW,
  );
  assert.equal(error, '');
  assert.equal(payload.label.length, INVITE_LABEL_MAX);
  assert.ok(!payload.label.includes('\u0007'));
  assert.equal(payload.note.length, INVITE_NOTE_MAX);
  assert.ok(payload.note.includes('\n'));
  assert.equal(payload.expiresIn, 86400);
  assert.equal(payload.expires, NOW_S + 86400);
  assert.equal(payload.maxUses, 3);
  assert.equal(payload.onePerson, true);
  assert.deepEqual(payload.grants.apps, ['storage', 'app:money24']);

  // Defaults: onePerson ON, maxUses 1
  const def = buildInvitePayload({ expiryMode: '7d' }, NOW);
  assert.equal(def.error, '');
  assert.equal(def.payload.maxUses, 1);
  assert.equal(def.payload.onePerson, true);
  assert.ok(!('label' in def.payload));
  assert.ok(!('note' in def.payload));
});

test('custom date/time expiry enforces future date and 90-day ceiling', () => {
  const ok = buildInvitePayload({ expiryMode: 'custom', expires: NOW_S + 3600, maxUses: 1 }, NOW);
  assert.equal(ok.error, '');
  assert.equal(ok.payload.expires, NOW_S + 3600);
  assert.ok(!('expiresIn' in ok.payload));

  const past = buildInvitePayload({ expiryMode: 'custom', expires: NOW_S - 10, maxUses: 1 }, NOW);
  assert.match(past.error, /future/);
  assert.equal(past.payload, null);

  const tooFar = buildInvitePayload({ expiryMode: 'custom', expires: NOW_S + INVITE_MAX_SECONDS + 3600, maxUses: 1 }, NOW);
  assert.match(tooFar.error, /90 days/);
  assert.equal(tooFar.payload, null);

  const badUses = buildInvitePayload({ expiryMode: '1h', maxUses: 51 }, NOW);
  assert.match(badUses.error, /1 to 50/);
  assert.equal(buildInvitePayload({ expiryMode: '1h', maxUses: 0 }, NOW).payload, null);

  // Round-trip datetime-local formatting
  const rounded = Math.floor(NOW_S / 60) * 60 + 7200;
  assert.equal(fromDateTimeLocal(toDateTimeLocal(rounded)), rounded);
});

test('buildInviteEditPayload builds bounded patch for /door/invites/edit', () => {
  const ok = buildInviteEditPayload(
    'inv-1',
    {
      label: 'Family',
      note: 'Come on in',
      maxUses: 5,
      onePerson: false,
      changeExpiry: true,
      expiryMode: '30d',
      grants: { storage: { shared: 'read' }, apps: ['storage'] },
    },
    NOW,
  );
  assert.equal(ok.error, '');
  assert.deepEqual(ok.payload, {
    id: 'inv-1',
    label: 'Family',
    note: 'Come on in',
    onePerson: false,
    maxUses: 5,
    expires: NOW_S + 30 * 86400,
    grants: { storage: { shared: 'read', home: 'none', folders: [] }, apps: ['storage'] },
  });
  assert.equal(buildInviteEditPayload('', {}).payload, null);
  assert.equal(cleanMaxUses(999), 50);
  assert.equal(cleanMaxUses(-4), 1);
  assert.equal(cleanInviteLabel('  hi  '), 'hi');
  assert.equal(cleanInviteNote('  hello  '), 'hello');
});

test('inviteState distinguishes live, used up, expired and revoked', () => {
  assert.equal(inviteState({ revoked: true, expires: NOW_S + 100, uses: 0, maxUses: 5 }, NOW), 'revoked');
  assert.equal(inviteState({ revoked: false, expires: NOW_S - 1, uses: 0, maxUses: 5 }, NOW), 'expired');
  assert.equal(inviteState({ revoked: false, expires: NOW_S + 100, uses: 5, maxUses: 5 }, NOW), 'used up');
  assert.equal(inviteState({ revoked: false, expires: NOW_S + 100, uses: 1, maxUses: 5 }, NOW), 'live');
  assert.equal(inviteState({ revoked: false, state: 'used_up', expires: NOW_S + 100, uses: 0, maxUses: 5 }, NOW), 'used up');
});

test('inviteJoiners and inviteBoundPerson combine invite data with join requests', () => {
  const invite = { id: 'inv-1', usedBy: [{ person: 'p1', name: 'Ada' }], boundPerson: 'p1' };
  const requests = [
    { person: 'p1', name: 'Ada', handle: 'ada', invite: 'inv-1', status: 'approved' },
    { person: 'p2', name: 'Grace', invite: 'inv-1', status: 'pending' },
    { person: 'p3', name: 'Other', invite: 'inv-2', status: 'approved' },
  ];
  assert.deepEqual(
    inviteJoiners(invite, requests).map((j) => j.name),
    ['Ada', 'Grace'],
  );
  assert.deepEqual(inviteBoundPerson(invite, requests), { name: 'Ada', handle: 'ada' });
  assert.deepEqual(inviteBoundPerson({ boundPerson: { name: 'Linus', handle: 'linus' } }), { name: 'Linus', handle: 'linus' });
});

test('cleanInviteUrl keeps only ?k=<key> over https and drops any extra query params', () => {
  assert.equal(
    cleanInviteUrl('https://castle.dogs.red/my-home/invite?k=abc123&grants=admin&maxUses=99'),
    'https://castle.dogs.red/my-home/invite?k=abc123',
  );
  assert.equal(cleanInviteUrl('http://castle.dogs.red/my-home/invite?k=abc123'), '');
  assert.equal(cleanInviteUrl('https://castle.dogs.red/my-home/invite'), '');
  assert.equal(cleanInviteUrl('javascript:alert(1)'), '');
});
