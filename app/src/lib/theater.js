// Theater's rules in one place: what each kind of library is called, who may see what,
// how items group into shows and albums, and how a search matches.

import { Film, Tv, Music, Image, Clapperboard } from '@lucide/svelte';

export const KINDS = [
  { id: 'movies', label: 'Movies', icon: Film, item: 'movie', shape: 'poster' },
  { id: 'shows', label: 'Shows', icon: Tv, item: 'episode', shape: 'poster' },
  { id: 'music', label: 'Music', icon: Music, item: 'track', shape: 'square' },
  { id: 'photos', label: 'Photos', icon: Image, item: 'photo', shape: 'wide' },
  { id: 'videos', label: 'Home videos', icon: Clapperboard, item: 'video', shape: 'wide' },
];
export const kindById = (id) => KINDS.find((k) => k.id === id) || KINDS[0];

/** Who a library is for, in the order they widen. */
export const AUDIENCES = [
  { id: 'everyone', label: 'Everyone', help: 'Every person on the box, guests and children too.' },
  { id: 'family', label: 'All members', help: 'All members of this Castle, excluding guests.' },
  { id: 'adults', label: 'Adults', help: 'Not children, not guests.' },
  { id: 'admins', label: 'Admins only', help: 'Only the people who run the box.' },
];

// The rules themselves (who sees what, search, cards, sorting) live in theater-rules.js.
export { canSeeLibrary, canSeeItem, matches, cardsFor, SORTS, sortCards } from './theater-rules.js';

/** 7384 -> "2 h 3 min"; 245 -> "4:05". */
export function fmtLength(seconds, long = true) {
  if (!seconds) return '';
  const s = Math.round(seconds);
  if (!long || s < 3600) {
    const m = Math.floor(s / 60);
    return long && s >= 600 ? `${m} min` : `${m}:${String(s % 60).padStart(2, '0')}`;
  }
  return `${Math.floor(s / 3600)} h ${Math.round((s % 3600) / 60)} min`;
}

/** "S01E03" */
export const episodeCode = (item) => `S${String(item.season).padStart(2, '0')}E${String(item.episode).padStart(2, '0')}`;

/** 1920x1080 -> "1080p"; 3840x2160 -> "4K". */
export function resolution(probe) {
  if (!probe?.height) return '';
  if (probe.height >= 2000) return '4K';
  return `${probe.height >= 1000 ? 1080 : probe.height >= 700 ? 720 : probe.height}p`;
}
