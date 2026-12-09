// A castle's base page: what c.dogs.red/<castle> shows to someone who is not let in yet.
// The Owner writes it in the Castle app; the box checks it and sends it here (PUT box/page),
// and it is checked again on the way in. Nothing in it is trusted when it is shown: text is
// escaped, the body goes through markdown.js, the accent is six hex digits or nothing, and the
// picture is a WebP, JPEG or PNG whose first bytes say so.

import { cleanText, fromB64url, now } from './util.js';
import { BODY_INVISIBLE } from './markdown.js';

export const PAGE_LIMITS = { title: 80, tagline: 160, body: 8000, coverBytes: 300 * 1024 };
export const PAGE_THEMES = ['auto', 'light', 'dark'];
/** The page of a castle that never set one: its name, "A private castle", Sign in. */
export const PAGE_DEFAULT = Object.freeze({ title: '', tagline: '', body: '', accent: '', theme: 'auto', cover: '', showSignIn: true, showAskToJoin: false, published: false });

const COVER = /^data:(image\/(?:webp|jpeg|png));base64,([A-Za-z0-9+/]+={0,2})$/;
const count = (text) => [...text].length;

/** What kind of picture these bytes are, by how they start, or ''. */
function pictureKind(bytes) {
  const starts = (...sig) => sig.every((b, i) => bytes[i] === b);
  if (bytes.length > 12 && starts(0x52, 0x49, 0x46, 0x46) && bytes[8] === 0x57 && bytes[9] === 0x45 && bytes[10] === 0x42 && bytes[11] === 0x50) return 'image/webp';
  if (starts(0xff, 0xd8, 0xff)) return 'image/jpeg';
  if (starts(0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a)) return 'image/png';
  return '';
}

/**
 * Checks a page the box sent. Unknown fields are ignored; a known field that is the wrong
 * kind or too long refuses the whole page, naming the field.
 * @returns {{page: object, cover: {type: string, data: string} | null} | {error: string}}
 */
export function checkPage(input) {
  if (!input || typeof input !== 'object' || Array.isArray(input)) return { error: 'the page must be an object' };
  const page = { ...PAGE_DEFAULT };
  for (const field of ['title', 'tagline']) {
    if (input[field] == null) continue;
    if (typeof input[field] !== 'string') return { error: `${field} must be text` };
    const text = cleanText(input[field], Infinity);
    if (count(text) > PAGE_LIMITS[field]) return { error: `${field} is longer than ${PAGE_LIMITS[field]} characters` };
    page[field] = text;
  }
  if (input.body != null) {
    if (typeof input.body !== 'string') return { error: 'body must be text' };
    const body = input.body.replace(/\r\n?/g, '\n').replace(BODY_INVISIBLE, '').trim();
    if (count(body) > PAGE_LIMITS.body) return { error: `body is longer than ${PAGE_LIMITS.body} characters` };
    page.body = body;
  }
  if (input.accent != null && input.accent !== '') {
    if (typeof input.accent !== 'string' || !/^#[0-9a-f]{6}$/i.test(input.accent)) return { error: 'accent must be a colour like #c4613f' };
    page.accent = input.accent.toLowerCase();
  }
  if (input.theme != null) {
    if (!PAGE_THEMES.includes(input.theme)) return { error: 'theme must be auto, light or dark' };
    page.theme = input.theme;
  }
  for (const field of ['showSignIn', 'showAskToJoin', 'published']) {
    if (input[field] == null) continue;
    if (typeof input[field] !== 'boolean') return { error: `${field} must be true or false` };
    page[field] = input[field];
  }
  let cover = null;
  if (input.cover != null && input.cover !== '') {
    const parts = typeof input.cover === 'string' && input.cover.length <= PAGE_LIMITS.coverBytes * 1.4 + 64 ? COVER.exec(input.cover) : null;
    if (!parts) return { error: 'cover must be a WebP, JPEG or PNG picture as a data: address, at most 300 KB' };
    const bytes = fromB64url(parts[2].replace(/=+$/, '').replace(/\+/g, '-').replace(/\//g, '_'));
    if (!bytes || bytes.length > PAGE_LIMITS.coverBytes) return { error: 'cover is larger than 300 KB' };
    if (pictureKind(bytes) !== parts[1]) return { error: 'cover is not the kind of picture it says it is' };
    cover = { type: parts[1], data: parts[2] };
  }
  delete page.cover;
  return { page, cover };
}

/**
 * The castle's page as it is shown: every field present, `cover` true or false (the picture
 * itself is read only by coverOf), and `updated` to tell one version of the picture from the next.
 */
export async function readPage(db, castle) {
  const row = await db.prepare('SELECT doc, cover IS NOT NULL AS has_cover, updated FROM pages WHERE castle = ?').bind(castle).first();
  if (!row) return { ...PAGE_DEFAULT, cover: false, updated: 0 };
  let doc = {};
  try {
    doc = JSON.parse(row.doc) || {};
  } catch {
    /* an unreadable page is the default page */
  }
  return { ...PAGE_DEFAULT, ...doc, cover: !!row.has_cover, updated: row.updated };
}

/** The page as the box sent it, picture and all, for the Owner's editor. */
export async function readPageForBox(db, castle) {
  const row = await db.prepare('SELECT doc, cover, cover_type, updated FROM pages WHERE castle = ?').bind(castle).first();
  if (!row) return { ...PAGE_DEFAULT, updated: 0 };
  let doc = {};
  try {
    doc = JSON.parse(row.doc) || {};
  } catch {
    /* as above */
  }
  return { ...PAGE_DEFAULT, ...doc, cover: row.cover ? `data:${row.cover_type};base64,${row.cover}` : '', updated: row.updated };
}

/** Saves a checked page (the whole of it: a field left out goes back to its default). */
export async function savePage(db, castle, { page, cover }) {
  const at = now();
  await db
    .prepare('INSERT INTO pages (castle, doc, cover, cover_type, updated) VALUES (?, ?, ?, ?, ?) ON CONFLICT(castle) DO UPDATE SET doc = excluded.doc, cover = excluded.cover, cover_type = excluded.cover_type, updated = excluded.updated')
    .bind(castle, JSON.stringify(page), cover?.data ?? null, cover?.type ?? null, at)
    .run();
  return at;
}

/** A published page's picture: { type, bytes } or null. */
export async function coverOf(db, castle) {
  const row = await db.prepare('SELECT doc, cover, cover_type, updated FROM pages WHERE castle = ? AND cover IS NOT NULL').bind(castle).first();
  if (!row) return null;
  try {
    if (JSON.parse(row.doc)?.published !== true) return null;
  } catch {
    return null;
  }
  const bytes = fromB64url(row.cover.replace(/=+$/, '').replace(/\+/g, '-').replace(/\//g, '_'));
  return bytes ? { type: row.cover_type, bytes, updated: row.updated } : null;
}

/** Black or white, whichever reads better on this colour (for the words on an accent button). */
export function inkOn(hexColour) {
  const [r, g, b] = [1, 3, 5].map((at) => parseInt(hexColour.slice(at, at + 2), 16) / 255).map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  const light = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  return light > 0.4 ? '#141413' : '#ffffff';
}
