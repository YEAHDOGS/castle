// Search inside files, the app's half: the words of a search, the line shown under a result,
// and the demo's own matcher (the box does the real one, castled/src/inside.rs, with the same rules).

const MAX_WORDS = 8;
const MAX_LINES = 3;
const LINE_CHARS = 160;

/** The words of a search, in lower case: at most eight, each of two letters or more. */
export function textWords(q) {
  const out = [];
  for (const w of String(q || '').toLowerCase().split(/\s+/)) {
    if ([...w].length >= 2 && !out.includes(w) && out.length < MAX_WORDS) out.push(w);
  }
  return out;
}

/** The lines of `text` that hold a word, when it holds every word somewhere; null otherwise. */
export function lookInside(text, words) {
  if (!words.length || typeof text !== 'string') return null;
  const lower = text.toLowerCase();
  if (!words.every((w) => lower.includes(w))) return null;
  const lines = [];
  text.split(/\r?\n/).forEach((line, i) => {
    if (lines.length >= MAX_LINES) return;
    const low = line.toLowerCase();
    const at = Math.min(...words.map((w) => low.indexOf(w)).filter((n) => n >= 0));
    if (Number.isFinite(at)) lines.push({ line: i + 1, text: around(line.trimEnd(), at) });
  });
  return lines;
}

function around(line, at) {
  const chars = [...line];
  let start = Math.min(Math.max(0, at - 40), chars.length);
  if (chars.length - start < LINE_CHARS) start = Math.max(0, chars.length - LINE_CHARS);
  const shown = chars.slice(start, start + LINE_CHARS).join('').trim();
  return `${start > 0 ? '…' : ''}${shown}${start + LINE_CHARS < chars.length ? '…' : ''}`;
}

/** The line shown under a result's name: where the first word was found. */
export function foundLine(lines) {
  const first = lines?.[0];
  return first ? `Line ${first.line}: ${first.text}` : '';
}

/** What to say under "Results for" about a search inside files, or nothing. */
export function insideNote(found) {
  if (!found.complete) return `Stopped after reading ${found.read} files. Search a smaller folder for the rest.`;
  if (found.more) return `Showing the first ${found.results.length} files. Add a word to narrow it down.`;
  if (!found.results.length) return `No text file holds every word (${found.read} read). Pictures, films and music are not searched inside.`;
  return '';
}

/** The folder a path is in: the part before its last slash (either kind), or '' at the top. */
export function parentOf(path) {
  const cut = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
  return cut < 0 ? '' : path.slice(0, cut);
}
