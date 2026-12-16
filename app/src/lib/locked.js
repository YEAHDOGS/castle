// The small rules of Storage > Locked (components/LockedView.svelte), apart from the page.

/** The shortest passphrase the box takes (castled/src/lock.rs MIN_PASSPHRASE), and the longest. */
export const MIN_PASSPHRASE = 8;
const MAX_PASSPHRASE_BYTES = 256;

/** One upload through castle.dogs.red is one request, and Cloudflare takes 100 MB in one; sealing adds a little. */
export const DOOR_LIMIT = 90 * 1024 * 1024;

/** A file is shown from memory, so only up to this size; text up to much less. */
const SHOW_LIMIT = 300 * 1024 * 1024;
const TEXT_LIMIT = 2 * 1024 * 1024;

/** The PINs the box takes (lock.rs PIN). */
export const PIN_DIGITS = { min: 4, max: 8 };
export const isPin = (text) => /^[0-9]{4,8}$/.test(text);

/** Only the digits of what was typed or pasted in a PIN field, and no more than a PIN has. */
export const pinOnly = (text) => String(text ?? '').replace(/[^0-9]/g, '').slice(0, PIN_DIGITS.max);

/** What is wrong with a new PIN typed twice, in words, or ''. */
export function pinProblem(pin, again) {
  if (!isPin(pin)) return `A PIN is ${PIN_DIGITS.min} to ${PIN_DIGITS.max} digits.`;
  if (pin !== again) return 'The two do not match.';
  return '';
}

/** What is wrong with a new passphrase typed twice, in words, or ''. */
export function passphraseProblem(pass, again) {
  if ([...pass].length < MIN_PASSPHRASE) return `Use at least ${MIN_PASSPHRASE} characters.`;
  if (new TextEncoder().encode(pass).length > MAX_PASSPHRASE_BYTES) return 'That is too long.';
  if (pass !== again) return 'The two do not match.';
  return '';
}

const count = (n, word) => `${n} ${word}${n === 1 ? '' : 's'}`;

/** How far a move into Locked is, in percent: by bytes, or by files when they are all empty. */
export function movedPercent({ bytes = 0, bytesDone = 0, files = 0, filesDone = 0 } = {}) {
  const part = bytes ? bytesDone / bytes : files ? filesDone / files : 0;
  return Math.min(100, Math.max(0, Math.floor(part * 100)));
}

/** How a finished or stopped move into Locked went, in words. */
export function movedWords({ filesDone = 0, leftCount = 0, stopped = '' } = {}) {
  const went = `${count(filesDone, 'file')} moved into Locked. ${filesDone === 1 ? 'The original is' : 'The originals are'} wiped and gone.`;
  const said = filesDone ? [went] : [];
  if (leftCount) said.push(`${count(leftCount, 'thing')} stayed where ${leftCount === 1 ? 'it was' : 'they were'}:`);
  if (stopped) said.push(stopped.charAt(0).toUpperCase() + stopped.slice(1) + (/[.!?]$/.test(stopped) ? '' : '.'));
  return said.join(' ') || 'There was nothing left to move.';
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
