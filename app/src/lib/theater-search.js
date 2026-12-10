// Theater's search: artists whose name matches, songs that match, and each kind's cards, the
// best matches first, in one answer. The box answers GET /theater/search
// (castled/src/theater/cards.rs `search`); the demo, and a box older than that call, are
// searched here by the same rules.

import { canSeeItem, matches, cardsFor } from './theater-rules.js';

const KIND_ORDER = ['movies', 'shows', 'music', 'photos', 'videos'];
const DEFAULT_LIMIT = 12;
const MAX_LIMIT = 100;

const hasWords = (text, words) => {
  const t = (text || '').toLowerCase();
  return words.every((w) => t.includes(w));
};

/** 0 is the whole search, 1 starts with it, 2 has it together, 3 has its words apart. */
function rank(name, q) {
  const n = (name || '').toLowerCase();
  if (n === q) return 0;
  if (n.startsWith(q)) return 1;
  if (n.includes(q)) return 2;
  return 3;
}

const byName = (a, b) => a.localeCompare(b, undefined, { sensitivity: 'base', numeric: true });

/**
 * { q, artists: [{ name, songs, albums, lead }], artistsTotal, songs, songsTotal,
 *   shelves: [{ kind, total, cards }] } for a query { q, kind, role, limit }.
 */
export function searchTheater(items, libraries, { q = '', kind = '', role = '', limit = DEFAULT_LIMIT } = {}) {
  const text = q.trim().toLowerCase();
  const found = { q: q.trim(), artists: [], artistsTotal: 0, songs: [], songsTotal: 0, shelves: [] };
  if (!text) return found;
  const words = text.split(/\s+/);
  const cap = Math.min(limit || DEFAULT_LIMIT, MAX_LIMIT);
  const kindOf = new Map(libraries.map((l) => [l.id, l.kind]));
  const byKind = new Map();
  const artists = new Map();
  const albumItems = [];
  for (const item of items) {
    const k = kindOf.get(item.library);
    if (!k || (kind && k !== kind)) continue;
    if (!canSeeItem(role, item, libraries) || !matches(item, text)) continue;
    if (k === 'music') {
      const artist = (item.artist || '').trim();
      if (artist && hasWords(artist, words)) {
        const key = artist.toLowerCase();
        const a = artists.get(key) || { name: artist, songs: 0, albums: new Set(), lead: item };
        a.songs += 1;
        a.albums.add((item.album || '').toLowerCase());
        artists.set(key, a);
      }
      if (hasWords(`${item.album} ${item.artist}`, words)) albumItems.push(item);
    }
    if (!byKind.has(k)) byKind.set(k, []);
    byKind.get(k).push(item);
  }
  const list = [...artists.values()].map((a) => ({ name: a.name, songs: a.songs, albums: a.albums.size, lead: a.lead }));
  list.sort((a, b) => rank(a.name, text) - rank(b.name, text) || b.songs - a.songs || byName(a.name, b.name));
  found.artistsTotal = list.length;
  found.artists = list.slice(0, cap);
  const best = (a, b) => rank(a.title, text) - rank(b.title, text) || byName(a.title, b.title);
  for (const k of KIND_ORDER) {
    const mine = byKind.get(k);
    if (!mine) continue;
    if (k === 'music') {
      const songs = [...mine].sort(best);
      found.songsTotal = songs.length;
      found.songs = songs.slice(0, cap);
      const albums = cardsFor('music', albumItems).sort(best);
      if (albums.length) found.shelves.push({ kind: k, total: albums.length, cards: albums.slice(0, cap) });
      continue;
    }
    const cards = cardsFor(k, mine).sort(best);
    found.shelves.push({ kind: k, total: cards.length, cards: cards.slice(0, cap) });
  }
  return found;
}

/**
 * A function that answers a search from `source`: the box's own call, or, for a source
 * without it (an older box answers 404), the whole list read once and searched here.
 */
export function searcher(source) {
  let whole = null;
  return async function search(query) {
    if (!whole && typeof source.theaterSearch === 'function') {
      try {
        return await source.theaterSearch(query);
      } catch (err) {
        if (err?.status !== 404 && err?.status !== 405) throw err;
      }
    }
    if (!whole) {
      whole = Promise.all([source.theaterItems(), source.theater()]).then(([items, overview]) => ({ items, libraries: overview.libraries }));
      whole.catch(() => (whole = null));
    }
    const { items, libraries } = await whole;
    return searchTheater(items, libraries, query);
  };
}
