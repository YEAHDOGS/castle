// The small part of Markdown a castle's base page may use, turned into HTML on the server:
// headings, paragraphs, bold, italic, lists and https links. Written here, with no package.
//
// The rule that keeps it safe: nothing from the source reaches the page except through
// escapeHtml. Tags come only from this file, a link's address only from safeLink. There is no
// raw HTML, no image, no script and no way to write an attribute.
//
// It runs on every view of a castle's page, inside a Pages Function's few milliseconds, so it
// stays linear in the length of the text: every search remembers where it already failed, and
// no regular expression here can backtrack.

import { escapeHtml } from './util.js';

const LINK_REL = 'noopener noreferrer nofollow';
const MAX_DEPTH = 4;
const MAX_LINES = 2000;
const MAX_LINK_CHARS = 2000;
const ESCAPABLE = '\\*_[]()#-.';
const TRAILING = '.,;:!?*_';
/**
 * What is taken out of a page's text before anything else: control characters but tab and
 * line feed, and the invisible ones (zero-width space, direction marks and overrides, line and
 * paragraph separators, byte-order mark). Joiners stay, so emoji keep their shape.
 */
export const BODY_INVISIBLE = /[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u200b\u200e\u200f\u2027-\u202e\u2060-\u2069\ufeff]/g;

/** A link's address when it is a plain https address on a real host name, else ''. */
export function safeLink(raw) {
  if (typeof raw !== 'string' || raw.length > MAX_LINK_CHARS || !/^https:\/\//i.test(raw)) return '';
  if (/[\s\u0000-\u001f\u007f-\u009f<>"'`\\]/.test(raw)) return '';
  let url;
  try {
    url = new URL(raw);
  } catch {
    return '';
  }
  if (url.protocol !== 'https:' || url.username || url.password || !url.hostname.includes('.')) return '';
  return url.href;
}

const link = (href, labelHtml) => `<a href="${escapeHtml(href)}" rel="${LINK_REL}">${labelHtml}</a>`;
const isSpace = (ch) => ch === ' ' || ch === '\t' || ch === '\n';
const isWord = (ch) => !!ch && /[A-Za-z0-9]/.test(ch);

/**
 * Finds the next `ch` at or after a position. Asked with positions that only grow, it scans
 * each part of the text at most once.
 */
function finder(text, ch) {
  let at = -2;
  return (from) => {
    if (at === -1 || at >= from) return at;
    at = text.indexOf(ch, from);
    return at;
  };
}

/** Where the closing `mark` of bold or italic text is, or -1. */
function closing(text, from, mark) {
  for (let i = from + 1; i < text.length; i++) {
    if (text[i] === '\\') {
      i++;
      continue;
    }
    if (!text.startsWith(mark, i)) continue;
    // A single star never closes on half of a double one.
    if (mark.length === 1 && (text[i + 1] === mark || text[i - 1] === mark)) {
      if (text[i + 1] === mark) i++;
      continue;
    }
    if (isSpace(text[i - 1])) continue;
    if (mark[0] === '_' && isWord(text[i + mark.length])) continue;
    return i;
  }
  return -1;
}

/** One line of text with bold, italic and links, as HTML. */
function inline(text, depth = 0, links = true) {
  let out = '';
  let plain = '';
  const flush = () => {
    out += escapeHtml(plain);
    plain = '';
  };
  const nextBracket = finder(text, ']');
  const nextParen = finder(text, ')');
  // A mark that found no closer from some place finds none from any later place either.
  const failedFrom = new Map();
  let i = 0;
  while (i < text.length) {
    const ch = text[i];
    if (ch === '\\' && ESCAPABLE.includes(text[i + 1] || '\n')) {
      plain += text[i + 1];
      i += 2;
      continue;
    }
    if (ch === '[' && links) {
      const close = nextBracket(i + 1);
      const end = close > i && text[close + 1] === '(' ? nextParen(close + 2) : -1;
      if (end > 0 && end - close <= MAX_LINK_CHARS + 2) {
        const href = safeLink(text.slice(close + 2, end).trim());
        const label = text.slice(i + 1, close);
        if (href && label.trim()) {
          flush();
          out += link(href, inline(label, depth + 1, false));
          i = end + 1;
          continue;
        }
      }
    }
    if ((ch === '*' || ch === '_') && depth < MAX_DEPTH) {
      const mark = text[i + 1] === ch ? ch + ch : ch;
      const after = text[i + mark.length];
      const before = i > 0 ? text[i - 1] : ' ';
      if (after && !isSpace(after) && after !== ch && (ch === '*' || !isWord(before)) && !(failedFrom.get(mark) <= i)) {
        const close = closing(text, i + mark.length, mark);
        if (close > 0) {
          const tag = mark.length === 2 ? 'strong' : 'em';
          flush();
          out += `<${tag}>${inline(text.slice(i + mark.length, close), depth + 1, links)}</${tag}>`;
          i = close + mark.length;
          continue;
        }
        failedFrom.set(mark, i);
      }
    }
    if (ch === 'h' && links && text.startsWith('https://', i)) {
      let stop = i + 8;
      const limit = Math.min(text.length, i + MAX_LINK_CHARS);
      while (stop < limit && !/[\s<>"'`\\()[\]]/.test(text[stop])) stop++;
      while (stop > i + 8 && TRAILING.includes(text[stop - 1])) stop--;
      const raw = text.slice(i, stop);
      const href = safeLink(raw);
      if (href) {
        flush();
        out += link(href, escapeHtml(raw));
        i = stop;
        continue;
      }
    }
    plain += ch;
    i++;
  }
  flush();
  return out;
}

/** "# Words #" -> { level: 1, text: 'Words' }, or null. No backtracking. */
function headingOf(text) {
  let level = 0;
  while (level < text.length && text[level] === '#') level++;
  if (level < 1 || level > 3 || !isSpace(text[level])) return null;
  let end = text.length;
  while (end > level && text[end - 1] === '#') end--;
  // Closing hashes count only after a space ("# C#" keeps its hash).
  if (end < text.length && !isSpace(text[end - 1])) end = text.length;
  const words = text.slice(level, end).trim();
  return words ? { level, text: words } : null;
}

/**
 * Markdown subset to HTML.
 *   # Heading, ## Heading, ### Heading     (h2, h3, h4: the page's own title is the h1)
 *   **bold**, *italic*, _italic_
 *   - item / * item / 1. item
 *   [words](https://example.com) and bare https:// addresses
 *   a blank line starts a new paragraph; a line break stays a line break
 */
export function renderMarkdown(source) {
  const lines = String(source ?? '')
    .replace(/\r\n?/g, '\n')
    .replace(BODY_INVISIBLE, '')
    .split('\n')
    .slice(0, MAX_LINES);
  const out = [];
  let paragraph = [];
  let list = null;
  const endParagraph = () => {
    if (paragraph.length) out.push(`<p>${paragraph.map((line) => inline(line)).join('<br>')}</p>`);
    paragraph = [];
  };
  const endList = () => {
    if (list) out.push(`<${list.tag}>${list.items.map((item) => `<li>${inline(item)}</li>`).join('')}</${list.tag}>`);
    list = null;
  };
  const item = (tag, text) => {
    endParagraph();
    if (list && list.tag !== tag) endList();
    list = list || { tag, items: [] };
    list.items.push(text);
  };
  for (const raw of lines) {
    const text = raw.replace(/\t/g, ' ').trim();
    if (!text) {
      endParagraph();
      endList();
      continue;
    }
    const heading = headingOf(text);
    if (heading) {
      endParagraph();
      endList();
      const level = heading.level + 1;
      out.push(`<h${level}>${inline(heading.text)}</h${level}>`);
      continue;
    }
    const bullet = /^[-*•] +(\S.*)$/.exec(text);
    if (bullet) {
      item('ul', bullet[1]);
      continue;
    }
    const numbered = /^\d{1,3}[.)] +(\S.*)$/.exec(text);
    if (numbered) {
      item('ol', numbered[1]);
      continue;
    }
    endList();
    paragraph.push(text);
  }
  endParagraph();
  endList();
  return out.join('\n');
}
