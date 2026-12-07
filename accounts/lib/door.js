// c.dogs.red's accounts: sessions, invites, membership and the hand-off to a castle's box.
// D1 is the binding DB on the Pages project (accounts/README.md). Every query is bound and
// bounded.

import { DAY_SECONDS, cookie, now, randomKey, redirect, setCookie, sha256, validName } from './util.js';
import { mintTicket } from './box.js';

export const SESSION_COOKIE = '__Host-door';
export const SESSION_DAYS = 60;
export const MAX_INVITE_SECONDS = 31 * DAY_SECONDS;
export const MAX_INVITE_USES = 1000;
const MAX_KEY_CHARS = 128;
const ID_BYTES = 12;

/** The castle by its address name, or null. */
export async function castleByName(db, name) {
  if (!validName(name)) return null;
  return db.prepare('SELECT name, title, door FROM castles WHERE name = ?').bind(name).first();
}

/** The signed-in person for this request, or null. */
export async function sessionPerson(db, request) {
  const secret = cookie(request, SESSION_COOKIE);
  if (!secret || secret.length > MAX_KEY_CHARS) return null;
  return db
    .prepare('SELECT p.id, p.name FROM sessions s JOIN people p ON p.id = s.person WHERE s.hash = ? AND s.expires > ?')
    .bind(await sha256(secret), now())
    .first();
}

/** Starts a session for a person; answers the Set-Cookie value. */
export async function startSession(db, person) {
  const secret = randomKey(32);
  const at = now();
  await db.prepare('INSERT INTO sessions (hash, person, created, expires) VALUES (?, ?, ?, ?)').bind(await sha256(secret), person, at, at + SESSION_DAYS * DAY_SECONDS).run();
  if (Math.random() < 0.05) await db.prepare('DELETE FROM sessions WHERE expires < ?').bind(at).run();
  return setCookie(SESSION_COOKIE, secret, { maxAge: SESSION_DAYS * DAY_SECONDS });
}

export async function endSession(db, request) {
  const secret = cookie(request, SESSION_COOKIE);
  if (secret && secret.length <= MAX_KEY_CHARS) await db.prepare('DELETE FROM sessions WHERE hash = ?').bind(await sha256(secret)).run();
  return setCookie(SESSION_COOKIE, '', { maxAge: 0 });
}

/** The person behind a provider account, made the first time they sign in. */
export async function personFor(db, provider, subject, name) {
  const found = await db.prepare('SELECT p.id, p.name FROM identities i JOIN people p ON p.id = i.person WHERE i.provider = ? AND i.subject = ?').bind(provider, subject).first();
  if (found) {
    // A name the provider gives later (Apple gives it only once) fills in a missing one.
    if (name && !found.name) await db.prepare('UPDATE people SET name = ? WHERE id = ?').bind(name, found.id).run();
    return { id: found.id, name: found.name || name };
  }
  const id = randomKey(ID_BYTES);
  const at = now();
  await db.batch([
    db.prepare('INSERT INTO people (id, name, created) VALUES (?, ?, ?)').bind(id, name || '', at),
    db.prepare('INSERT INTO identities (provider, subject, person, created) VALUES (?, ?, ?, ?)').bind(provider, subject, id, at),
  ]);
  return { id, name };
}

/** An invite that can still be used, by its key: { id, castle } or null. */
export async function liveInvite(db, castle, key) {
  if (!key || typeof key !== 'string' || key.length > MAX_KEY_CHARS) return null;
  return db
    .prepare('SELECT id, castle FROM invites WHERE key_hash = ? AND castle = ? AND revoked = 0 AND (expires IS NULL OR expires > ?) AND (max_uses IS NULL OR uses < max_uses)')
    .bind(await sha256(key), castle, now())
    .first();
}

export async function membership(db, castle, person) {
  return db.prepare('SELECT status FROM members WHERE castle = ? AND person = ?').bind(castle, person).first();
}

export async function note(db, castle, person, what, detail = '') {
  await db.prepare('INSERT INTO events (at, castle, person, what, detail) VALUES (?, ?, ?, ?, ?)').bind(now(), castle, person, what, detail).run();
}

/**
 * Uses an invite for a person: one use counted atomically, and a pending request made.
 * Someone who already asked (or belongs) keeps what they have and uses nothing.
 * @returns {Promise<string>} the membership status, or '' when the invite is dead
 */
export async function useInvite(db, inviteId, castle, person) {
  const had = await membership(db, castle, person);
  if (had) return had.status;
  // The one statement that decides: counted only while the invite is alive and under its cap.
  const used = await db
    .prepare('UPDATE invites SET uses = uses + 1 WHERE id = ? AND castle = ? AND revoked = 0 AND (expires IS NULL OR expires > ?) AND (max_uses IS NULL OR uses < max_uses) RETURNING id')
    .bind(inviteId, castle, now())
    .first();
  if (!used) return '';
  await db.prepare('INSERT OR IGNORE INTO members (castle, person, status, invite, asked) VALUES (?, ?, ?, ?, ?)').bind(castle, person, 'pending', inviteId, now()).run();
  await note(db, castle, person, 'invite.used', inviteId);
  return (await membership(db, castle, person))?.status || 'pending';
}

/** Sends an approved member to their castle's box with a fresh ticket. */
export async function enterCastle(env, castle, person) {
  const ticket = await mintTicket(env, { castle: castle.name, person: person.id, name: person.name || '' });
  if (!ticket) return null;
  return redirect(`${castle.door}/enter?t=${encodeURIComponent(ticket)}`);
}

// ---- What a box asks for (signed calls, box.js) ----

export async function listRequests(db, castle) {
  const { results } = await db
    .prepare('SELECT m.person, p.name, m.status, m.asked, m.decided, (SELECT group_concat(provider) FROM identities i WHERE i.person = m.person) AS providers FROM members m JOIN people p ON p.id = m.person WHERE m.castle = ? ORDER BY m.asked DESC LIMIT 200')
    .bind(castle)
    .all();
  return results;
}

export async function decide(db, castle, person, approve) {
  if (typeof person !== 'string' || !person || person.length > MAX_KEY_CHARS) return false;
  const status = approve ? 'approved' : 'denied';
  const done = await db.prepare('UPDATE members SET status = ?, decided = ? WHERE castle = ? AND person = ? RETURNING person').bind(status, now(), castle, person).first();
  if (!done) return false;
  await note(db, castle, person, approve ? 'member.approved' : 'member.denied');
  return true;
}

export async function listInvites(db, castle) {
  const { results } = await db.prepare('SELECT id, created, expires, max_uses AS maxUses, uses, revoked FROM invites WHERE castle = ? ORDER BY created DESC LIMIT 100').bind(castle).all();
  return results;
}

/** A new invite: the key is answered once and only its hash is kept. */
export async function createInvite(db, castle, { expiresIn, maxUses }) {
  const seconds = expiresIn == null ? null : Number(expiresIn);
  if (seconds != null && (!Number.isInteger(seconds) || seconds < 60 || seconds > MAX_INVITE_SECONDS)) return null;
  const cap = maxUses == null ? null : Number(maxUses);
  if (cap != null && (!Number.isInteger(cap) || cap < 1 || cap > MAX_INVITE_USES)) return null;
  const key = randomKey(24);
  const id = randomKey(ID_BYTES);
  const at = now();
  await db.prepare('INSERT INTO invites (id, castle, key_hash, created, expires, max_uses) VALUES (?, ?, ?, ?, ?, ?)').bind(id, castle, await sha256(key), at, seconds == null ? null : at + seconds, cap).run();
  await note(db, castle, null, 'invite.made', id);
  return { id, key, created: at, expires: seconds == null ? null : at + seconds, maxUses: cap, uses: 0, revoked: 0 };
}

export async function revokeInvite(db, castle, id) {
  if (typeof id !== 'string' || id.length > MAX_KEY_CHARS) return false;
  const done = await db.prepare('UPDATE invites SET revoked = 1 WHERE id = ? AND castle = ? RETURNING id').bind(id, castle).first();
  if (done) await note(db, castle, null, 'invite.revoked', id);
  return !!done;
}
