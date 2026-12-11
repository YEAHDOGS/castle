// The dial's keys (components/WheelMenu.svelte): a letter turns to the sections whose names
// start with it, in alphabetical order. Pressed again, it turns to the next of them, round
// and round: T once is Theater, twice is Transfers, a third time Theater again. A digit
// opens the section in that place; a comma is Settings.

/** Extra keys for a section, beyond its letter. Comma is Settings, as in many apps. */
const ALIASES = { ',': 'settings' };

/** The sections in `list` whose names start with `letter`, in alphabetical order. */
export function sectionsForLetter(list, letter) {
  const l = letter.toLowerCase();
  return list.filter((s) => s.label.toLowerCase().startsWith(l)).sort((a, b) => a.label.localeCompare(b.label, undefined, { sensitivity: 'base' }));
}

/**
 * What a key does on the dial, given the sections it shows (`list`, in the dial's order) and
 * the one under the beam (`activeId`): `{ section, more }`, where `more` says other sections
 * share the letter (so the dial waits for another press before it opens one). Null for a key
 * that does nothing.
 */
export function sectionForKey(key, list, activeId) {
  if (!key || key.length !== 1) return null;
  const k = key.toLowerCase();
  if (ALIASES[k]) {
    const section = list.find((s) => s.id === ALIASES[k]);
    return section ? { section, more: false } : null;
  }
  if (k >= '1' && k <= '9') {
    const section = list[Number(k) - 1];
    return section ? { section, more: false } : null;
  }
  if (!/\p{L}/u.test(k)) return null;
  const group = sectionsForLetter(list, k);
  if (!group.length) return null;
  const at = group.findIndex((s) => s.id === activeId);
  return { section: group[(at + 1) % group.length], more: group.length > 1 };
}
