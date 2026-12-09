// c.dogs.red's accounts: people, browser sessions, app tokens, the device flow, invites,
// membership, the owner's link and the hand-off to a castle's box. D1 is the binding DB on
// the Pages project (accounts/README.md). Every query is bound and bounded.

import { DAY_SECONDS, bearer, cleanText, cookie, now, randomKey, redirect, setCookie, sha256, validName } from './util.js';
import { mintTicket } from './box.js';

export const SESSION_COOKIE = '__Host-door';
export const SESSION_DAYS = 60;
export const TOKEN_DAYS = 180;
export const DEVICE_SECONDS = 600;
export const DEVICE_INTERVAL = 3;
export const LINK_SECONDS = 600;
export const MAX_INVITE_SECONDS = 31 * DAY_SECONDS;
export const MAX_INVITE_USES = 1000;
export const MAX_NAME = 60;
export const MAX_LABEL = 60;
export const MAX_TITLE = 80;
const MAX_KEY_CHARS = 128;
const MAX_TOKENS_EACH = 50;
const ID_BYTES = 12;
const USED_EVERY = DAY_SECONDS;
const SWEEP_CHANCE = 0.05;
/** Letters and digits nobody mixes up when reading a code aloud: no I, L, O, U, 0 or 1. */
export const CODE_ALPHABET = 'ABCDEFGHJKMNPQRSTVWXYZ23456789';
export const USER_CODE_CHARS = 8;
/** Names the site itself answers at, which no castle may take. */
/** Names the site answers at itself (its routes, and the landing's pages and folders). */
export const ROUTE_NAMES = ['api', 'apps', 'assets', 'claim', 'd', 'demo', 'derp', 'docs', 'index', 'invite', 'link', 'privacy', 'shots', 'sso-callback', 'thanks'];
const DOOR_ADDRESS = /^https:\/\/[a-z0-9](?:[a-z0-9.-]{0,251}[a-z0-9])?(?::\d{1,5})?$/;

const sweep = () => Math.random() < SWEEP_CHANCE;

export async function note(db, castle, person, what, detail = '') {
  await db.prepare('INSERT INTO events (at, castle, person, what, detail) VALUES (?, ?, ?, ?, ?)').bind(now(), castle, person, what, detail).run();
}

/** The castle by its address name, or null. */
export async function castleByName(db, name) {
  if (!validName(name)) return null;
  return db.prepare('SELECT name, title, door FROM castles WHERE name = ?').bind(name).first();
}

// ---- People and browser sessions ----

/** The signed-in person for this browser, or null. */
export async function sessionPerson(db, request) {
  const secret = cookie(request, SESSION_COOKIE);
  if (!secret || secret.length > MAX_KEY_CHARS) return null;
  return db
    .prepare('SELECT p.id, p.name, p.providers FROM sessions s JOIN people p ON p.id = s.person WHERE s.hash = ? AND s.expires > ?')
    .bind(await sha256(secret), now())
    .first();
}

/** Starts a session for a person; answers the Set-Cookie value. */
export async function startSession(db, person) {
  const secret = randomKey(32);
  const at = now();
  await db.prepare('INSERT INTO sessions (hash, person, created, expires) VALUES (?, ?, ?, ?)').bind(await sha256(secret), person, at, at + SESSION_DAYS * DAY_SECONDS).run();
  if (sweep()) await db.prepare('DELETE FROM sessions WHERE expires < ?').bind(at).run();
  return setCookie(SESSION_COOKIE, secret, { maxAge: SESSION_DAYS * DAY_SECONDS });
}

export async function endSession(db, request) {
  const secret = cookie(request, SESSION_COOKIE);
  if (secret && secret.length <= MAX_KEY_CHARS) await db.prepare('DELETE FROM sessions WHERE hash = ?').bind(await sha256(secret)).run();
  return setCookie(SESSION_COOKIE, '', { maxAge: 0 });
}

/**
 * The person behind a Clerk user, made the first time they sign in. Clerk's name fills in a
 * missing one and is never copied over a name the person has; `providers` (kinds only) is
 * kept current. `seen` null: Clerk could not be asked, so nothing is changed.
 * @param {{name: string, providers: string} | null} seen
 * @returns {Promise<{id: string, name: string, fresh: boolean} | null>} null: a new person Clerk could not describe
 */
export async function personFor(db, subject, seen) {
  const found = await db.prepare("SELECT p.id, p.name, p.providers FROM identities i JOIN people p ON p.id = i.person WHERE i.provider = 'clerk' AND i.subject = ?").bind(subject).first();
  if (found) {
    const name = found.name || seen?.name || '';
    if (seen && (name !== found.name || seen.providers !== found.providers)) {
      await db.prepare('UPDATE people SET name = ?, providers = ? WHERE id = ?').bind(name, seen.providers, found.id).run();
    }
    return { id: found.id, name, fresh: false };
  }
  if (!seen) return null;
  const at = now();
  // Someone who signed in before Clerk, with the same Google or Apple account: the same person.
  for (const { provider, subject: was } of (seen.earlier || []).slice(0, 4)) {
    const old = await db.prepare('SELECT p.id, p.name FROM identities i JOIN people p ON p.id = i.person WHERE i.provider = ? AND i.subject = ?').bind(provider, was).first();
    if (!old) continue;
    const name = old.name || seen.name || '';
    await db.batch([
      db.prepare("INSERT OR IGNORE INTO identities (provider, subject, person, created) VALUES ('clerk', ?, ?, ?)").bind(subject, old.id, at),
      db.prepare('UPDATE people SET name = ?, providers = ? WHERE id = ?').bind(name, seen.providers, old.id),
    ]);
    await note(db, null, old.id, 'person.carried', provider);
    return { id: old.id, name, fresh: false };
  }
  const id = randomKey(ID_BYTES);
  await db.batch([
    db.prepare('INSERT INTO people (id, name, providers, created) VALUES (?, ?, ?, ?)').bind(id, seen.name, seen.providers, at),
    db.prepare("INSERT INTO identities (provider, subject, person, created) VALUES ('clerk', ?, ?, ?)").bind(subject, id, at),
  ]);
  return { id, name: seen.name, fresh: true };
}

/** The name a person chose for themselves ("What should we call you?"). '' when it is not a name. */
export async function setName(db, person, given) {
  const name = cleanText(given, MAX_NAME);
  // A name, not a way to reach someone: no email address, nothing that is only a long number.
  if (!name || /[@<>]/.test(name) || /^\d{7,}$/.test(name.replace(/[\s().+-]/g, ''))) return '';
  await db.prepare('UPDATE people SET name = ? WHERE id = ?').bind(name, person).run();
  return name;
}

// ---- Apps: tokens ----

/** A new app token for a person. The token is answered once; only its hash is kept. */
export async function makeToken(db, person, name) {
  const token = randomKey(32);
  const id = randomKey(ID_BYTES);
  const at = now();
  await db
    .prepare('INSERT INTO tokens (id, hash, person, name, created, used, expires) VALUES (?, ?, ?, ?, ?, ?, ?)')
    .bind(id, await sha256(token), person, cleanText(name, MAX_NAME) || 'Castle app', at, at, at + TOKEN_DAYS * DAY_SECONDS)
    .run();
  // Nobody needs more than a handful; the oldest go when there are too many.
  await db.prepare('DELETE FROM tokens WHERE person = ? AND id NOT IN (SELECT id FROM tokens WHERE person = ? ORDER BY created DESC, id LIMIT ?)').bind(person, person, MAX_TOKENS_EACH).run();
  if (sweep()) await db.prepare('DELETE FROM tokens WHERE expires < ?').bind(at).run();
  await note(db, null, person, 'token.made', id);
  return { id, token };
}

/** The person an app's token stands for, or null. Notes the day it was last used. */
export async function tokenPerson(db, request) {
  const token = bearer(request);
  if (!token || token.length > MAX_KEY_CHARS) return null;
  const at = now();
  const found = await db
    .prepare('SELECT p.id, p.name, p.providers, t.id AS token, t.used FROM tokens t JOIN people p ON p.id = t.person WHERE t.hash = ? AND t.expires > ?')
    .bind(await sha256(token), at)
    .first();
  if (!found) return null;
  if (at - found.used > USED_EVERY) await db.prepare('UPDATE tokens SET used = ? WHERE id = ?').bind(at, found.token).run();
  return { id: found.id, name: found.name, providers: found.providers, token: found.token };
}

export async function listTokens(db, person) {
  const { results } = await db.prepare('SELECT id, name, created, used, expires FROM tokens WHERE person = ? AND expires > ? ORDER BY created DESC LIMIT ?').bind(person, now(), MAX_TOKENS_EACH).all();
  return results;
}

/** Takes one app's token back. Only the person it belongs to can. */
export async function revokeToken(db, person, id) {
  if (typeof id !== 'string' || !id || id.length > MAX_KEY_CHARS) return false;
  const done = await db.prepare('DELETE FROM tokens WHERE id = ? AND person = ? RETURNING id').bind(id, person).first();
  if (done) await note(db, null, person, 'token.revoked', id);
  return !!done;
}

// ---- Apps: the device flow ----

function userCode() {
  let code = '';
  while (code.length < USER_CODE_CHARS) {
    // Bytes past the last whole run of the alphabet are thrown away, so every letter is as likely.
    for (const byte of crypto.getRandomValues(new Uint8Array(USER_CODE_CHARS * 2))) {
      if (byte < 240 && code.length < USER_CODE_CHARS) code += CODE_ALPHABET[byte % CODE_ALPHABET.length];
    }
  }
  return code;
}

/** A typed or linked user code, tidied (case, dashes, spaces); '' when it cannot be one. */
export function tidyUserCode(given) {
  const code = String(given ?? '').toUpperCase().replace(/[\s-]/g, '');
  return code.length === USER_CODE_CHARS && [...code].every((c) => CODE_ALPHABET.includes(c)) ? code : '';
}

/** An app or TV asks to sign in: a long code it keeps and a short one for the link. */
export async function startDevice(db, name) {
  const at = now();
  const deviceCode = randomKey(32);
  const shown = cleanText(name, MAX_NAME) || 'Castle app';
  for (let tries = 0; tries < 4; tries++) {
    const code = userCode();
    const made = await db
      .prepare('INSERT INTO devices (hash, user_hash, name, created, expires) VALUES (?, ?, ?, ?, ?) ON CONFLICT DO NOTHING RETURNING hash')
      .bind(await sha256(deviceCode), await sha256(`user:${code}`), shown, at, at + DEVICE_SECONDS)
      .first();
    if (made) {
      if (sweep()) await db.prepare('DELETE FROM devices WHERE expires < ?').bind(at).run();
      return { deviceCode, userCode: code, name: shown };
    }
  }
  return null;
}

/** The waiting device behind a user code: { name, approved } or null when it has ended. */
export async function deviceByCode(db, given) {
  const code = tidyUserCode(given);
  if (!code) return null;
  const found = await db.prepare('SELECT name, person FROM devices WHERE user_hash = ? AND expires > ?').bind(await sha256(`user:${code}`), now()).first();
  return found ? { code, name: found.name, approved: !!found.person } : null;
}

/** A signed-in person says yes to a waiting device. Once: a code somebody already answered is dead. */
export async function approveDevice(db, given, person) {
  const code = tidyUserCode(given);
  if (!code) return null;
  const done = await db.prepare('UPDATE devices SET person = ? WHERE user_hash = ? AND expires > ? AND person IS NULL RETURNING name').bind(person, await sha256(`user:${code}`), now()).first();
  if (done) await note(db, null, person, 'device.approved', done.name);
  return done || null;
}

/** A signed-in person says no: the device's wait ends at once. */
export async function cancelDevice(db, given) {
  const code = tidyUserCode(given);
  if (!code) return false;
  return !!(await db.prepare('DELETE FROM devices WHERE user_hash = ? AND person IS NULL RETURNING hash').bind(await sha256(`user:${code}`)).first());
}

/**
 * The device asks how its sign-in went. Approved is answered once: the row is traded for an
 * app token in one DELETE, so a second ask (or a stolen code used later) gets "expired".
 */
export async function pollDevice(db, deviceCode) {
  if (typeof deviceCode !== 'string' || !deviceCode || deviceCode.length > MAX_KEY_CHARS) return { status: 'expired' };
  const hash = await sha256(deviceCode);
  const at = now();
  const waiting = await db.prepare('SELECT person FROM devices WHERE hash = ? AND expires > ?').bind(hash, at).first();
  if (!waiting) return { status: 'expired' };
  if (!waiting.person) return { status: 'pending' };
  const taken = await db.prepare('DELETE FROM devices WHERE hash = ? AND expires > ? AND person IS NOT NULL RETURNING person, name').bind(hash, at).first();
  if (!taken) return { status: 'expired' };
  const person = await db.prepare('SELECT id, name FROM people WHERE id = ?').bind(taken.person).first();
  if (!person) return { status: 'expired' };
  const { token } = await makeToken(db, person.id, taken.name);
  return { status: 'approved', token, person: { id: person.id, name: person.name } };
}

// ---- Invites and membership ----

/** An invite that can still be used, by its key: { id, castle, created } or null. */
export async function liveInvite(db, castle, key) {
  if (!key || typeof key !== 'string' || key.length > MAX_KEY_CHARS) return null;
  return db
    .prepare('SELECT id, castle, created FROM invites WHERE key_hash = ? AND castle = ? AND revoked = 0 AND (expires IS NULL OR expires > ?) AND (max_uses IS NULL OR uses < max_uses)')
    .bind(await sha256(key), castle, now())
    .first();
}

export async function membership(db, castle, person) {
  return db.prepare('SELECT status, role, decided FROM members WHERE castle = ? AND person = ?').bind(castle, person).first();
}

/** Every castle a person belongs to or has asked to join, the ones they can open first. */
export async function castlesOf(db, person) {
  const { results } = await db
    .prepare("SELECT c.name, c.title, m.status, m.role FROM members m JOIN castles c ON c.name = m.castle WHERE m.person = ? ORDER BY CASE m.status WHEN 'approved' THEN 0 WHEN 'pending' THEN 1 ELSE 2 END, c.title COLLATE NOCASE LIMIT 200")
    .bind(person)
    .all();
  return results.map((row) => ({ name: row.name, title: row.title || row.name, status: row.status, role: row.role }));
}

/**
 * Uses an invite for a person: one use counted atomically, and a pending request made.
 * Someone who already asked (or belongs) keeps what they have and uses nothing. Someone the
 * owner refused may ask again only with an invite made after that refusal: the owner has to
 * mean it.
 * @param {{id: string, created: number}} invite from liveInvite
 * @returns {Promise<string>} the membership status, or '' when the invite is dead
 */
export async function useInvite(db, invite, castle, person) {
  const had = await membership(db, castle, person);
  const again = had?.status === 'denied' && invite.created > (had.decided || 0);
  if (had && !again) return had.status;
  // The one statement that decides: counted only while the invite is alive and under its cap.
  const used = await db
    .prepare('UPDATE invites SET uses = uses + 1 WHERE id = ? AND castle = ? AND revoked = 0 AND (expires IS NULL OR expires > ?) AND (max_uses IS NULL OR uses < max_uses) RETURNING id')
    .bind(invite.id, castle, now())
    .first();
  if (!used) return '';
  if (again) {
    await db.prepare("UPDATE members SET status = 'pending', role = 'member', invite = ?, asked = ?, decided = NULL WHERE castle = ? AND person = ? AND status = 'denied'").bind(invite.id, now(), castle, person).run();
  } else {
    await db.prepare("INSERT OR IGNORE INTO members (castle, person, status, role, invite, asked) VALUES (?, ?, 'pending', 'member', ?, ?)").bind(castle, person, invite.id, now()).run();
  }
  await note(db, castle, person, 'invite.used', invite.id);
  return (await membership(db, castle, person))?.status || 'pending';
}

/** Asks to join a castle whose page offers it (no invite). Only for someone with no request yet. */
export async function askToJoin(db, castle, person) {
  const made = await db.prepare("INSERT OR IGNORE INTO members (castle, person, status, role, invite, asked) VALUES (?, ?, 'pending', 'member', NULL, ?) RETURNING person").bind(castle, person, now()).first();
  if (made) await note(db, castle, person, 'member.asked');
  return (await membership(db, castle, person))?.status || '';
}

/**
 * Where an approved member's browser goes: their castle's box, with a fresh browser ticket.
 * `next` is a path on the door to open once in (from appTarget, so already checked); only an
 * /apps/ path is ever passed on. Null when the castle has no door or no secret yet.
 */
export async function enterUrl(env, castle, person, next = '') {
  if (!castle.door) return null;
  const ticket = await mintTicket(env, { castle: castle.name, person: person.id, name: person.name || '' });
  if (!ticket) return null;
  const onward = next.startsWith('/apps/') ? `&next=${encodeURIComponent(next)}` : '';
  return `${castle.door}/enter?t=${encodeURIComponent(ticket)}${onward}`;
}

export async function enterCastle(env, castle, person, next = '') {
  const url = await enterUrl(env, castle, person, next);
  return url ? redirect(url) : null;
}

/** An invite by its key whatever its state (ended ones too): { id, castle, created, live } or null. */
export async function inviteByKey(db, castle, key) {
  if (!key || typeof key !== 'string' || key.length > MAX_KEY_CHARS) return null;
  const row = await db
    .prepare('SELECT id, castle, created, (revoked = 0 AND (expires IS NULL OR expires > ?) AND (max_uses IS NULL OR uses < max_uses)) AS live FROM invites WHERE key_hash = ? AND castle = ?')
    .bind(now(), await sha256(key), castle)
    .first();
  return row ? { id: row.id, castle: row.castle, created: row.created, live: !!row.live } : null;
}

// ---- The owner's link (c.dogs.red/claim) ----

/** A one-use code for the castle's owner, from the box. Any earlier unused code stops working. */
export async function makeLink(db, castle) {
  const code = randomKey(24);
  const at = now();
  await db.batch([
    db.prepare('DELETE FROM links WHERE castle = ? OR expires < ?').bind(castle, at),
    db.prepare('INSERT INTO links (hash, castle, created, expires) VALUES (?, ?, ?, ?)').bind(await sha256(code), castle, at, at + LINK_SECONDS),
  ]);
  await note(db, castle, null, 'link.made');
  return code;
}

/** The castle a live link code is for, without using it. */
export async function linkedCastle(db, code) {
  if (typeof code !== 'string' || !code || code.length > MAX_KEY_CHARS) return null;
  return db.prepare('SELECT c.name, c.title, c.door FROM links l JOIN castles c ON c.name = l.castle WHERE l.hash = ? AND l.expires > ?').bind(await sha256(code), now()).first();
}

/**
 * The signed-in person claims a castle with its link code: a member row with role 'owner',
 * pending until an admin on the box confirms it. The cloud never makes anyone an owner alone.
 * @returns {Promise<{castle: string} | {error: 'ended' | 'taken'}>}
 */
export async function claimCastle(db, code, person) {
  const castle = await linkedCastle(db, code);
  if (!castle) return { error: 'ended' };
  const owner = await db.prepare("SELECT person FROM members WHERE castle = ? AND role = 'owner' AND status IN ('pending', 'approved')").bind(castle.name).first();
  if (owner && owner.person !== person) return { error: 'taken' };
  const used = await db.prepare('DELETE FROM links WHERE hash = ? AND expires > ? RETURNING castle').bind(await sha256(code), now()).first();
  if (!used) return { error: 'ended' };
  if (owner) return { castle: castle.name };
  try {
    // The index members_one_owner refuses a second owner even if two claims race here.
    await db
      .prepare("INSERT INTO members (castle, person, status, role, invite, asked) VALUES (?, ?, 'pending', 'owner', NULL, ?) ON CONFLICT(castle, person) DO UPDATE SET status = 'pending', role = 'owner', asked = excluded.asked, decided = NULL")
      .bind(castle.name, person, now())
      .run();
  } catch {
    return { error: 'taken' };
  }
  await note(db, castle.name, person, 'owner.claimed');
  return { castle: castle.name };
}

// ---- What a box asks for (signed calls, box.js) ----

export async function listRequests(db, castle) {
  const { results } = await db
    .prepare('SELECT m.person, p.name, m.status, m.role, m.invite, (SELECT i.label FROM invites i WHERE i.id = m.invite AND i.castle = m.castle) AS label, m.asked, m.decided, p.providers FROM members m JOIN people p ON p.id = m.person WHERE m.castle = ? ORDER BY m.asked DESC LIMIT 200')
    .bind(castle)
    .all();
  return results;
}

export async function decide(db, castle, person, approve) {
  if (typeof person !== 'string' || !person || person.length > MAX_KEY_CHARS) return false;
  const status = approve ? 'approved' : 'denied';
  const done = await db.prepare('UPDATE members SET status = ?, decided = ? WHERE castle = ? AND person = ? RETURNING role').bind(status, now(), castle, person).first();
  if (!done) return false;
  await note(db, castle, person, approve ? 'member.approved' : 'member.denied', done.role);
  return true;
}

export async function listInvites(db, castle) {
  const { results } = await db.prepare('SELECT id, created, expires, max_uses AS maxUses, uses, revoked, label FROM invites WHERE castle = ? ORDER BY created DESC LIMIT 100').bind(castle).all();
  return results;
}

/** A new invite: the key is answered once and only its hash is kept. Null: out of bounds. */
export async function createInvite(db, castle, { expiresIn, maxUses, label }) {
  const seconds = expiresIn == null ? null : Number(expiresIn);
  if (seconds != null && (!Number.isInteger(seconds) || seconds < 60 || seconds > MAX_INVITE_SECONDS)) return null;
  const cap = maxUses == null ? null : Number(maxUses);
  if (cap != null && (!Number.isInteger(cap) || cap < 1 || cap > MAX_INVITE_USES)) return null;
  if (label != null && (typeof label !== 'string' || [...label].length > MAX_LABEL * 2)) return null;
  const who = cleanText(label, MAX_LABEL) || null;
  const key = randomKey(24);
  const id = randomKey(ID_BYTES);
  const at = now();
  await db
    .prepare('INSERT INTO invites (id, castle, key_hash, created, expires, max_uses, label) VALUES (?, ?, ?, ?, ?, ?, ?)')
    .bind(id, castle, await sha256(key), at, seconds == null ? null : at + seconds, cap, who)
    .run();
  await note(db, castle, null, 'invite.made', id);
  return { id, key, created: at, expires: seconds == null ? null : at + seconds, maxUses: cap, uses: 0, revoked: 0, label: who };
}

export async function revokeInvite(db, castle, id) {
  if (typeof id !== 'string' || id.length > MAX_KEY_CHARS) return false;
  const done = await db.prepare('UPDATE invites SET revoked = 1 WHERE id = ? AND castle = ? RETURNING id').bind(id, castle).first();
  if (done) await note(db, castle, null, 'invite.revoked', id);
  return !!done;
}

/**
 * A box keeps its own shown name and door address current. The first call from a box whose
 * secret is set makes the castle's row, so nobody edits the database by hand.
 * @returns {Promise<{castle: object} | {error: string}>}
 */
export async function updateCastle(db, name, { title, door }) {
  if (!validName(name) || ROUTE_NAMES.includes(name)) return { error: 'that name cannot be a castle' };
  if (title != null && typeof title !== 'string') return { error: 'title must be text' };
  if (door != null && (typeof door !== 'string' || !DOOR_ADDRESS.test(door))) return { error: 'door must be https://<name>[:port] with nothing after it' };
  const shown = title == null ? null : cleanText(title, MAX_TITLE);
  if (title != null && !shown) return { error: 'title cannot be empty' };
  const had = await db.prepare('SELECT name, title, door FROM castles WHERE name = ?').bind(name).first();
  if (!had) {
    if (!door) return { error: 'a new castle needs its door address' };
    if (await db.prepare('SELECT name FROM reserved WHERE name = ?').bind(name).first()) return { error: 'that name cannot be a castle' };
    await db.prepare('INSERT INTO castles (name, title, door, created) VALUES (?, ?, ?, ?)').bind(name, shown || name, door, now()).run();
    await note(db, name, null, 'castle.made');
    return { castle: { name, title: shown || name, door } };
  }
  const next = { name, title: shown ?? had.title, door: door ?? had.door };
  if (next.title !== had.title || next.door !== had.door) {
    await db.prepare('UPDATE castles SET title = ?, door = ? WHERE name = ?').bind(next.title, next.door, name).run();
    await note(db, name, null, 'castle.updated');
  }
  return { castle: next };
}
