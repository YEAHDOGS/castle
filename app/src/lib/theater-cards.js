// Theater's list a page at a time, worked out here for the demo: what the box's
// GET /theater/cards answers (castled/src/theater/cards.rs), with the same rules, so the
// app can ask the demo and the box the same way. A page: { total, offset, cards, groups,
// sort, group, groupings }.

import { canSeeItem, matches, cardsFor } from './theater-rules.js';

/** The most cards one page holds. */
export const MAX_LIMIT = 500;
const DEFAULT_LIMIT = 60;

/** The groupings each kind offers; the first ('') is none. */
export function groupings(kind) {
  switch (kind) {
    case 'movies': return ['', 'year', 'genre', 'letter'];
    case 'shows': return ['', 'genre', 'letter'];
    case 'music': return ['', 'artist', 'genre', 'letter'];
    case 'photos':
    case 'videos': return ['', 'folder', 'year'];
    default: return [''];
  }
}

/**
 * Titles in the order a person reads them: case left aside, and numbers by their value
 * ("Part 2" before "Part 10").
 */
export function natural(a, b) {
  const x = String(a).toLowerCase();
  const y = String(b).toLowerCase();
  let i = 0;
  let j = 0;
  while (i < x.length && j < y.length) {
    if (isDigit(x[i]) && isDigit(y[j])) {
      let m = '';
      while (i < x.length && isDigit(x[i])) m += x[i++];
      let n = '';
      while (j < y.length && isDigit(y[j])) n += y[j++];
      m = m.replace(/^0+/, '');
      n = n.replace(/^0+/, '');
      if (m.length !== n.length) return m.length - n.length;
      if (m !== n) return m < n ? -1 : 1;
    } else {
      // By code point, as the box does.
      const c = x.codePointAt(i);
      const d = y.codePointAt(j);
      if (c !== d) return c - d;
      i += c > 0xffff ? 2 : 1;
      j += d > 0xffff ? 2 : 1;
    }
  }
  return (x.length - i > 0 ? 1 : 0) - (y.length - j > 0 ? 1 : 0);
}

const isDigit = (c) => c >= '0' && c <= '9';

function sortCards(cards, by) {
  if (by === 'added') cards.sort((a, b) => (b.added || 0) - (a.added || 0) || natural(a.title, b.title));
  else if (by === 'year') cards.sort((a, b) => (b.year || 0) - (a.year || 0) || natural(a.title, b.title));
  else cards.sort((a, b) => natural(a.title, b.title));
}

/** The year a photo or video was last changed, from its file, when it has no year of its own. */
function yearOf(card) {
  if (card.year > 0) return card.year;
  const { modified, kind } = card.lead || {};
  if (!modified || (kind !== 'photo' && kind !== 'video')) return 0;
  return new Date(modified).getFullYear();
}

const NONE_YET = '~';

/** The heading a card goes under. "Nothing known" headings start with NONE_YET so they sort last. */
function heading(card, by) {
  const or = (value, none) => (String(value || '').trim() ? String(value).trim() : NONE_YET + none);
  switch (by) {
    case 'year': {
      const year = yearOf(card);
      return year ? String(year) : `${NONE_YET}No year`;
    }
    case 'genre': return or(card.items.map((i) => i.genre || '').find((g) => g.trim()), 'No genre');
    case 'artist': return or(card.lead.artist, 'Unknown artist');
    case 'folder': return or(card.lead.folder, 'No folder');
    case 'letter': {
      const c = [...String(card.title)].find((ch) => /[\p{L}\p{N}]/u.test(ch));
      if (!c || isDigit(c)) return '#';
      return c.toUpperCase();
    }
    default: return '';
  }
}

/** What each grouping is called on the button. */
export const GROUP_LABELS = { '': 'NO GROUPS', year: 'BY YEAR', genre: 'BY GENRE', letter: 'BY LETTER', artist: 'BY ARTIST', folder: 'BY FOLDER' };

/**
 * One page of a kind's cards for a person, sorted and grouped.
 * query: { kind, q, sort, group, role, offset, limit }.
 */
export function cardsPage(items, libraries, query = {}) {
  const kind = query.kind || '';
  const role = query.role || 'Admin';
  const ofKind = new Set(libraries.filter((l) => l.kind === kind).map((l) => l.id));
  const mine = items.filter((i) => ofKind.has(i.library) && canSeeItem(role, i, libraries) && matches(i, query.q || ''));
  const { cards, groups, sort, group } = arrange(kind, cardsFor(kind, mine), query.sort, query.group);
  const total = cards.length;
  const limit = !query.limit ? DEFAULT_LIMIT : Math.min(Number(query.limit), MAX_LIMIT);
  const offset = Math.min(Math.max(0, Number(query.offset) || 0), total);
  return { total, offset, cards: cards.slice(offset, offset + limit), groups, sort, group, groupings: groupings(kind) };
}

/**
 * A kind's cards sorted, and grouped when asked, each card carrying its heading in `group`.
 * A sort or grouping the kind does not offer falls back to A to Z and none.
 * Returns { cards, groups: [{ name, count }], sort, group }.
 */
export function arrange(kind, list, sortBy, groupBy) {
  const cards = list.map((c) => ({ ...c, group: '' }));
  const sort = ['title', 'added', 'year'].includes(sortBy) ? sortBy : 'title';
  sortCards(cards, sort);
  const group = groupBy && groupings(kind).includes(groupBy) ? groupBy : '';
  const groups = [];
  if (group) {
    for (const c of cards) c.group = heading(c, group);
    // Years newest first; every other heading A to Z; the "nothing known" ones last.
    // Array sort is stable, so the chosen order stays inside each heading.
    cards.sort((a, b) => {
      const na = a.group.startsWith(NONE_YET);
      const nb = b.group.startsWith(NONE_YET);
      if (na !== nb) return na ? 1 : -1;
      if (group === 'year' && !na) return a.group < b.group ? 1 : a.group > b.group ? -1 : 0;
      return natural(a.group, b.group);
    });
    for (const c of cards) {
      if (c.group.startsWith(NONE_YET)) c.group = c.group.slice(NONE_YET.length);
      const last = groups[groups.length - 1];
      if (last && last.name === c.group) last.count += 1;
      else groups.push({ name: c.group, count: 1 });
    }
  }
  return { cards, groups, sort, group };
}
