// castle.dogs.red's accounts data layer (D1): people, handles & 30-day handle redirects,
// castles, rich invites (expiry, maxUses, atomic onePerson, note, grant summary),
// memberships, owner claims, and browser/app ticket hand-off.
//
// Live sessions, app tokens, device codes and claim codes live in SessionStore (sessions.js).

import {
  DAY_SECONDS,
  RESERVED_CASTLE_NAMES,
  cleanText,
  isAllowedCastleName,
  normalizeHandle,
  now,
  randomKey,
  redirect,
  sha256,
  siteOf,
  validHandle,
} from './util.js';
import { mintTicket } from './box.js';
import { approvePair, consumeClaim, lookupClaim, pairByCode, undoPair } from './sessions.js';

export const HANDLE_REDIRECT_DAYS = 30;
export const MAX_INVITE_SECONDS = 90 * DAY_SECONDS;
export const MIN_INVITE_SECONDS = 60;
export const MAX_INVITE_USES = 50;
export const DEFAULT_INVITE_USES = 1;
export const MAX_NAME = 60;
export const MAX_LABEL = 60;
export const MAX_NOTE = 280;
export const MAX_SUMMARY_ITEMS = 20;
export const MAX_SUMMARY_CHARS = 120;
export const MAX_TITLE = 80;
const MAX_KEY_CHARS = 128;
const ID_BYTES = 12;

/** Reserved first path segments exported as an array for existing callers. */
export const ROUTE_NAMES = [...RESERVED_CASTLE_NAMES];

const DOOR_ADDRESS = /^https:\/\/[a-z0-9](?:[a-z0-9.-]{0,251}[a-z0-9])?(?::\d{1,5})?(?:\/[a-z0-9-]{4,30})?$/;

export async function note(db, castle, person, what, detail = '') {
  await db.prepare('INSERT INTO events (at, castle, person, what, detail) VALUES (?, ?, ?, ?, ?)').bind(now(), castle, person, what, detail).run();
}

/** The castle by its address name, or null. */
export async function castleByName(db, name) {
  if (!isAllowedCastleName(name)) return null;
  try {
    return await db.prepare('SELECT name, title, door, reach FROM castles WHERE name = ?').bind(name).first();
  } catch (err) {
    // Migration 0004 (castles.reach) not applied yet: every castle is reached as before.
    if (!/no such column/i.test(String(err?.message || err))) throw err;
    const row = await db.prepare('SELECT name, title, door FROM castles WHERE name = ?').bind(name).first();
    return row ? { ...row, reach: 'vpc' } : null;
  }
}

// ---- People, handles, and 30-day handle redirects ----

export async function personById(db, id) {
  if (typeof id !== 'string' || !id || id.length > MAX_KEY_CHARS) return null;
  return db.prepare('SELECT id, name, handle, providers FROM people WHERE id = ?').bind(id).first();
}

export async function personByHandle(db, handle) {
  if (!validHandle(handle)) return null;
  return db.prepare('SELECT id, name, handle, providers FROM people WHERE handle = ?').bind(handle).first();
}

/**
 * Checks whether `oldHandle` has an active 30-day redirect owned by `personId`.
 * Only ever returns true for the signed-in owner (prevents handle enumeration).
 */
export async function ownerHandleRedirect(db, oldHandle, personId, at = now()) {
  if (!validHandle(oldHandle) || !personId) return false;
  const row = await db
    .prepare('SELECT old_handle FROM handle_redirects WHERE old_handle = ? AND person = ? AND expires > ?')
    .bind(oldHandle, personId, at)
    .first();
  return !!row;
}

/**
 * Updates a person's handle from Clerk's username. When an existing handle changes, records
 * a 30-day redirect from the old handle to this person so their bookmarks keep working.
 */
export async function syncHandle(db, personId, currentHandle, givenHandle, at = now()) {
  const next = normalizeHandle(givenHandle);
  if (!next || next === currentHandle) return currentHandle || null;

  // Sweep expired redirects so freed handles can be claimed again.
  await db.prepare('DELETE FROM handle_redirects WHERE expires <= ?').bind(at).run();

  // Check if another person owns `next` or holds an active redirect for it.
  const takenBy = await db.prepare('SELECT id FROM people WHERE handle = ? AND id != ?').bind(next, personId).first();
  if (takenBy) return currentHandle || null;
  const heldBy = await db.prepare('SELECT person FROM handle_redirects WHERE old_handle = ? AND person != ? AND expires > ?').bind(next, personId, at).first();
  if (heldBy) return currentHandle || null;

  const stmts = [
    db.prepare('DELETE FROM handle_redirects WHERE old_handle = ? AND person = ?').bind(next, personId),
    db.prepare('UPDATE people SET handle = ? WHERE id = ?').bind(next, personId),
  ];
  if (currentHandle && currentHandle !== next) {
    stmts.push(
      db
        .prepare('INSERT OR REPLACE INTO handle_redirects (old_handle, person, expires) VALUES (?, ?, ?)')
        .bind(currentHandle, personId, at + HANDLE_REDIRECT_DAYS * DAY_SECONDS),
    );
  }
  await db.batch(stmts);
  if (currentHandle && currentHandle !== next) {
    await note(db, null, personId, 'handle.changed');
  }
  return next;
}

/**
 * The person behind a Clerk user, made the first time they sign in. Clerk's name fills in a
 * missing one and is never copied over a name the person has; `providers` and `handle` are
 * kept current on sign-in.
 * @param {{name: string, handle?: string, providers: string, earlier?: Array} | null} seen
 * @returns {Promise<{id: string, name: string, handle: string | null, fresh: boolean} | null>}
 */
/**
 * Keeps the verified Google and Apple ids next to the Clerk id. A Google account's id is the
 * same under every Clerk instance, so moving Clerk (development to production) gives the same
 * person a new Clerk id that still finds its way back here through these.
 */
async function keepEarlier(db, person, seen, at = now()) {
  const ways = (seen?.earlier || []).slice(0, 4);
  if (!ways.length) return;
  await db.batch(ways.map(({ provider, subject }) => db.prepare('INSERT OR IGNORE INTO identities (provider, subject, person, created) VALUES (?, ?, ?, ?)').bind(provider, subject, person, at)));
}

export async function personFor(db, subject, seen) {
  const found = await db
    .prepare("SELECT p.id, p.name, p.handle, p.providers FROM identities i JOIN people p ON p.id = i.person WHERE i.provider = 'clerk' AND i.subject = ?")
    .bind(subject)
    .first();
  if (found) {
    const name = found.name || seen?.name || '';
    if (seen && (name !== found.name || seen.providers !== found.providers)) {
      await db.prepare('UPDATE people SET name = ?, providers = ? WHERE id = ?').bind(name, seen.providers, found.id).run();
    }
    const handle = seen?.handle ? await syncHandle(db, found.id, found.handle, seen.handle) : found.handle || null;
    await keepEarlier(db, found.id, seen);
    return { id: found.id, name, handle, fresh: false };
  }
  if (!seen) return null;
  const at = now();
  for (const { provider, subject: was } of (seen.earlier || []).slice(0, 4)) {
    const old = await db.prepare('SELECT p.id, p.name, p.handle FROM identities i JOIN people p ON p.id = i.person WHERE i.provider = ? AND i.subject = ?').bind(provider, was).first();
    if (!old) continue;
    const name = old.name || seen.name || '';
    await db.batch([
      db.prepare("INSERT OR IGNORE INTO identities (provider, subject, person, created) VALUES ('clerk', ?, ?, ?)").bind(subject, old.id, at),
      db.prepare('UPDATE people SET name = ?, providers = ? WHERE id = ?').bind(name, seen.providers, old.id),
    ]);
    const handle = seen.handle ? await syncHandle(db, old.id, old.handle, seen.handle, at) : old.handle || null;
    await note(db, null, old.id, 'person.carried', provider);
    return { id: old.id, name, handle, fresh: false };
  }
  const id = randomKey(ID_BYTES);
  await db.batch([
    db.prepare('INSERT INTO people (id, name, providers, created) VALUES (?, ?, ?, ?)').bind(id, seen.name, seen.providers, at),
    db.prepare("INSERT INTO identities (provider, subject, person, created) VALUES ('clerk', ?, ?, ?)").bind(subject, id, at),
  ]);
  const handle = seen.handle ? await syncHandle(db, id, null, seen.handle, at) : null;
  await keepEarlier(db, id, seen, at);
  return { id, name: seen.name, handle, fresh: true };
}

/** The name a person chose for themselves ("What should we call you?"). '' when it is not a name. */
export async function setName(db, person, given) {
  const name = cleanText(given, MAX_NAME);
  // A display name, never an email address or a bare long number.
  if (!name || /[@<>]/.test(name) || /^\d{7,}$/.test(name.replace(/[\s().+-]/g, ''))) return '';
  await db.prepare('UPDATE people SET name = ? WHERE id = ?').bind(name, person).run();
  return name;
}

// ---- Invites and membership ----

function parseSummary(raw) {
  if (!raw) return [];
  try {
    const arr = JSON.parse(raw);
    return Array.isArray(arr) ? arr.filter((item) => typeof item === 'string' && item.trim()) : [];
  } catch {
    return [];
  }
}

function validateSummary(input) {
  if (input === undefined || input === null) return { ok: true, value: null, list: [] };
  if (!Array.isArray(input) || input.length > MAX_SUMMARY_ITEMS) return { ok: false };
  const list = [];
  for (const item of input) {
    if (typeof item !== 'string') return { ok: false };
    const cleaned = cleanText(item, MAX_SUMMARY_CHARS);
    if (cleaned) list.push(cleaned);
  }
  return { ok: true, value: list.length ? JSON.stringify(list) : null, list };
}

function parseInviteExpiry({ expires, expiresIn }, at) {
  if (expires !== undefined && expires !== null) {
    let ts;
    if (typeof expires === 'number') {
      ts = expires;
    } else if (typeof expires === 'string' && expires.trim()) {
      const asNum = Number(expires);
      if (Number.isInteger(asNum) && /^\d+$/.test(expires.trim())) ts = asNum;
      else {
        const parsed = Date.parse(expires);
        if (Number.isNaN(parsed)) return null;
        ts = Math.floor(parsed / 1000);
      }
    } else {
      return null;
    }
    if (!Number.isInteger(ts)) return null;
    const delta = ts - at;
    if (delta < MIN_INVITE_SECONDS || delta > MAX_INVITE_SECONDS) return null;
    return ts;
  }
  if (expiresIn !== undefined && expiresIn !== null) {
    const seconds = Number(expiresIn);
    if (!Number.isInteger(seconds) || seconds < MIN_INVITE_SECONDS || seconds > MAX_INVITE_SECONDS) return null;
    return at + seconds;
  }
  return null;
}

function formatInviteRow(row) {
  return {
    id: row.id,
    created: row.created,
    expires: row.expires,
    maxUses: row.max_uses,
    uses: row.uses,
    revoked: row.revoked,
    onePerson: row.one_person !== 0,
    boundPerson: row.bound_person || null,
    label: row.label || null,
    note: row.note || null,
    summary: parseSummary(row.summary),
  };
}

export async function membership(db, castle, person) {
  return db.prepare('SELECT status, role, decided FROM members WHERE castle = ? AND person = ?').bind(castle, person).first();
}

/** Every castle a person belongs to or has asked to join, the ones they can open first. */
export async function castlesOf(db, person) {
  const { results } = await db
    .prepare("SELECT c.name, c.title, m.status, m.role, m.asked FROM members m JOIN castles c ON c.name = m.castle WHERE m.person = ? ORDER BY CASE m.status WHEN 'approved' THEN 0 WHEN 'pending' THEN 1 ELSE 2 END, c.title COLLATE NOCASE LIMIT 200")
    .bind(person)
    .all();
  return results.map((row) => ({ name: row.name, title: row.title || row.name, status: row.status, role: row.role, asked: row.asked }));
}

/**
 * An invite by its key whatever its state (ended ones too). Checks expiry, maxUses, revocation,
 * and onePerson binding (for `personId`, if signed in). Never exposes the owner-only `label`.
 */
export async function inviteByKey(db, castle, key, personId = null, at = now()) {
  if (!key || typeof key !== 'string' || key.length > MAX_KEY_CHARS) return null;
  const row = await db
    .prepare('SELECT id, castle, created, expires, max_uses, uses, revoked, one_person, bound_person, note, summary FROM invites WHERE key_hash = ? AND castle = ?')
    .bind(await sha256(key), castle)
    .first();
  if (!row) return null;
  const onePerson = row.one_person !== 0;
  const boundOther = onePerson && !!row.bound_person && row.bound_person !== personId;
  const live = !row.revoked && (row.expires === null || row.expires > at) && (row.max_uses === null || row.uses < row.max_uses) && !boundOther;
  return {
    id: row.id,
    castle: row.castle,
    created: row.created,
    expires: row.expires,
    maxUses: row.max_uses,
    uses: row.uses,
    onePerson,
    boundPerson: row.bound_person || null,
    note: row.note || '',
    summary: parseSummary(row.summary),
    live,
  };
}

/** An invite that can still be used by `personId`, or null. */
export async function liveInvite(db, castle, key, personId = null, at = now()) {
  const found = await inviteByKey(db, castle, key, personId, at);
  return found?.live ? found : null;
}

/**
 * Uses an invite for a person: counts one use and binds `one_person` atomically in a single
 * conditional SQLite UPDATE so concurrent requests can never exceed `max_uses` or let a second
 * person claim a one-person invite.
 * @returns {Promise<string>} the membership status, or '' when the invite cannot be used
 */
export async function useInvite(db, invite, castle, person, at = now()) {
  const had = await membership(db, castle, person);
  const again = had?.status === 'denied' && invite.created > (had.decided || 0);
  if (had && !again) return had.status;

  // One atomic UPDATE decides expiry, max_uses, revocation, and one_person binding.
  const used = await db
    .prepare(
      `UPDATE invites
       SET uses = uses + 1,
           bound_person = CASE WHEN one_person = 1 AND bound_person IS NULL THEN ? ELSE bound_person END
       WHERE id = ?
         AND castle = ?
         AND revoked = 0
         AND (expires IS NULL OR expires > ?)
         AND (max_uses IS NULL OR uses < max_uses)
         AND (one_person = 0 OR bound_person IS NULL OR bound_person = ?)
       RETURNING id`,
    )
    .bind(person, invite.id, castle, at, person)
    .first();
  if (!used) return '';

  if (again) {
    await db
      .prepare("UPDATE members SET status = 'pending', role = 'member', invite = ?, asked = ?, decided = NULL WHERE castle = ? AND person = ? AND status = 'denied'")
      .bind(invite.id, at, castle, person)
      .run();
  } else {
    await db
      .prepare("INSERT OR IGNORE INTO members (castle, person, status, role, invite, asked) VALUES (?, ?, 'pending', 'member', ?, ?)")
      .bind(castle, person, invite.id, at)
      .run();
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
 * Canonical door base URL for a castle: always https://castle.dogs.red/<castle> (never a
 * Tailscale Funnel address).
 */
export const castleDoorUrl = (env, castleName) => `${siteOf(env)}/${castleName}`;

/**
 * Where an approved member's browser goes: https://castle.dogs.red/<castle>/enter?t=<ticket>[&next=...]
 * `next` is passed through only when it starts with `/<castle>/apps/` (already checked by appTarget).
 * Null when the castle has no door secret yet.
 */
export async function enterUrl(env, castle, person, next = '', role = '') {
  const ticket = await mintTicket(env, { castle: castle.name, person: person.id, name: person.name || '' });
  if (!ticket) return null;
  const prefix = `/${castle.name}/apps/`;
  const onward = typeof next === 'string' && next.startsWith(prefix) ? `&next=${encodeURIComponent(next)}` : '';
  // Only so the page can say who allows a new device: the box decides, whatever this says.
  const owner = role === 'owner' ? '&o=1' : '';
  return `${castleDoorUrl(env, castle.name)}/enter?t=${encodeURIComponent(ticket)}${onward}${owner}`;
}

/**
 * Sends an approved member's browser to /<castle>/enter, the page where the device signs in
 * at the castle's own door with its key (pages.js `entryPage`, door-entry.js).
 */
export async function enterCastle(env, castle, person, next = '', role = '') {
  const url = await enterUrl(env, castle, person, next, role);
  return url ? redirect(url) : null;
}

/** A ticket for someone waiting to be let in, to show the box the device they ask from. */
export const joinTicket = (env, castle, person) => mintTicket(env, { castle: castle.name, person: person.id, name: person.name || '', join: true });

// ---- The owner's link (castle.dogs.red/claim) ----

/** The castle a live claim code is for, without consuming it. */
export async function linkedCastle(env, db, code) {
  const castleName = await lookupClaim(env, code);
  if (!castleName) return null;
  return castleByName(db, castleName);
}

/**
 * The signed-in person claims a castle with its link code: a member row with role 'owner',
 * pending until an admin on the box confirms it. The cloud never makes anyone an owner alone.
 * @returns {Promise<{castle: string} | {error: 'ended' | 'taken'}>}
 */
export async function claimCastle(env, db, code, person) {
  const castle = await linkedCastle(env, db, code);
  if (!castle) return { error: 'ended' };
  const owner = await db.prepare("SELECT person FROM members WHERE castle = ? AND role = 'owner' AND status IN ('pending', 'approved')").bind(castle.name).first();
  if (owner && owner.person !== person) return { error: 'taken' };
  const consumed = await consumeClaim(env, code);
  if (!consumed || consumed !== castle.name) return { error: 'ended' };
  if (owner) return { castle: castle.name };
  try {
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
    .prepare('SELECT m.person, p.name, p.handle, m.status, m.role, m.invite, (SELECT i.label FROM invites i WHERE i.id = m.invite AND i.castle = m.castle) AS label, m.asked, m.decided, p.providers FROM members m JOIN people p ON p.id = m.person WHERE m.castle = ? ORDER BY m.asked DESC LIMIT 200')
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
  const { results } = await db
    .prepare('SELECT id, created, expires, max_uses, uses, revoked, one_person, bound_person, label, note, summary FROM invites WHERE castle = ? ORDER BY created DESC LIMIT 100')
    .bind(castle)
    .all();
  return results.map(formatInviteRow);
}

/**
 * Creates a new invite with bounds enforced:
 * - expires or expiresIn: required, 1 minute to 90 days from now
 * - maxUses: 1..=50 (default 1)
 * - onePerson: boolean (default true)
 * - label: optional, <= 60 chars (owner-only)
 * - note: optional, <= 280 chars plain text (shown escaped on invite page)
 * - summary: optional array of plain-word grant strings (<= 20 items, <= 120 chars each)
 */
export async function createInvite(db, castle, fields = {}, at = now()) {
  const expires = parseInviteExpiry({ expires: fields.expires, expiresIn: fields.expiresIn }, at);
  if (expires === null) return null;
  const cap = fields.maxUses == null ? DEFAULT_INVITE_USES : Number(fields.maxUses);
  if (!Number.isInteger(cap) || cap < 1 || cap > MAX_INVITE_USES) return null;
  const onePerson = fields.onePerson === undefined ? true : fields.onePerson;
  if (typeof onePerson !== 'boolean') return null;
  if (fields.label != null && (typeof fields.label !== 'string' || [...fields.label].length > MAX_LABEL * 2)) return null;
  if (fields.note != null && (typeof fields.note !== 'string' || [...fields.note].length > MAX_NOTE * 2)) return null;
  const summaryCheck = validateSummary(fields.summary);
  if (!summaryCheck.ok) return null;

  const who = fields.label == null ? null : cleanText(fields.label, MAX_LABEL) || null;
  const noteText = fields.note == null ? null : cleanText(fields.note, MAX_NOTE) || null;
  const key = randomKey(32);
  const id = randomKey(ID_BYTES);

  await db
    .prepare('INSERT INTO invites (id, castle, key_hash, created, expires, max_uses, one_person, label, note, summary) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)')
    .bind(id, castle, await sha256(key), at, expires, cap, onePerson ? 1 : 0, who, noteText, summaryCheck.value)
    .run();
  await note(db, castle, null, 'invite.made', id);
  return {
    id,
    key,
    created: at,
    expires,
    maxUses: cap,
    uses: 0,
    revoked: 0,
    onePerson,
    boundPerson: null,
    label: who,
    note: noteText,
    summary: summaryCheck.list,
  };
}

/** Updates an existing invite's editable fields (box-signed only). */
export async function editInvite(db, castle, fields = {}, at = now()) {
  const id = typeof fields.id === 'string' ? fields.id : '';
  if (!id || id.length > MAX_KEY_CHARS) return { error: 'missing invite id', status: 400 };
  const existing = await db
    .prepare('SELECT id, created, expires, max_uses, uses, revoked, one_person, bound_person, label, note, summary FROM invites WHERE id = ? AND castle = ?')
    .bind(id, castle)
    .first();
  if (!existing) return { error: 'no such invite', status: 404 };

  let expires = existing.expires;
  if (fields.expires !== undefined || fields.expiresIn !== undefined) {
    const parsed = parseInviteExpiry({ expires: fields.expires, expiresIn: fields.expiresIn }, at);
    if (parsed === null) return { error: 'expires must be between 1 minute and 90 days from now', status: 400 };
    expires = parsed;
  }

  let maxUses = existing.max_uses;
  if (fields.maxUses !== undefined) {
    const cap = Number(fields.maxUses);
    if (!Number.isInteger(cap) || cap < 1 || cap > MAX_INVITE_USES) return { error: 'maxUses must be an integer between 1 and 50', status: 400 };
    maxUses = cap;
  }

  let onePerson = existing.one_person !== 0;
  if (fields.onePerson !== undefined) {
    if (typeof fields.onePerson !== 'boolean') return { error: 'onePerson must be true or false', status: 400 };
    onePerson = fields.onePerson;
  }

  let label = existing.label;
  if (fields.label !== undefined) {
    if (fields.label !== null && (typeof fields.label !== 'string' || [...fields.label].length > MAX_LABEL * 2)) return { error: 'label is invalid', status: 400 };
    label = fields.label == null ? null : cleanText(fields.label, MAX_LABEL) || null;
  }

  let noteText = existing.note;
  if (fields.note !== undefined) {
    if (fields.note !== null && (typeof fields.note !== 'string' || [...fields.note].length > MAX_NOTE * 2)) return { error: 'note is invalid', status: 400 };
    noteText = fields.note == null ? null : cleanText(fields.note, MAX_NOTE) || null;
  }

  let summaryRaw = existing.summary;
  if (fields.summary !== undefined) {
    const check = validateSummary(fields.summary);
    if (!check.ok) return { error: 'summary must be an array of up to 20 short strings', status: 400 };
    summaryRaw = check.value;
  }

  await db
    .prepare('UPDATE invites SET expires = ?, max_uses = ?, one_person = ?, label = ?, note = ?, summary = ? WHERE id = ? AND castle = ?')
    .bind(expires, maxUses, onePerson ? 1 : 0, label, noteText, summaryRaw, id, castle)
    .run();
  await note(db, castle, null, 'invite.edited', id);

  const updated = await db
    .prepare('SELECT id, created, expires, max_uses, uses, revoked, one_person, bound_person, label, note, summary FROM invites WHERE id = ? AND castle = ?')
    .bind(id, castle)
    .first();
  return { invite: formatInviteRow(updated) };
}

export async function revokeInvite(db, castle, id) {
  if (typeof id !== 'string' || id.length > MAX_KEY_CHARS) return false;
  const done = await db.prepare('UPDATE invites SET revoked = 1 WHERE id = ? AND castle = ? RETURNING id').bind(id, castle).first();
  if (done) await note(db, castle, null, 'invite.revoked', id);
  return !!done;
}

/**
 * A box keeps its own shown name and door address current. Enforces the 4..=30 castle-name
 * rule, reserved first path segments, and D1 `reserved` table.
 * @returns {Promise<{castle: object} | {error: string}>}
 */
export async function updateCastle(env, db, name, { title, door }) {
  if (!isAllowedCastleName(name)) return { error: 'that name cannot be a castle' };
  if (title != null && typeof title !== 'string') return { error: 'title must be text' };
  const canonicalDoor = castleDoorUrl(env, name);
  if (door != null && (typeof door !== 'string' || !DOOR_ADDRESS.test(door))) {
    return { error: `door must be a valid https:// address such as ${canonicalDoor}` };
  }
  const shown = title == null ? null : cleanText(title, MAX_TITLE);
  if (title != null && !shown) return { error: 'title cannot be empty' };
  const had = await db.prepare('SELECT name, title, door FROM castles WHERE name = ?').bind(name).first();
  if (!had) {
    if (await db.prepare('SELECT name FROM reserved WHERE name = ?').bind(name).first()) return { error: 'that name cannot be a castle' };
    const doorAddr = door || canonicalDoor;
    await db.prepare('INSERT INTO castles (name, title, door, created) VALUES (?, ?, ?, ?)').bind(name, shown || name, doorAddr, now()).run();
    await note(db, name, null, 'castle.made');
    return { castle: { name, title: shown || name, door: doorAddr } };
  }
  const next = { name, title: shown ?? had.title, door: door ?? had.door };
  if (next.title !== had.title || next.door !== had.door) {
    await db.prepare('UPDATE castles SET title = ?, door = ? WHERE name = ?').bind(next.title, next.door, name).run();
    await note(db, name, null, 'castle.updated');
  }
  return { castle: next };
}

// ---- A box that set itself up (castle.dogs.red/pair, notes/self-host.md) ----

/** Why a name cannot be a new castle's, in a few words, or '' when it can. */
export async function castleNameTaken(db, name) {
  if (!isAllowedCastleName(name)) return 'Use 4 to 30 lowercase letters, numbers or hyphens.';
  if (await db.prepare('SELECT name FROM castles WHERE name = ?').bind(name).first()) return 'That name is taken.';
  if (await db.prepare('SELECT name FROM reserved WHERE name = ?').bind(name).first()) return 'That name is taken.';
  return '';
}

/**
 * The signed-in person takes the box waiting under `code`: the castle `name` is made, the
 * box's secret kept (box_keys), the castle reached through its uplink, and the person its
 * approved owner. The box learns all of it on its next poll. A box can be paired only by
 * whoever saw its code, which only the box shows.
 * @returns {Promise<{castle: string, title: string} | {error: 'ended' | 'taken' | 'name', why?: string}>}
 */
export async function pairCastle(env, db, code, person, { name, title } = {}) {
  const wanted = String(name || '');
  const why = await castleNameTaken(db, wanted);
  if (why) return { error: why === 'That name is taken.' ? 'taken' : 'name', why };
  const waiting = await pairByCode(env, code);
  if (!waiting || waiting.approved) return { error: 'ended' };
  const shown = cleanText(String(title || ''), MAX_TITLE) || wanted;
  const key = await approvePair(env, code, { castle: wanted, title: shown, person: person.id, personName: person.name || '' });
  if (!key || !/^[0-9a-f]{64}$/.test(key)) return { error: 'ended' };
  const at = now();
  try {
    await db.batch([
      db.prepare("INSERT INTO castles (name, title, door, created, reach) VALUES (?, ?, ?, ?, 'uplink')").bind(wanted, shown, castleDoorUrl(env, wanted), at),
      db.prepare('INSERT INTO box_keys (castle, key, created) VALUES (?, ?, ?)').bind(wanted, key, at),
      db.prepare("INSERT INTO members (castle, person, status, role, invite, asked, decided) VALUES (?, ?, 'approved', 'owner', NULL, ?, ?)").bind(wanted, person.id, at, at),
    ]);
  } catch {
    await undoPair(env, code);
    return { error: 'taken', why: 'That name is taken.' };
  }
  await note(db, wanted, person.id, 'castle.paired', waiting.host);
  return { castle: wanted, title: shown };
}
