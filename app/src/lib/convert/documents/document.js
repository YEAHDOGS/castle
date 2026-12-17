// Documents: any of them read into one small model (model.js), any of them written from it.
// The text formats are here; Word and OpenDocument in office.js, PDF in pdf-*.js.

import { markdown } from '../../markdown.js';
import { parseDocx, parseOdt, parseDoc, generateDocx, generateOdt } from './office.js';
import { generatePdf, canWrite } from './pdf-write.js';
import { parsePdf } from './pdf-read.js';
import { addSpan, pushBlock, plainText, withoutTail } from './model.js';

/**
 * @typedef {import('./model.js').DocSpan} DocSpan
 * @typedef {import('./model.js').DocElement} DocElement
 */

const MIMES = {
  txt: 'text/plain;charset=utf-8',
  md: 'text/markdown;charset=utf-8',
  html: 'text/html;charset=utf-8',
  rtf: 'application/rtf',
  docx: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
  odt: 'application/vnd.oasis.opendocument.text',
  pdf: 'application/pdf',
};
const EXT_ALIASES = { htm: 'html', markdown: 'md' };
const FRONTMATTER = /^---\r?\n[\s\S]*?\r?\n---\r?\n/;

const HTML_BLOCK_TAGS = new Set([
  'address', 'article', 'aside', 'blockquote', 'body', 'dd', 'details', 'div',
  'dl', 'dt', 'fieldset', 'figcaption', 'figure', 'footer', 'form', 'h1', 'h2',
  'h3', 'h4', 'h5', 'h6', 'header', 'hr', 'li', 'main', 'nav', 'ol', 'p',
  'pre', 'section', 'summary', 'table', 'tbody', 'td', 'tfoot', 'th', 'thead',
  'tr', 'ul',
]);
const HTML_SKIP_TAGS = new Set(['script', 'style', 'head', 'template', 'noscript', 'svg', 'canvas', 'iframe', 'object']);
const HTML_BOLD_TAGS = new Set(['b', 'strong']);
const HTML_ITALIC_TAGS = new Set(['i', 'em', 'cite', 'dfn', 'var']);
const HTML_BOLD_WEIGHT = /bold|[6-9]00/;
const HTML_PAGE_STYLE =
  "body{font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif;" +
  'line-height:1.6;max-width:800px;margin:40px auto;padding:0 20px;color:#222}' +
  'h1{font-size:2em;border-bottom:1px solid #ddd;padding-bottom:.3em}p,li{margin:.5em 0}';
const HTML_DEFAULT_TITLE = 'Document';

// RTF: groups whose text is never body text
const RTF_SKIP_DESTINATIONS = new Set([
  'fonttbl', 'colortbl', 'stylesheet', 'info', 'pict', 'header', 'footer',
  'headerl', 'headerr', 'headerf', 'footerl', 'footerr', 'footerf', 'footnote',
  'object', 'listtable', 'listoverridetable', 'rsidtbl', 'generator',
  'themedata', 'colorschememapping', 'latentstyles', 'datastore', 'xmlnstbl',
  'fldinst', 'pntext', 'pntxtb', 'pntxta', 'listtext', 'bkmkstart', 'bkmkend',
  'annotation', 'atnid', 'atnauthor', 'filetbl', 'revtbl', 'userprops',
]);
const RTF_SYMBOLS = {
  emdash: '\u2014', endash: '\u2013', bullet: '\u2022', lquote: '\u2018',
  rquote: '\u2019', ldblquote: '\u201c', rdblquote: '\u201d', tab: '\t',
  line: '\n', emspace: ' ', enspace: ' ', qmspace: ' ',
};
const RTF_TOKEN = /\\([a-zA-Z]+)(-?\d+)? ?|\\'([0-9a-fA-F]{2})|\\([^a-zA-Z'])|([{}])|([^\\{}\r\n]+)|[\r\n]+/g;
const RTF_HEADING_SIZES = [0, 36, 30, 26, 24, 24, 24]; // half-points per level
const RTF_BODY_SIZE = 24;
const UINT16_SPAN = 65536;
const INT16_MAX = 32767;
const ASCII_MAX = 127;

const TABLE_CELL = ' | ';
const CP1252 = new TextDecoder('windows-1252');

// --- reading and writing ---

const BINARY_PARSERS = { docx: parseDocx, odt: parseOdt, doc: parseDoc, pdf: parsePdf };
const TEXT_PARSERS = { txt: parseTxt, md: parseMd, html: parseHtml, rtf: parseRtf };
const WRITERS = { docx: generateDocx, odt: generateOdt, pdf: generatePdf, txt: generateTxt, md: generateMd, html: generateHtml, rtf: generateRtf };

/** A text file's words: by the mark at its start, as UTF-8 when it is that, else as old Windows wrote. */
export function textOf(bytes) {
  if (bytes[0] === 0xff && bytes[1] === 0xfe) return new TextDecoder('utf-16le').decode(bytes);
  if (bytes[0] === 0xfe && bytes[1] === 0xff) return new TextDecoder('utf-16be').decode(bytes);
  try {
    return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  } catch {
    return CP1252.decode(bytes);
  }
}

/**
 * Reads any supported document into the model.
 * @param {Uint8Array} bytes
 * @param {string} ext its ending
 * @returns {DocElement[]}
 */
export function parseDocument(bytes, ext) {
  let fmt = EXT_ALIASES[ext] || ext;
  if (fmt === 'doc') {
    // Plenty of .doc files are RTF or HTML saved under that name.
    const head = CP1252.decode(bytes.subarray(0, 16));
    if (head.startsWith('{\\rtf')) fmt = 'rtf';
    else if (/^\s*</.test(head)) fmt = 'html';
  }
  if (BINARY_PARSERS[fmt]) return BINARY_PARSERS[fmt](bytes);
  return TEXT_PARSERS[fmt](textOf(bytes));
}

/**
 * @param {Blob} blob
 * @param {string} ext its ending
 * @param {string} to the new ending
 * @returns {Promise<Blob>}
 */
export async function convertDocument(blob, ext, to) {
  const elements = parseDocument(new Uint8Array(await blob.arrayBuffer()), ext);
  if (!elements.length) throw new Error('There are no words in that document to carry over.');
  if (to === 'pdf' && !elements.every((el) => canWrite(plainText(el)))) {
    throw new Error('Some letters in that document cannot be put in a PDF here. Choose DOCX or ODT, which keep every letter.');
  }
  return new Blob([await WRITERS[to](elements)], { type: MIMES[to] });
}

// --- Parsers ---

/**
 * Plain text: blank lines separate paragraphs, single newlines are kept.
 * @param {string} text
 * @returns {DocElement[]}
 */
export function parseTxt(text) {
  return text
    .replace(/^\uFEFF/, '')
    .replace(/\r\n?/g, '\n')
    .split(/\n[ \t]*\n/)
    .map((block) => withoutTail(block.split('\n').map((line) => withoutTail(line, ' \t')).join('\n'), '\n').replace(/^\n+/, ''))
    .filter((block) => block.trim())
    .map((block) => ({ type: 'paragraph', spans: [{ text: block }] }));
}

const FENCE = /^\s*(```|~~~)/;
const LINE_BREAK = '\uE000'; // stands for a line break until the page is made

/**
 * A line that ends in two spaces or a backslash ends in a line break. Read by hand: a
 * pattern for it took time by the square of the line's length on a long run of spaces.
 * @param {string} line
 */
function hardBreak(line) {
  if (line.endsWith('\\')) return line.slice(0, -1) + LINE_BREAK;
  let end = line.length;
  while (end > 0 && line[end - 1] === ' ') end--;
  return line.length - end >= 2 ? line.slice(0, end) + LINE_BREAK : line;
}
const PLAIN_LINE = /^\s{0,3}(?![#>|\-*+]|\d+[.)]\s)\S/;

/** The Markdown that lib/markdown.js leaves out, put the way it reads it. */
function plainerMarkdown(text) {
  const out = [];
  let fence = false;
  for (const line of text.split('\n')) {
    if (FENCE.test(line)) fence = !fence;
    const before = out.length ? out[out.length - 1] : '';
    if (fence || FENCE.test(line)) out.push(line.replace('~~~', '```'));
    else if (/^\s{0,3}(=+|-{2,})\s*$/.test(line) && PLAIN_LINE.test(before)) {
      out[out.length - 1] = `${line.trim()[0] === '=' ? '#' : '##'} ${before.replace(LINE_BREAK, '').trim()}`;
    } else if (/^\s{0,3}([-*_])(\s*\1){2,}\s*$/.test(line)) out.push('');
    else {
      out.push(
        hardBreak(
          line
            .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
            .replace(/(^|[^\w`])(__?)(?=[^\s_])([^_`]*[^\s_])\2(?![\w`])/g, (_, lead, mark, words) => lead + mark.replace(/_/g, '*') + words + mark.replace(/_/g, '*')),
        ),
      );
    }
  }
  return out.join('\n');
}

/**
 * Markdown, through Castle's own reader.
 * @param {string} text
 * @returns {DocElement[]}
 */
export function parseMd(text) {
  const body = text.replace(/^\uFEFF/, '').replace(FRONTMATTER, '').replace(/\r\n?/g, '\n');
  return parseHtml(markdown(plainerMarkdown(body)).replace(/\uE000\n?/g, '<br>'));
}

/**
 * HTML: headings, paragraphs, list items, table rows and loose text blocks.
 * @param {string} html
 * @returns {DocElement[]}
 */
export function parseHtml(html) {
  const doc = new DOMParser().parseFromString(html, 'text/html');
  const out = [];
  walkHtmlBlocks(doc.body, out);
  return out;
}

function walkHtmlBlocks(node, out) {
  let loose = [];
  const flush = () => {
    if (loose.length) pushBlock(out, 'paragraph', 0, collectHtmlSpans(loose));
    loose = [];
  };
  for (const child of node.childNodes) {
    if (child.nodeType === Node.TEXT_NODE) {
      loose.push(child);
      continue;
    }
    if (child.nodeType !== Node.ELEMENT_NODE) continue;
    const tag = child.tagName.toLowerCase();
    if (HTML_SKIP_TAGS.has(tag)) continue;
    if (!HTML_BLOCK_TAGS.has(tag)) {
      loose.push(child);
      continue;
    }
    flush();
    htmlBlock(child, tag, out);
  }
  flush();
}

function htmlBlock(el, tag, out) {
  const heading = /^h([1-6])$/.exec(tag);
  if (heading) return pushBlock(out, 'heading', Number(heading[1]), collectHtmlSpans(el.childNodes));
  if (tag === 'hr') return;
  if (tag === 'pre') return pushBlock(out, 'paragraph', 0, [{ text: withoutTail(el.textContent, '\n') }]);
  if (tag === 'tr') {
    const cells = Array.from(el.children).map((c) => c.textContent.replace(/\s+/g, ' ').trim());
    return pushBlock(out, 'paragraph', 0, [{ text: cells.filter(Boolean).join(TABLE_CELL) }]);
  }
  if (tag !== 'li') return walkHtmlBlocks(el, out);
  // A list item's own words, then any list nested inside it
  const inline = [];
  const nested = [];
  for (const c of el.childNodes) {
    const t = c.nodeType === Node.ELEMENT_NODE ? c.tagName.toLowerCase() : '';
    (t === 'ul' || t === 'ol' ? nested : inline).push(c);
  }
  pushBlock(out, 'list-item', 0, collectHtmlSpans(inline));
  nested.forEach((n) => walkHtmlBlocks(n, out));
}

function collectHtmlSpans(nodes) {
  const spans = [];
  const visit = (node, bold, italic) => {
    if (node.nodeType === Node.TEXT_NODE) return addSpan(spans, node.nodeValue.replace(/\s+/g, ' '), bold, italic);
    if (node.nodeType !== Node.ELEMENT_NODE) return;
    const tag = node.tagName.toLowerCase();
    if (HTML_SKIP_TAGS.has(tag)) return;
    if (tag === 'br') return addSpan(spans, '\n', bold, italic);
    const style = node.style || {};
    const b = bold || HTML_BOLD_TAGS.has(tag) || HTML_BOLD_WEIGHT.test(style.fontWeight || '');
    const i = italic || HTML_ITALIC_TAGS.has(tag) || style.fontStyle === 'italic';
    for (const c of node.childNodes) visit(c, b, i);
  };
  for (const n of nodes) visit(n, false, false);
  return spans;
}

/**
 * RTF: body text with bold/italic, \outlinelevel headings and bullet lists.
 * @param {string} rtf
 * @returns {DocElement[]}
 */
export function parseRtf(rtf) {
  const out = [];
  const stack = [];
  let state = { bold: false, italic: false, skip: false, uc: 1 };
  let para = { spans: [], heading: 0, list: false, listFromText: false };
  let letters = CP1252;
  let skipChars = 0; // fallback characters after a \u escape
  const emit = (text) => {
    if (state.skip || !text) return;
    if (skipChars > 0) {
      const dropped = Math.min(skipChars, text.length);
      skipChars -= dropped;
      text = text.slice(dropped);
    }
    addSpan(para.spans, text, state.bold, state.italic);
  };
  const endParagraph = () => {
    const type = para.list || para.listFromText ? 'list-item' : para.heading ? 'heading' : 'paragraph';
    pushBlock(out, type, para.heading, para.spans);
    para = { spans: [], heading: para.heading, list: para.list, listFromText: false };
  };

  RTF_TOKEN.lastIndex = 0;
  let m;
  while ((m = RTF_TOKEN.exec(rtf)) !== null) {
    const [, word, num, hex, symbol, brace, text] = m;
    if (brace === '{') {
      stack.push(state);
      state = { ...state };
      continue;
    }
    if (brace === '}') {
      state = stack.pop() || state;
      continue;
    }
    if (text !== undefined) {
      emit(text);
      continue;
    }
    if (hex !== undefined) {
      if (skipChars > 0) skipChars--;
      else emit(letters.decode(new Uint8Array([parseInt(hex, 16)])));
      continue;
    }
    if (symbol !== undefined) {
      if (symbol === '*') state.skip = true;
      else if (symbol === '~') emit(' ');
      else if (symbol === '_') emit('-');
      else if (symbol === '\\' || symbol === '{' || symbol === '}') emit(symbol);
      else if (symbol === '\n' || symbol === '\r') endParagraph();
      continue;
    }
    if (word === undefined) continue;
    if (RTF_SKIP_DESTINATIONS.has(word)) {
      if (word === 'pntext' || word === 'listtext') para.listFromText = true;
      state.skip = true;
      continue;
    }
    const n = num === undefined ? null : Number(num);
    if (word === 'par' || word === 'sect' || word === 'page') endParagraph();
    else if (word === 'pard') Object.assign(para, { heading: 0, list: false });
    else if (word === 'outlinelevel') para.heading = (n || 0) + 1;
    else if (word === 'ansicpg' && n >= 1250 && n <= 1258) letters = new TextDecoder(`windows-${n}`);
    else if (word === 'ls') para.list = true;
    else if (word === 'b') state.bold = n !== 0;
    else if (word === 'i') state.italic = n !== 0;
    else if (word === 'plain') Object.assign(state, { bold: false, italic: false });
    else if (word === 'uc') state.uc = n || 0;
    else if (word === 'u') {
      emit(String.fromCharCode(n < 0 ? n + UINT16_SPAN : n));
      skipChars = state.uc;
    } else if (word === 'cell') emit(TABLE_CELL);
    else if (word === 'row') endParagraph();
    else if (RTF_SYMBOLS[word]) emit(RTF_SYMBOLS[word]);
  }
  endParagraph();
  return out;
}

// --- Generators ---

/** Joins blocks with blank lines, keeping consecutive list items tight. */
function joinBlocks(elements, render) {
  let out = '';
  elements.forEach((el, i) => {
    if (i > 0) out += el.type === 'list-item' && elements[i - 1].type === 'list-item' ? '\n' : '\n\n';
    out += render(el);
  });
  return out + '\n';
}

/** @param {DocElement[]} elements */
export function generateTxt(elements) {
  return joinBlocks(elements, (el) => (el.type === 'list-item' ? '- ' : '') + plainText(el));
}

const escapeMd = (text) => text.replace(/([\\`*_[\]<>])/g, '\\$1');

/** @param {DocElement[]} elements */
export function generateMd(elements) {
  return joinBlocks(elements, (el) => {
    const body = el.spans
      .map((s) => {
        const marker = s.bold && s.italic ? '***' : s.bold ? '**' : s.italic ? '*' : '';
        const all = escapeMd(s.text);
        const lead = /^\s*/.exec(all)[0];
        const core = all.trim();
        const trail = all.slice(lead.length + core.length);
        return core && marker ? lead + marker + core + marker + trail : lead + core + trail;
      })
      .join('');
    if (el.type === 'heading') return '#'.repeat(el.level || 1) + ' ' + body.replace(/\n/g, ' ');
    if (el.type === 'list-item') return '- ' + body.replace(/\n/g, '  \n  ');
    // A paragraph that starts like markdown syntax would be read back as it
    return body
      .replace(/^(#|[-+]\s)/gm, '\\$1')
      .replace(/^(\d+)\.(\s)/gm, '$1\\.$2')
      .replace(/\n/g, '  \n');
  });
}

const escapeHtml = (text) =>
  text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

/** @param {DocElement[]} elements */
export function generateHtml(elements) {
  const firstHeading = elements.find((el) => el.type === 'heading');
  const title = escapeHtml(firstHeading ? plainText(firstHeading).replace(/\n/g, ' ') : HTML_DEFAULT_TITLE);
  let body = '';
  let inList = false;
  for (const el of elements) {
    const inner = el.spans
      .map((s) => {
        let t = escapeHtml(s.text).replace(/\n/g, '<br>');
        if (s.italic) t = `<em>${t}</em>`;
        if (s.bold) t = `<strong>${t}</strong>`;
        return t;
      })
      .join('');
    if (el.type === 'list-item') {
      if (!inList) body += '<ul>\n';
      inList = true;
      body += `  <li>${inner}</li>\n`;
      continue;
    }
    if (inList) body += '</ul>\n';
    inList = false;
    const tag = el.type === 'heading' ? `h${Math.min(6, el.level || 1)}` : 'p';
    body += `<${tag}>${inner}</${tag}>\n`;
  }
  if (inList) body += '</ul>\n';
  return (
    `<!DOCTYPE html>\n<html>\n<head>\n<meta charset="utf-8">\n` +
    `<meta name="viewport" content="width=device-width, initial-scale=1">\n` +
    `<title>${title}</title>\n<style>${HTML_PAGE_STYLE}</style>\n</head>\n<body>\n${body}</body>\n</html>\n`
  );
}

/** RTF-escapes text: braces/backslashes, \uN for non-ASCII, \line and \tab. */
function escapeRtf(text) {
  let out = '';
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    const code = text.charCodeAt(i);
    if (ch === '\\' || ch === '{' || ch === '}') out += '\\' + ch;
    else if (ch === '\n') out += '\\line ';
    else if (ch === '\t') out += '\\tab ';
    else if (code > ASCII_MAX) out += `\\u${code > INT16_MAX ? code - UINT16_SPAN : code}?`;
    else out += ch;
  }
  return out;
}

const rtfSpans = (spans) =>
  spans
    .map((s) => {
      const t = escapeRtf(s.text);
      if (!s.bold && !s.italic) return t;
      return `{${s.bold ? '\\b' : ''}${s.italic ? '\\i' : ''} ${t}}`;
    })
    .join('');

/** @param {DocElement[]} elements */
export function generateRtf(elements) {
  let rtf = '{\\rtf1\\ansi\\ansicpg1252\\deff0\\uc1{\\fonttbl{\\f0\\fswiss Arial;}}\n';
  for (const el of elements) {
    if (el.type === 'heading') {
      const level = Math.min(6, el.level || 1);
      rtf += `\\pard\\sb240\\sa120\\outlinelevel${level - 1}\\b\\fs${RTF_HEADING_SIZES[level]} `;
      rtf += escapeRtf(plainText(el)) + `\\b0\\fs${RTF_BODY_SIZE}\\par\n`;
    } else if (el.type === 'list-item') {
      rtf += `\\pard{\\pntext\\bullet\\tab}{\\*\\pn\\pnlvlblt\\pnindent360{\\pntxtb\\bullet}}\\fi-360\\li720\\sa60\\fs${RTF_BODY_SIZE} `;
      rtf += rtfSpans(el.spans) + '\\par\n';
    } else {
      rtf += `\\pard\\sa160\\fs${RTF_BODY_SIZE} ` + rtfSpans(el.spans) + '\\par\n';
    }
  }
  return rtf + '}';
}
