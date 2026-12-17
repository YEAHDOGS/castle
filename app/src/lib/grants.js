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
// box (its registry; Money24 is the first). An admin is held to none of this, at home or
// through castle.dogs.red alike: the castle is the same everywhere. Everyone else is.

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
 * The sections the box serves someone who is not an admin, once granted (castled grants.rs):
 * each keeps to the person asking. Every other section is the Owner's and the admins' and is
 * never shown to anyone else, whatever their grants say.
 */
export const MEMBER_SECTIONS = Object.freeze(['storage', 'theater', 'comms', 'contacts', 'wallet', 'transfers', 'calendar']);
/** Everyone signed in has these: the way around, their own account and this device's look. */
export const OWN_SECTIONS = Object.freeze(['home', 'settings']);

/**
 * What someone approved through the public door gets when nothing else is chosen (castled
 * `Grants::door_default`; keep the two the same): their own folder, and read access to World and
 * save from. Adding to Shared is given on purpose. Theater still filters each library by audience.
 */
export const DEFAULT_GRANTS = Object.freeze({ storage: { shared: 'read', home: 'write', folders: [] }, apps: ['storage', 'theater', 'comms', 'contacts', 'calendar'] });

/** Ready-made permissions for an invite, most careful first. */
export const PRESETS = [
  { id: 'look', label: 'Look only', about: 'View files in World. Cannot add or change anything.', grants: { storage: { shared: 'read', home: 'none', folders: [] }, apps: ['storage'] } },
  { id: 'shared', label: 'World contributor', about: 'View and add files in World for members of this Castle.', grants: { storage: { shared: 'write', home: 'none', folders: [] }, apps: ['storage'] } },
  { id: 'member', label: 'Member', about: 'A personal folder, read access to World, Theater, Comms, Contacts and Calendar.', grants: DEFAULT_GRANTS },
];
export const DEFAULT_PRESET = 'member';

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
 * ({ admin, door, grants }), or null on a box too old to say. Where the session connects
 * from does not matter: an admin is an admin on the web, the phone and the desktop alike.
 */
export const isHeld = (access) => !!access && !access.admin;

/**
 * The sections this session shows, in wheel order. A held session gets Home and Settings
 * (their own side of each) and what is in `grants.apps` among the sections a member can
 * have: the Owner's sections (Security, the Stable, Network, Links and Downloads, ...) are
 * never there, even if a grant names one. Nothing shows until the box has said what is
 * theirs (`grants` null, or `unknown`).
 * @param {{ id: string }[]} sections lib/sections.js SECTIONS
 * @param {{ admin?: boolean, grants?: object, unknown?: boolean } | null} access
 */
export function visibleSections(sections, access) {
  if (!isHeld(access)) return sections;
  if (!access.grants || access.unknown) return [];
  const granted = grantedSections(access.grants);
  return sections.filter((s) => !s.adminOnly && (OWN_SECTIONS.includes(s.id) || (MEMBER_SECTIONS.includes(s.id) && granted.includes(s.id))));
}

/** Whether a section may be opened by this session, right now. */
export function mayOpen(sections, access, id) {
  return visibleSections(sections, access).some((s) => s.id === id);
}

/**
 * The places Storage shows a held session, in order: their own folder (where Storage opens:
 * Documents, Pictures, ...), Shared, the shared spaces they are a member of, then each extra
 * folder. `personId` is the person's id on the box (their folder is People/<id>). `spaces` is
 * what the box says they are in ({ id: 'Spaces/<id>', name }): being a member is enough to open
 * and add to one, unless a folder grant names it and says less (castled grants.rs allows_for).
 * `files` is where a box with a storage root keeps them (lib/storage-root.js): the shared
 * folder and the person's own folder are those then.
 * @returns {{ id: string, name: string, mode: 'read' | 'write', kind: 'shared' | 'home' | 'space' | 'folder' }[]}
 */
export function storagePlaces(grants, personId = '', files = null, spaces = []) {
  const { storage } = cleanGrants(grants);
  const places = [];
  const home = files ? files.home : personId ? `${PEOPLE_PATH}/${personId}` : null;
  if (storage.home !== 'none' && home) places.push({ id: home, name: 'My files', mode: storage.home, kind: 'home' });
  if (storage.shared !== 'none') places.push({ id: files?.shared || SHARED_PATH, name: 'World', mode: storage.shared, kind: 'shared' });
  const same = (a, b) => a.toLowerCase() === b.toLowerCase();
  for (const space of spaces) {
    const said = storage.folders.find((f) => same(f.path, space.id));
    places.push({ id: space.id, name: space.name, mode: said ? said.mode : 'write', kind: 'space' });
  }
  for (const folder of storage.folders) {
    if (places.some((p) => p.id === folder.path || (p.kind === 'space' && same(p.id, folder.path)))) continue;
    places.push({ id: folder.path, name: folder.path.split('/').pop(), mode: folder.mode, kind: 'folder' });
  }
  return places;
}

/**
 * A folder's own rule ({ rule, add, change }), narrowed to what the person was given in the
 * place it is under. Read: nothing may be added or changed. Write: the folder's own rule,
 * deleting included, wherever it is opened from. `held` says which narrowing applied.
 */
export function ruleInPlace(rule, places, topId) {
  const place = (places || []).find((p) => p.id === topId);
  if (!place) return rule;
  if (place.mode === 'read') return { ...rule, add: false, change: false, held: 'read' };
  return rule;
}

export const HELD_WORDS = {
  read: 'You can look here. Adding and changing are not part of your access.',
};

/** A line for a list of people: "World: add · own folder · Theater, Calendar · Money24". */
export function grantsLine(grants, sections = [], apps = []) {
  const g = cleanGrants(grants);
  const parts = [];
  const words = { read: 'look', write: 'add' };
  if (g.storage.shared !== 'none') parts.push(`World: ${words[g.storage.shared]}`);
  if (g.storage.home !== 'none') parts.push(`own folder${g.storage.home === 'read' ? ' (look)' : ''}`);
  if (g.storage.folders.length) parts.push(`${g.storage.folders.length} more folder${g.storage.folders.length === 1 ? '' : 's'}`);
  const names = grantedSections(g)
    .filter((id) => id !== 'storage' && MEMBER_SECTIONS.includes(id))
    .map((id) => sections.find((s) => s.id === id)?.label || id);
  if (names.length) parts.push(names.join(', '));
  const appNames = grantedApps(g).map((id) => apps.find((a) => a.id === id)?.title || id);
  if (appNames.length) parts.push(appNames.join(', '));
  if (!parts.length) return 'Nothing yet';
  return parts.join(' · ');
}
