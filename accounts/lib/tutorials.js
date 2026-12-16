// Which tutorials an account has had (people.tutorials, migrations/0005_tutorials.sql).
// The app shows one only when this says the account has not had it, and notes it here first.

const SECTION = /^[a-z][a-z0-9-]{0,23}$/;
/** Far more than Castle has sections: what one account can make a row hold. */
const MAX_CHARS = 600;

const view = (kept) => {
  const all = kept === 'all';
  return { all, seen: all ? [] : String(kept || '').split(' ').filter(Boolean) };
};

/** @returns {Promise<{ all: boolean, seen: string[] }>} */
export async function tutorialsOf(db, person) {
  const row = await db.prepare('SELECT tutorials FROM people WHERE id = ?').bind(person).first();
  return view(row ? row.tutorials : 'all');
}

/**
 * Notes one section's tutorial as had, or (`all`) every one, for good. One statement each, so
 * two devices at once lose nothing. null when `section` is not a section's id.
 */
export async function noteTutorial(db, person, { section, all } = {}) {
  if (all === true) {
    await db.prepare("UPDATE people SET tutorials = 'all' WHERE id = ?").bind(person).run();
  } else {
    if (typeof section !== 'string' || !SECTION.test(section) || section === 'all') return null;
    await db
      .prepare(
        `UPDATE people SET tutorials = trim(tutorials || ' ' || ?1)
         WHERE id = ?2 AND tutorials <> 'all' AND instr(' ' || tutorials || ' ', ' ' || ?1 || ' ') = 0 AND length(tutorials) < ${MAX_CHARS}`,
      )
      .bind(section, person)
      .run();
  }
  return tutorialsOf(db, person);
}
