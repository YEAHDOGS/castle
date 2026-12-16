// Trimming and scanning done by hand: a regex anchored only at the end (/x+$/) starts again
// at every character of a long run, which is quadratic (security gate 7, redos.test.js).

/** `text` without the run of `chars` at its end. */
export function trimEndOf(text, chars) {
  let end = text.length;
  while (end > 0 && chars.includes(text[end - 1])) end--;
  return text.slice(0, end);
}

/** `text` without the runs of `chars` at its start and end. */
export function trimOf(text, chars) {
  let start = 0;
  while (start < text.length && chars.includes(text[start])) start++;
  return trimEndOf(text.slice(start), chars);
}

/** What is inside each "(...)" of `text`, up to the first ")" after each "(". */
export function inParens(text) {
  const found = [];
  for (let at = 0; ; ) {
    const open = text.indexOf('(', at);
    const close = open < 0 ? -1 : text.indexOf(')', open);
    if (close < 0) return found;
    found.push(text.slice(open + 1, close));
    at = close + 1;
  }
}
