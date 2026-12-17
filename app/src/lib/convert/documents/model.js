// What every document is read into and written from, so the formats never know each other:
//
//   element = { type: 'heading' | 'paragraph' | 'list-item', level?, spans }
//   span    = { text, bold?, italic? }   (a "\n" in the text is a line break)

/**
 * @typedef {{ text: string, bold?: boolean, italic?: boolean }} DocSpan
 * @typedef {{ type: "heading" | "paragraph" | "list-item", level?: number, spans: DocSpan[] }} DocElement
 */

const MAX_HEADING = 6;

/**
 * Appends text to a span list, merging into the last span when the style matches.
 * @param {DocSpan[]} spans
 * @param {string} text
 * @param {boolean} [bold]
 * @param {boolean} [italic]
 */
export function addSpan(spans, text, bold, italic) {
  if (!text) return;
  const last = spans[spans.length - 1];
  if (last && !!last.bold === !!bold && !!last.italic === !!italic) {
    last.text += text;
    return;
  }
  spans.push({ text, bold: !!bold, italic: !!italic });
}

/** Text without the `chars` at its end. By hand: a pattern for this takes seconds on a long run of spaces. */
export function withoutTail(text, chars) {
  let end = text.length;
  while (end > 0 && chars.includes(text[end - 1])) end--;
  return text.slice(0, end);
}

/** Line breaks without the spaces around them. */
function tidyBreaks(text) {
  const lines = text.split('\n');
  const last = lines.length - 1;
  return lines.map((line, i) => (i > 0 ? line.replace(/^ +/, '') : line)).map((line, i) => (i < last ? withoutTail(line, ' ') : line)).join('\n');
}

/** Collapses doubled spaces across span edges and trims the ends. */
function tidySpans(spans) {
  const out = [];
  let prevEnd = '\n';
  for (const s of spans) {
    let text = tidyBreaks(s.text);
    if (prevEnd === ' ' || prevEnd === '\n') text = text.replace(/^ +/, '');
    if (!text) continue;
    out.push({ ...s, text });
    prevEnd = text[text.length - 1];
  }
  while (out.length) {
    const last = out[out.length - 1];
    last.text = withoutTail(last.text, ' \n');
    if (last.text) break;
    out.pop();
  }
  if (out.length) out[0].text = out[0].text.replace(/^\n+/, '');
  return out.filter((s) => s.text);
}

/**
 * Pushes a block unless it holds no visible text.
 * @param {DocElement[]} out
 * @param {DocElement["type"]} type
 * @param {number} level - heading level (ignored for other types)
 * @param {DocSpan[]} spans
 */
export function pushBlock(out, type, level, spans) {
  const tidy = tidySpans(spans);
  if (!tidy.some((s) => s.text.trim())) return;
  if (type !== 'heading') {
    out.push({ type, spans: tidy });
    return;
  }
  out.push({ type, level: Math.min(MAX_HEADING, Math.max(1, level || 1)), spans: tidy });
}

/** @param {DocElement} el */
export const plainText = (el) => el.spans.map((s) => s.text).join('');
