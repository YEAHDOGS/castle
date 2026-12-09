// The castle's own page at castle.dogs.red/<castle>: what the Owner writes in the app, and the
// preview the editor shows while they write. The box checks it again and castle.dogs.red renders
// it with its own renderer, everything escaped (accounts contract, "The castle's base page").
//
//   { title: '…80', tagline: '…160', body: 'markdown subset, …8000', accent: '#rrggbb',
//     theme: 'auto' | 'light' | 'dark', cover: 'data:image/webp;base64,… (at most 300 KB)',
//     showSignIn: true, showAskToJoin: false, published: true }
//
// The markdown is a small subset, read here by hand: headings, paragraphs, **bold**,
// *italic*, lists, and [links](https://…) to https addresses only. Raw HTML shows as text.
// No images but the cover, no scripts, nothing fetched from elsewhere.

export { CASTLE_NAME_MIN, CASTLE_NAME_MAX, RESERVED_CASTLE_NAMES, formatCastleName, castleNameProblem, isValidCastleName } from './cloud.js';

export const PAGE_LIMITS = Object.freeze({ title: 80, tagline: 160, body: 8000, cover: 300 * 1024 });
export const PAGE_THEMES = ['auto', 'light', 'dark'];
export const DEFAULT_ACCENT = '#ff6a00';
const ACCENT = /^#[0-9a-f]{6}$/i;
const COVER = /^data:image\/webp;base64,[A-Za-z0-9+/]+={0,2}$/;
/** Cover images are made this wide at most before they are sent (PagePanel.svelte). */
export const COVER_WIDTH = 1600;

/** A page that was never set: not published, so castle.dogs.red shows the minimal one. */
export const blankPage = () => ({ title: '', tagline: '', body: '', accent: DEFAULT_ACCENT, theme: 'auto', cover: '', showSignIn: true, showAskToJoin: false, published: false });

const text = (value, max) =>
  String(value ?? '')
    .replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g, '')
    .slice(0, max);

/**
 * A page as the box sent it (or as the editor holds it), made whole and within its limits:
 * every field present, nothing unknown. What does not fit its rule falls back to the default.
 */
export function cleanPage(raw) {
  const page = blankPage();
  if (!raw || typeof raw !== 'object') return page;
  page.title = text(raw.title, PAGE_LIMITS.title).replace(/\s+/g, ' ');
  page.tagline = text(raw.tagline, PAGE_LIMITS.tagline).replace(/\s+/g, ' ');
  page.body = text(raw.body, PAGE_LIMITS.body).replace(/\r\n?/g, '\n');
  page.accent = ACCENT.test(raw.accent || '') ? raw.accent.toLowerCase() : DEFAULT_ACCENT;
  page.theme = PAGE_THEMES.includes(raw.theme) ? raw.theme : 'auto';
  page.cover = typeof raw.cover === 'string' && raw.cover.length <= PAGE_LIMITS.cover && COVER.test(raw.cover) ? raw.cover : '';
  page.showSignIn = raw.showSignIn !== false;
  page.showAskToJoin = raw.showAskToJoin === true;
  page.published = raw.published === true;
  return page;
}

/** What is wrong with a page before it is saved, in words: [] when nothing is. */
export function pageProblems(page) {
  const problems = [];
  if (String(page.title || '').length > PAGE_LIMITS.title) problems.push(`The title is longer than ${PAGE_LIMITS.title} characters.`);
  if (String(page.tagline || '').length > PAGE_LIMITS.tagline) problems.push(`The tagline is longer than ${PAGE_LIMITS.tagline} characters.`);
  if (String(page.body || '').length > PAGE_LIMITS.body) problems.push(`The page text is longer than ${PAGE_LIMITS.body} characters.`);
  if (page.accent && !ACCENT.test(page.accent)) problems.push('The colour must be like #ff6a00.');
  if (page.cover && page.cover.length > PAGE_LIMITS.cover) problems.push('The cover picture is larger than 300 KB. Pick a smaller one.');
  if (page.cover && !COVER.test(page.cover)) problems.push('The cover picture must be a WebP image.');
  return problems;
}

/** Black or white, whichever reads better on the accent colour (a button's text). */
export function accentInk(accent) {
  const hex = ACCENT.test(accent || '') ? accent.slice(1) : DEFAULT_ACCENT.slice(1);
  const [r, g, b] = [0, 2, 4].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  const light = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  return light > 0.179 ? '#000' : '#fff';
}

// ---- the markdown subset, for the preview ----

const esc = (s) => String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;').replace(/'/g, '&#39;');

/** An https address, kept only when it parses as one; '' otherwise. */
export function safeLink(href) {
  try {
    const url = new URL(href);
    return url.protocol === 'https:' && !url.username && !url.password ? url.href : '';
  } catch {
    return '';
  }
}

/** Inline text: links first (their label read the same way), then bold, then italic. */
export function inlineText(raw) {
  const held = [];
  const hold = (html) => `\u0000${held.push(html) - 1}\u0000`;
  let s = String(raw).replace(/\u0000/g, '');
  s = s.replace(/\[([^\]\n]{1,200})\]\(([^()\s]{1,500})\)/g, (all, label, href) => {
    const url = safeLink(href);
    return url ? hold(`<a href="${esc(url)}" rel="noopener noreferrer nofollow" target="_blank">${emphasis(esc(label))}</a>`) : all;
  });
  s = emphasis(esc(s));
  // Twice: a link's own markup was held inside text that was held.
  return s.replace(/\u0000(\d+)\u0000/g, (_, i) => held[Number(i)]).replace(/\u0000(\d+)\u0000/g, (_, i) => held[Number(i)]);
}

/** **bold** and *italic* or _italic_, on text that is already escaped. Never across lines. */
function emphasis(s) {
  return s
    .replace(/\*\*([^*\n]+?)\*\*/g, '<strong>$1</strong>')
    .replace(/(^|[^*\w])\*([^*\s][^*\n]*?)\*(?!\*)/g, '$1<em>$2</em>')
    .replace(/(^|[^_\w])_([^_\s][^_\n]*?)_(?![_\w])/g, '$1<em>$2</em>');
}

const HEADING = /^(#{1,6})\s+(.+?)\s*#*\s*$/;
const BULLET = /^\s*[-*+]\s+(.*)$/;
const NUMBERED = /^\s*\d{1,3}[.)]\s+(.*)$/;

/**
 * The page's text as HTML: headings (# is the largest under the page's own title), lists,
 * paragraphs. Everything from the text is escaped; only the tags made here are HTML.
 */
export function renderBody(markdown) {
  const lines = String(markdown || '').slice(0, PAGE_LIMITS.body).replace(/\r\n?/g, '\n').split('\n');
  const out = [];
  let para = [];
  let list = null; // { tag, items }
  const flushPara = () => {
    if (para.length) out.push(`<p>${inlineText(para.join(' '))}</p>`);
    para = [];
  };
  const flushList = () => {
    if (list) out.push(`<${list.tag}>${list.items.map((item) => `<li>${inlineText(item)}</li>`).join('')}</${list.tag}>`);
    list = null;
  };
  for (const line of lines) {
    if (!line.trim()) {
      flushPara();
      flushList();
      continue;
    }
    const heading = HEADING.exec(line);
    if (heading) {
      flushPara();
      flushList();
      const level = Math.min(4, heading[1].length + 1);
      out.push(`<h${level}>${inlineText(heading[2])}</h${level}>`);
      continue;
    }
    const bullet = BULLET.exec(line);
    const numbered = bullet ? null : NUMBERED.exec(line);
    if (bullet || numbered) {
      flushPara();
      const tag = bullet ? 'ul' : 'ol';
      if (list && list.tag !== tag) flushList();
      if (!list) list = { tag, items: [] };
      list.items.push((bullet || numbered)[1]);
      continue;
    }
    if (list && /^\s{2,}\S/.test(line)) {
      list.items[list.items.length - 1] += ` ${line.trim()}`; // an item carried onto the next line
      continue;
    }
    flushList();
    para.push(line.trim());
  }
  flushPara();
  flushList();
  return out.join('\n');
}
