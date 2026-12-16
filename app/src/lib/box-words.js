// What the box says when it refuses, in words fit to show a person. The box's own short
// answers are written for programs: a bare "not found" in a note at the bottom of the screen
// says nothing about what was looked for.

const GONE = 'That is not there any more.';

/** @param {number} status  @param {unknown} said the box's own words, if it gave any */
export function boxWords(status, said) {
  const words = typeof said === 'string' ? said.trim() : '';
  if (/^not found\.?$/i.test(words) || (!words && status === 404)) return GONE;
  return words || `Box error ${status}`;
}

/**
 * Whether a listing failed only because the person's own folder was never made (a box set up
 * before it made the Owner's). Nothing is wrong and nothing is lost: there is nothing in it.
 */
export function notMadeYet(err, id, myFolder) {
  return err?.status === 404 && !!myFolder && id === myFolder.id;
}
