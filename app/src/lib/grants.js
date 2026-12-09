// Permissions: what one person may open in a castle. The box keeps them and enforces them
// on every call (castled); this file is how the app reads them, so it shows only what will
// work: which sections, which places in Storage, and what may be done there.
//
// The shape the box keeps and sends (accounts contract, "Grants"):
//
//   { storage: { shared: 'none' | 'read' | 'write', home: 'none' | 'read' | 'write',
//                folders: [{ path: 'Shared/Photos', mode: 'read' | 'write' }] },
//     apps: ['storage', 'theater', …, 'app:money24'] }
//
// `apps` holds section ids as lib/sections.js names them, and "app:<id>" for an app on the
// box (its registry; Money24 is the first). An admin signed in at home is held to none of
// this. Everyone else is, and so is every session that came through the public door, the
// Owner's included.

const MODES = ['none', 'read', 'write'];
const FOLDER_MODES = ['read', 'write'];
const MAX_FOLDERS = 24;
const MAX_PATH = 512;
const APP_PREFIX = 'app:';
const APP_ID = /^[a-z0-9-]{1,32}$/;
const SECTION_ID = /^[a-z]{1,24}$/;
export const SHARED_PATH = 'Shared';
const PEOPLE_PATH = 'People';

/**
 * The sections that work away from home, through a castle's public door. Everything else
 * needs the castle's own network: the box's screen and terminal, its drives, the machines it
 * runs, the home network. The box's door decides in the end (it offers only these); this
 * list is why a section says AT HOME ONLY instead of failing when opened.
 */
export const AWAY_SECTIONS = ['storage', 'theater', 'comms', 'contacts', 'calendar', 'links', 'wallet'];

/** True for a section that only works on the castle's own network. Apps on the box all work away. */
export const isHomeOnly = (id) => !String(id).startsWith(APP_PREFIX) && !AWAY_SECTIONS.includes(id);

/** What someone approved through the public door gets when nothing else is chosen. */
export const DEFAULT_GRANTS = Object.freeze({ storage: { shared: 'write', home: 'none', folders: [] }, apps: ['storage'] });

/** Ready-made permissions for an invite, most careful first. */
export const PRESETS = [
  { id: 'look', label: 'Look only', about: 'See what is in Shared. Cannot add or change anything.', grants: { storage: { shared: 'read', home: 'none', folders: [] }, apps: ['storage'] } },
  { id: 'shared', label: 'Shared files', about: 'See Shared and add to it: photos, videos, files.', grants: DEFAULT_GRANTS },
  { id: 'family', label: 'Family', about: 'Shared, a folder of their own, Theater and Calendar.', grants: { storage: { shared: 'write', home: 'write', folders: [] }, apps: ['storage', 'theater', 'calendar'] } },
];
export const DEFAULT_PRESET = 'shared';

const cleanPath = (raw) =>
  String(raw || '')
    .replace(/\\/g, '/')
    .split('/')
    .map((part) => part.trim())
    .filter((part) => part && part !== '.' && part !== '..')
    .join('/')
    .slice(0, MAX_PATH);

/**
 * Grants as the box may have sent them (or a person typed them), made whole: every field
 * present, nothing unknown, nothing twice. What is not understood is left out, which gives
 * less, never more.
 */
export function cleanGrants(raw) {
  const storage = raw?.storage || {};
  const mode = (value) => (MODES.includes(value) ? value : 'none');
  const folders = [];
  for (const folder of Array.isArray(storage.folders) ? storage.folders : []) {
    const path = cleanPath(folder?.path);
    if (!path || folders.some((f) => f.path === path) || folders.length >= MAX_FOLDERS) continue;
    folders.push({ path, mode: FOLDER_MODES.includes(folder?.mode) ? folder.mode : 'read' });
  }
  const apps = [];
  for (const app of Array.isArray(raw?.apps) ? raw.apps : []) {
    const id = String(app || '');
    const known = id.startsWith(APP_PREFIX) ? APP_ID.test(id.slice(APP_PREFIX.length)) : SECTION_ID.test(id);
    if (known && !apps.includes(id)) apps.push(id);
  }
  return { storage: { shared: mode(storage.shared), home: mode(storage.home), folders }, apps };
}

/** True when two sets of grants allow the same things. */
export function sameGrants(a, b) {
  const x = cleanGrants(a);
  const y = cleanGrants(b);
  const key = (g) => JSON.stringify({ ...g.storage, folders: [...g.storage.folders].sort((p, q) => p.path.localeCompare(q.path)), apps: [...g.apps].sort() });
  return key(x) === key(y);
}

/** The preset these grants are, or 'custom'. */
export const presetOf = (grants) => PRESETS.find((p) => sameGrants(p.grants, grants))?.id || 'custom';

/** The grants of a preset, as a fresh copy to change. */
export const presetGrants = (id) => cleanGrants(PRESETS.find((p) => p.id === id)?.grants || DEFAULT_GRANTS);

// ---- apps on the box ----

export const appKey = (id) => APP_PREFIX + id;
/** The ids of the box's apps someone is granted: ['money24']. */
export const grantedApps = (grants) => cleanGrants(grants).apps.filter((a) => a.startsWith(APP_PREFIX)).map((a) => a.slice(APP_PREFIX.length));
/** The sections someone is granted: ['storage', 'theater']. */
export const grantedSections = (grants) => cleanGrants(grants).apps.filter((a) => !a.startsWith(APP_PREFIX));

/** Grants with one entry of `apps` (a section id, or "app:<id>") switched on or off. */
export function withApp(grants, key, on) {
  const next = cleanGrants(grants);
  next.apps = next.apps.filter((a) => a !== key);
  if (on) next.apps.push(key);
  return next;
}

// ---- what the shell shows ----

/**
 * Whether this session is held to its grants. `access` is what GET /me answered
 * ({ admin, door, grants }), or null on a box too old to say.
 */
export const isHeld = (access) => !!access && (!access.admin || !!access.door);

/**
 * The sections this session shows, in wheel order. A held session gets only what is in
 * `grants.apps`; through the public door, the ones that need the home network are still
 * listed, marked `homeOnly`, so the person knows they are theirs at home.
 * @param {{ id: string }[]} sections lib/sections.js SECTIONS
 * @param {{ admin?: boolean, door?: boolean, grants?: object } | null} access
 */
export function visibleSections(sections, access) {
  if (!isHeld(access)) return sections;
  const granted = grantedSections(access.grants);
  return sections
    .filter((s) => !s.adminOnly && granted.includes(s.id))
    .map((s) => (access.door && isHomeOnly(s.id) ? { ...s, homeOnly: true } : s));
}

/** Whether a section may be opened by this session, right now. */
export function mayOpen(sections, access, id) {
  const found = visibleSections(sections, access).find((s) => s.id === id);
  return !!found && !found.homeOnly;
}

/**
 * The places Storage shows a held session, in order: Shared, their own folder, then each
 * extra folder. `personId` is the person's id on the box (their folder is People/<id>).
 * @returns {{ id: string, name: string, mode: 'read' | 'write', kind: 'shared' | 'home' | 'folder' }[]}
 */
export function storagePlaces(grants, personId = '') {
  const { storage } = cleanGrants(grants);
  const places = [];
  if (storage.shared !== 'none') places.push({ id: SHARED_PATH, name: 'Shared', mode: storage.shared, kind: 'shared' });
  if (storage.home !== 'none' && personId) places.push({ id: `${PEOPLE_PATH}/${personId}`, name: 'My files', mode: storage.home, kind: 'home' });
  for (const folder of storage.folders) {
    if (places.some((p) => p.id === folder.path)) continue;
    places.push({ id: folder.path, name: folder.path.split('/').pop(), mode: folder.mode, kind: 'folder' });
  }
  return places;
}

/**
 * A folder's own rule ({ rule, add, change }), narrowed to what the person was given in the
 * place it is under. Read: nothing may be added or changed. Write through the public door:
 * new things may be added (upload, new folder); renaming, moving and removing stay at home.
 * Write at home: the folder's own rule. `held` says which narrowing applied, for the words.
 */
export function ruleInPlace(rule, places, topId, door) {
  const place = (places || []).find((p) => p.id === topId);
  if (!place) return rule;
  if (place.mode === 'read') return { ...rule, add: false, change: false, held: 'read' };
  if (door) return { ...rule, change: false, held: 'add' };
  return rule;
}

export const HELD_WORDS = {
  read: 'You can look here. Adding and changing are not part of your access.',
  add: 'Away from home you can add here. Renaming, moving and removing are done at home.',
};

/** A line for a list of people: "Shared: add · own folder · Theater, Calendar · Money24". */
export function grantsLine(grants, sections = [], apps = []) {
  const g = cleanGrants(grants);
  const parts = [];
  const words = { read: 'look', write: 'add' };
  if (g.storage.shared !== 'none') parts.push(`Shared: ${words[g.storage.shared]}`);
  if (g.storage.home !== 'none') parts.push(`own folder${g.storage.home === 'read' ? ' (look)' : ''}`);
  if (g.storage.folders.length) parts.push(`${g.storage.folders.length} more folder${g.storage.folders.length === 1 ? '' : 's'}`);
  const names = grantedSections(g)
    .filter((id) => id !== 'storage')
    .map((id) => sections.find((s) => s.id === id)?.label || id);
  if (names.length) parts.push(names.join(', '));
  const appNames = grantedApps(g).map((id) => apps.find((a) => a.id === id)?.title || id);
  if (appNames.length) parts.push(appNames.join(', '));
  if (!parts.length) return 'Nothing yet';
  return parts.join(' · ');
}
