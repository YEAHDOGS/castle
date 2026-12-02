// Wallet helpers the app needs without the box: card number checks, money words, dates,
// a password generator and a clipboard that forgets.
//
// Nothing here keeps a secret. A revealed value lives in a component's state until it is
// hidden again (30 seconds, or leaving the view); copyAndClear empties the clipboard after
// 30 seconds where the device lets the page do that.

export const HIDE_AFTER_MS = 30_000;
export const CLEAR_CLIPBOARD_MS = 30_000;
const DAY = 24 * 60 * 60 * 1000;

/** The digits of a card number, nothing else. */
export const digitsOf = (text) => String(text || '').replace(/\D/g, '');

/** The Luhn test card numbers carry: catches one wrong digit and most swapped pairs. */
export function luhn(number) {
  const digits = digitsOf(number);
  if (digits.length < 12 || digits.length > 19) return false;
  let sum = 0;
  for (let i = 0; i < digits.length; i++) {
    let d = digits.charCodeAt(digits.length - 1 - i) - 48;
    if (i % 2 === 1) {
      d *= 2;
      if (d > 9) d -= 9;
    }
    sum += d;
  }
  return sum % 10 === 0;
}

/** "4111111111111111" -> "4111 1111 1111 1111". */
export function groupsOfFour(number) {
  return digitsOf(number).replace(/(\d{4})(?=\d)/g, '$1 ');
}

/** The card network a number belongs to, from its first digits, or ''. */
export function guessNetwork(number) {
  const d = digitsOf(number);
  if (!d) return '';
  const first = (n) => Number(d.slice(0, n));
  if (d.startsWith('4')) return 'visa';
  if (/^3[47]/.test(d)) return 'amex';
  if ((first(2) >= 51 && first(2) <= 55) || (d.length >= 4 && first(4) >= 2221 && first(4) <= 2720)) return 'mastercard';
  if (/^(6011|65|64[4-9])/.test(d)) return 'discover';
  if (/^3(0[0-5]|[689])/.test(d)) return 'diners';
  if (d.length >= 4 && first(4) >= 3528 && first(4) <= 3589) return 'jcb';
  if (d.startsWith('62')) return 'unionpay';
  return '';
}

export const NETWORKS = { visa: 'Visa', mastercard: 'Mastercard', amex: 'Amex', discover: 'Discover', diners: 'Diners Club', jcb: 'JCB', unionpay: 'UnionPay', '': 'Card' };

/** "07/29" or "7/2029" -> "07/29", or '' when it is not a month and year. */
export function cleanExpiry(text) {
  const m = String(text || '').trim().match(/^(\d{1,2})\s*\/\s*(\d{2}|\d{4})$/);
  if (!m) return '';
  const month = Number(m[1]);
  if (month < 1 || month > 12) return '';
  return `${String(month).padStart(2, '0')}/${m[2].slice(-2)}`;
}

/** Days until the end of a card's expiry month (negative once it has passed). */
export function expiryDays(expiry, now = Date.now()) {
  const clean = cleanExpiry(expiry);
  if (!clean) return null;
  const [mm, yy] = clean.split('/').map(Number);
  const end = new Date(2000 + yy, mm, 1).getTime(); // the first of the month after
  return Math.ceil((end - now) / DAY);
}

// ---------------------------------------------------------------- money

const usd = new Intl.NumberFormat('en-US', { style: 'currency', currency: 'USD' });
const usdWhole = new Intl.NumberFormat('en-US', { style: 'currency', currency: 'USD', maximumFractionDigits: 0 });

/** Cents -> "$1,234.56". `whole` drops the cents (for big totals). */
export function money(cents, { whole = false, sign = false } = {}) {
  if (cents == null || Number.isNaN(cents)) return '—';
  const text = (whole ? usdWhole : usd).format(Math.abs(cents) / 100);
  if (cents < 0) return `−${text}`;
  return sign && cents > 0 ? `+${text}` : text;
}

/** "1,234.56", "-12", "(40.00)", "$5" -> cents, or null when it is not an amount. */
export function parseMoney(text) {
  let t = String(text ?? '').trim().replace(/[$,\s]/g, '');
  if (!t) return null;
  let negative = false;
  if (/^\(.*\)$/.test(t)) {
    negative = true;
    t = t.slice(1, -1);
  }
  if (t.startsWith('-') || t.startsWith('−')) {
    negative = !negative;
    t = t.slice(1);
  }
  if (!/^\d+(\.\d{1,2})?$|^\.\d{1,2}$/.test(t)) return null;
  const cents = Math.round(Number(t) * 100);
  return negative ? -cents : cents;
}

/** Cents -> "12.34" for an input box. */
export const centsToInput = (cents) => (cents == null ? '' : (cents / 100).toFixed(2));

// ---------------------------------------------------------------- dates

/** Today as YYYY-MM-DD, in this device's time. */
export function today(now = new Date()) {
  return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, '0')}-${String(now.getDate()).padStart(2, '0')}`;
}

/** YYYY-MM-DD -> a Date at local midnight. */
export function dateOf(ymd) {
  const [y, m, d] = String(ymd).split('-').map(Number);
  return new Date(y, (m || 1) - 1, d || 1);
}

/** Whole days from today to `ymd` (negative when past). */
export function daysUntil(ymd, now = new Date()) {
  if (!ymd) return null;
  const start = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  return Math.round((dateOf(ymd).getTime() - start) / DAY);
}

/** "2026-12-01" -> "Dec 1, 2026"; with short, "Dec 1". */
export function showDate(ymd, short = false) {
  if (!ymd) return '';
  return dateOf(ymd).toLocaleDateString(undefined, short ? { month: 'short', day: 'numeric' } : { dateStyle: 'medium' });
}

/** "2026-11" -> "November 2026"; with short, "Nov". */
export function showMonth(ym, short = false) {
  if (!ym) return '';
  const [y, m] = ym.split('-').map(Number);
  return new Date(y, m - 1, 1).toLocaleDateString(undefined, short ? { month: 'short' } : { month: 'long', year: 'numeric' });
}

/** "in 3 days", "today", "2 days ago". */
export function inDays(days) {
  if (days == null) return '';
  if (days === 0) return 'today';
  if (days === 1) return 'tomorrow';
  if (days === -1) return 'yesterday';
  return days > 0 ? `in ${days} days` : `${-days} days ago`;
}

// ---------------------------------------------------------------- passwords

export const CHARSETS = {
  lower: 'abcdefghijkmnopqrstuvwxyz',
  upper: 'ABCDEFGHJKLMNPQRSTUVWXYZ',
  digits: '23456789',
  symbols: '!#$%&*+-=?@^_~',
};

/** A random whole number below `max`, from the browser's secure random, with no lean to any value. */
export function randomBelow(max, random = (a) => crypto.getRandomValues(a)) {
  if (!Number.isInteger(max) || max < 1 || max > 2 ** 32) throw new Error('bad range');
  // Values at or above the largest multiple of max are drawn again, so every result is as likely.
  const limit = Math.floor(2 ** 32 / max) * max;
  const buf = new Uint32Array(1);
  for (;;) {
    random(buf);
    if (buf[0] < limit) return buf[0] % max;
  }
}

/**
 * A password of `length` characters from the chosen sets, with at least one from each.
 * Look-alike characters (l, 1, O, 0, I, o) are left out so it can be typed from the screen.
 */
export function generatePassword({ length = 20, lower = true, upper = true, digits = true, symbols = true } = {}, random) {
  const sets = Object.entries({ lower, upper, digits, symbols }).filter(([, on]) => on).map(([name]) => CHARSETS[name]);
  if (!sets.length) sets.push(CHARSETS.lower);
  const size = Math.max(sets.length, Math.min(128, Math.round(length)));
  const all = sets.join('');
  const out = sets.map((set) => set[randomBelow(set.length, random)]);
  while (out.length < size) out.push(all[randomBelow(all.length, random)]);
  // Shuffle (Fisher-Yates) so the one-of-each characters are not always first.
  for (let i = out.length - 1; i > 0; i--) {
    const j = randomBelow(i + 1, random);
    [out[i], out[j]] = [out[j], out[i]];
  }
  return out.join('');
}

// ---------------------------------------------------------------- clipboard

/**
 * Copies `text`, then empties the clipboard after 30 seconds if it still holds it. Where the
 * page may not read the clipboard, it is emptied anyway. Resolves to 'cleared' (it will be
 * emptied), or throws when copying is not allowed at all.
 */
export async function copyAndClear(text, after = CLEAR_CLIPBOARD_MS) {
  if (!navigator.clipboard?.writeText) throw new Error('This device does not let Castle copy');
  await navigator.clipboard.writeText(text);
  setTimeout(async () => {
    try {
      let still = true;
      try {
        if (navigator.clipboard.readText) still = (await navigator.clipboard.readText()) === text;
      } catch {
        still = true; // reading is not allowed: empty it anyway
      }
      if (still) await navigator.clipboard.writeText('');
    } catch {
      /* the page lost focus or the device refused: nothing more can be done from here */
    }
  }, after);
  return 'cleared';
}

// ---------------------------------------------------------------------------------------
// Places: who was paid, the way the box tells one payee from another
// ---------------------------------------------------------------------------------------

/** Words a bank puts around a payee's name that say nothing about who it is (as money.rs NOISE). */
const NOISE = new Set(['pos', 'purchase', 'debit', 'card', 'ach', 'recurring', 'sq', 'tst', 'www', 'com', 'inc', 'llc', 'ltd', 'co', 'the', 'online', 'checkcard']);

/** Lowercase letters, digits and &, everything else one space (as money.rs `normalize`). */
function normalize(text) {
  let out = '';
  for (const c of String(text || '').toLowerCase()) {
    if (/[\p{L}\p{N}&]/u.test(c)) out += c;
    else if (!out.endsWith(' ')) out += ' ';
  }
  return out.trim();
}

/**
 * Who was paid, as a key that stays the same from one charge to the next: the box's
 * money.rs `payee_key`, so a place here is what "everything from this payee" moves.
 * "SQ *CORNER CAFE 0042" and "Corner Cafe" are both "corner cafe".
 */
export function payeeKey(description) {
  const n = normalize(description);
  const all = n.split(' ').filter(Boolean);
  const words = all.filter((w) => !/[0-9]/.test(w) && !NOISE.has(w) && w.length > 1).slice(0, 3);
  return (words.length ? words : all.slice(0, 3)).join(' ');
}

const titled = (key) => key.replace(/(^|\s)(\p{L})/gu, (_, space, letter) => space + letter.toUpperCase());

/**
 * Where the money went: money out grouped by payee, the most spent first, with how many
 * times. Transfers between your own accounts and income are left out.
 * Answers [{ key, name, spent (cents, positive), visits }].
 */
export function topPlaces(txns, { limit = 8, skip = ['Transfers', 'Income'] } = {}) {
  const places = new Map();
  for (const t of txns || []) {
    if (!(t.amount < 0) || skip.includes(t.category)) continue;
    const key = payeeKey(t.description);
    if (!key) continue;
    const place = places.get(key) || { key, name: titled(key), spent: 0, visits: 0 };
    place.spent -= t.amount;
    place.visits += 1;
    places.set(key, place);
  }
  return [...places.values()].sort((a, b) => b.spent - a.spent || b.visits - a.visits || a.name.localeCompare(b.name)).slice(0, limit);
}
