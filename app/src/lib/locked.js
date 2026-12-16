// The small rules of Storage > Locked (components/LockedView.svelte), apart from the page.

/** The shortest passphrase the box takes (castled/src/lock.rs MIN_PASSPHRASE), and the longest. */
export const MIN_PASSPHRASE = 8;
const MAX_PASSPHRASE_BYTES = 256;

/** One upload through castle.dogs.red is one request, and Cloudflare takes 100 MB in one; sealing adds a little. */
export const DOOR_LIMIT = 90 * 1024 * 1024;

/** A file is shown from memory, so only up to this size; text up to much less. */
const SHOW_LIMIT = 300 * 1024 * 1024;
const TEXT_LIMIT = 2 * 1024 * 1024;

/** What is wrong with a new passphrase typed twice, in words, or ''. */
export function passphraseProblem(pass, again) {
  if ([...pass].length < MIN_PASSPHRASE) return `Use at least ${MIN_PASSPHRASE} characters.`;
  if (new TextEncoder().encode(pass).length > MAX_PASSPHRASE_BYTES) return 'That is too long.';
  if (pass !== again) return 'The two do not match.';
  return '';
}

export const joinPath = (...parts) => parts.filter(Boolean).join('/');

/** `name`, or "name (2).ext" and on when it is taken: Locked never writes over a file. */
export function freeName(name, taken) {
  if (!taken.has(name)) return name;
  const dot = name.lastIndexOf('.');
  const [stem, end] = dot > 0 ? [name.slice(0, dot), name.slice(dot)] : [name, ''];
  let n = 2;
  while (taken.has(`${stem} (${n})${end}`)) n += 1;
  return `${stem} (${n})${end}`;
}

/** How Castle can show a file in place: 'image', 'video', 'audio', 'text', or '' when it can only be saved. */
export function viewerOf({ mime = '', size = 0 }) {
  const type = mime.split(';')[0].trim().toLowerCase();
  if (size > SHOW_LIMIT) return '';
  const media = /^(image|video|audio)\//.exec(type);
  if (media && !type.includes('xml')) return media[1];
  if ((type.startsWith('text/') || type === 'application/json') && size <= TEXT_LIMIT) return 'text';
  return '';
}
