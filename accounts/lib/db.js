// castle.dogs.red's accounts data layer (D1), the part that takes a castle away again: its
// owner deletes it, every row of it goes in one batch, and the name is free for a new castle.
// The rest of the data layer is door.js.
//
// What a castle is in D1: its `castles` row, its box's secrets (`box_keys`), who belongs to it
// and who asked (`members`), its invite links (`invites`), its base page and picture
// (`pages`), and, from before SessionStore, claim codes (`links`). The box itself is not
// touched: its files stay where they are, and it stops being a castle only when it is told to
// forget its pairing (castled/src/door/pair.rs `unpair`).

import { boxKeys } from './box.js';
import { isAllowedCastleName, now } from './util.js';

const MAX_KEY_CHARS = 128;

/** Every table with a row per castle, children first: `castles` goes last (foreign keys). */
export const CASTLE_TABLES = ['pages', 'links', 'invites', 'members', 'box_keys'];

const changesOf = (result) => Number(result?.meta?.changes ?? result?.changes ?? 0);
const missingTable = (err) => /no such table/i.test(String(err?.message || err));

/** The castle's approved owner (a person's id), or null: a claim still waiting is not one. */
export async function castleOwner(db, castle) {
  if (!isAllowedCastleName(castle)) return null;
  const row = await db.prepare("SELECT person FROM members WHERE castle = ? AND role = 'owner' AND status = 'approved'").bind(castle).first();
  return row?.person || null;
}

/** Whether a table is there (a migration not applied yet leaves one out). */
async function hasTable(db, table) {
  try {
    await db.prepare(`SELECT 1 FROM ${table} LIMIT 1`).first();
    return true;
  } catch (err) {
    if (missingTable(err)) return false;
    throw err;
  }
}

/**
 * The castle's approved owner deletes it: every row of it in D1 goes in one batch (all or
 * nothing), and its name can be taken again at once. Nobody else can: not a member, not an
 * owner whose claim the box has not confirmed, not someone who is the owner of another castle.
 *
 * A castle whose box signs with the DOOR_BOX_KEYS secret (the owner's first box, set by hand)
 * is refused as 'fixed': its secret would still be known here, so its box would make the
 * castle again on its next call. That secret is taken out by hand first.
 *
 * The batch itself checks the owner again (each DELETE is for a castle this person owns right
 * now), so an ownership that changed between the look and the delete removes nothing.
 *
 * @returns {Promise<{castle: string, removed: {members: number, invites: number, boxKeys: number, pages: number}} | {error: 'missing' | 'forbidden' | 'fixed' | 'changed'}>}
 */
export async function deleteCastle(env, db, name, person) {
  if (typeof person !== 'string' || !person || person.length > MAX_KEY_CHARS) return { error: 'forbidden' };
  if (!isAllowedCastleName(name)) return { error: 'missing' };
  const castle = await db.prepare('SELECT name FROM castles WHERE name = ?').bind(name).first();
  if (!castle) return { error: 'missing' };
  if ((await castleOwner(db, name)) !== person) return { error: 'forbidden' };
  if (boxKeys(env, name).length) return { error: 'fixed' };

  const tables = [];
  for (const table of CASTLE_TABLES) if (await hasTable(db, table)) tables.push(table);
  // The owner's own row is what every DELETE before it is checked against, so `members` goes
  // last of the castle's tables; `castles` then goes only when no member row is left, and the
  // event is written only when the castle is gone.
  const ordered = [...tables.filter((t) => t !== 'members'), 'members'];
  const owned = "EXISTS (SELECT 1 FROM members own WHERE own.castle = ? AND own.person = ? AND own.role = 'owner' AND own.status = 'approved')";
  const statements = ordered.map((table) => db.prepare(`DELETE FROM ${table} WHERE castle = ? AND ${owned}`).bind(name, name, person));
  statements.push(db.prepare('DELETE FROM castles WHERE name = ? AND NOT EXISTS (SELECT 1 FROM members m WHERE m.castle = ?)').bind(name, name));
  statements.push(
    db
      .prepare("INSERT INTO events (at, castle, person, what, detail) SELECT ?, ?, ?, 'castle.deleted', '' WHERE NOT EXISTS (SELECT 1 FROM castles WHERE name = ?)")
      .bind(now(), name, person, name),
  );
  let results;
  try {
    results = await db.batch(statements);
  } catch (err) {
    // A row of the castle's in a table this does not know (a foreign key held): nothing went.
    if (/foreign key/i.test(String(err?.message || err))) return { error: 'changed' };
    throw err;
  }
  // The owner's row was gone by the time the batch ran: the castle is still there, whole.
  if (!changesOf(results[ordered.length])) return { error: 'changed' };
  const count = (table) => {
    const i = ordered.indexOf(table);
    return i < 0 ? 0 : changesOf(results[i]);
  };
  return { castle: name, removed: { members: count('members'), invites: count('invites'), boxKeys: count('box_keys'), pages: count('pages') } };
}
