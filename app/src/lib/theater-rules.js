// Theater's rules that need nothing from the page: who may see what, how a search matches,
// how items make cards (shows from episodes, albums from songs) and how cards sort. Kept
// apart from theater.js (which brings the icons) so plain Node tests and the demo's paging
// (theater-cards.js) can use them. castled/src/theater/cards.rs follows the same rules.

const SEES = {
  Admin: ['everyone', 'family', 'adults', 'admins'],
  Member: ['everyone', 'family', 'adults'],
  Child: ['everyone', 'family'],
  Guest: ['everyone'],
};

/** May this person see this library? */
export const canSeeLibrary = (role, library) => (SEES[role] || SEES.Guest).includes(library.audience);

/** May this person see this item? Adults-only items are hidden from children and guests. */
export function canSeeItem(role, item, libraries) {
  const library = libraries.find((l) => l.id === item.library);
  if (!library || !canSeeLibrary(role, library)) return false;
  return !(item.adultsOnly && (role === 'Child' || role === 'Guest'));
}

/** Does a search match an item? Title, show, artist, album, year, genre, folder and tags. */
export function matches(item, query) {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  const hay = [item.title, item.show, item.artist, item.album, item.folder, item.genre, item.year || '', ...(item.tags || [])].join(' ').toLowerCase();
  return q.split(/\s+/).every((word) => hay.includes(word));
}

/**
 * The cards a kind shows. Films, photos and videos are one card each; episodes group into
 * shows and songs into albums. Each card: { key, title, subtitle, items, lead, year, added }.
 */
export function cardsFor(kind, items) {
  if (kind === 'shows' || kind === 'music') {
    const groups = new Map();
    for (const item of items) {
      const key = kind === 'shows' ? `show:${item.show.toLowerCase()}` : `album:${item.artist.toLowerCase()}|${item.album.toLowerCase()}`;
      if (!groups.has(key)) groups.set(key, []);
      groups.get(key).push(item);
    }
    return [...groups.entries()].map(([key, group]) => {
      group.sort(kind === 'shows' ? (a, b) => a.season - b.season || a.episode - b.episode : (a, b) => a.track - b.track || a.title.localeCompare(b.title));
      const lead = group[0];
      const seasons = new Set(group.map((i) => i.season)).size;
      return {
        key,
        title: kind === 'shows' ? lead.show || 'Unknown show' : lead.album || 'Unknown album',
        subtitle: kind === 'shows' ? `${seasons > 1 ? `${seasons} seasons · ` : ''}${group.length} episode${group.length === 1 ? '' : 's'}` : lead.artist || `${group.length} songs`,
        items: group,
        lead,
        year: Math.min(...group.map((i) => i.year || 9999)) % 9999,
        added: Math.max(...group.map((i) => i.added)),
      };
    });
  }
  return items.map((item) => ({
    key: item.id,
    title: item.title,
    subtitle: kind === 'photos' || kind === 'videos' ? item.folder : item.year ? String(item.year) : '',
    items: [item],
    lead: item,
    year: item.year,
    added: item.added,
  }));
}

export const SORTS = [
  { id: 'title', label: 'A–Z' },
  { id: 'added', label: 'NEWEST' },
  { id: 'year', label: 'YEAR' },
];

export function sortCards(cards, by) {
  const list = [...cards];
  if (by === 'added') list.sort((a, b) => b.added - a.added);
  else if (by === 'year') list.sort((a, b) => (b.year || 0) - (a.year || 0) || a.title.localeCompare(b.title));
  else list.sort((a, b) => a.title.localeCompare(b.title, undefined, { sensitivity: 'base', numeric: true }));
  return list;
}
