// The storage root (castled/src/storage.rs): on a box where the Owner chose one, everyone's
// files live under it, apart from the vault. My Drive's top is then a fixed set of tiles: the
// person's eight folders (user/<name>/Documents, Music, ...) and the castle's shared folder,
// each saying where it really is on the disk. The person's encrypted Private space stays in
// the vault (People/<id>) and is opened from its own row in Storage's rail.
//
// The box says where those are in `/me` as `files: { home, shared, private }` (ids), and
// nothing on a box without a storage root.

/** The eight folders every person has, and the shared folder has, in the order shown. */
export const FOLDERS = ['Documents', 'Music', 'Videos', 'Pictures', 'Games', 'Projects', 'Downloads', 'Backups'];

/** What kinds of tile the box marks: an ordinary folder, Backups, and Shared. */
const TILES = ['folder', 'backups', 'shared'];

/** The small line under a tile's name. */
export const TILE_WORDS = { folder: 'FOLDER', backups: 'BACKUPS', shared: 'SHARING' };

/** An id as the box sent it: plain text of a sane length, or null. */
const cleanId = (v) => (typeof v === 'string' && v.length > 0 && v.length <= 512 ? v : null);

/** How many shared spaces get a row of their own in the rail. */
const MAX_SPACES = 50;

/**
 * `files` as the box sent it (or did not), made safe: ids are plain text or null, and
 * without a shared folder there is no storage root to speak of. `hidden` is the folders of
 * the eight this person hid from My Drive's top, in the usual order. `spaces` is the shared
 * spaces the box says this person is a member of (`Spaces/<id>`, each once). `backups` is
 * their Backups folder.
 * @returns {{ home: string|null, shared: string, private: string|null, backups: string|null, hidden: string[], spaces: { id: string, name: string }[] } | null}
 */
export function cleanFiles(raw) {
  if (!raw || typeof raw !== 'object') return null;
  const shared = cleanId(raw.shared);
  if (!shared) return null;
  const home = cleanId(raw.home);
  const backups = cleanId(raw.backups) || (home ? `${home}/Backups` : null);
  return { home, shared, private: cleanId(raw.private), backups, hidden: cleanHidden(raw.hidden), spaces: cleanSpaces(raw.spaces) };
}

/** The shared spaces as the box sent them: `Spaces/<one name>` ids with a name, each once. */
export function cleanSpaces(raw) {
  if (!Array.isArray(raw)) return [];
  const out = [];
  for (const s of raw) {
    const id = cleanId(s?.id);
    if (!id || !/^Spaces\/[^/]+$/.test(id) || out.some((o) => o.id === id)) continue;
    const name = typeof s.name === 'string' && s.name.trim() ? s.name.trim().slice(0, 80) : id.slice('Spaces/'.length);
    out.push({ id, name });
    if (out.length >= MAX_SPACES) break;
  }
  return out;
}

/** The hidden folders as the box sent them: only names of the eight, each once, in order. */
export function cleanHidden(raw) {
  return Array.isArray(raw) ? FOLDERS.filter((f) => raw.includes(f)) : [];
}

/** Whether a tile may be hidden from My Drive's top: one of the eight, never Shared. */
export function canHide(node) {
  const tile = tileOf(node);
  return (tile === 'folder' || tile === 'backups') && FOLDERS.includes(node.name);
}

/** The kind of tile a node is at My Drive's top ('folder', 'backups', 'shared'), or null. */
export function tileOf(node) {
  return TILES.includes(node?.tile) ? node.tile : null;
}

/**
 * Where a tile sits at My Drive's top, whatever the sort: the eight folders in their order,
 * then Shared. Anything that is not a tile has no place in that order (-1).
 */
export function tileRank(node) {
  const tile = tileOf(node);
  if (!tile) return -1;
  if (tile === 'shared') return FOLDERS.length;
  const at = FOLDERS.indexOf(node.name);
  return at < 0 ? FOLDERS.length - 1 : at;
}

/** The rail row of one shared space. */
export const SPACE_ROW = 'space:';

/**
 * Which rail row is lit for a trail in My Drive: 'private' inside the Private space,
 * 'shared' inside the shared folder, 'backups' inside the person's Backups, `space:<id>`
 * inside one of their shared spaces, otherwise 'drive'.
 */
export function railFor(files, trail) {
  const first = trail?.[1]?.id;
  if (!files || !first) return 'drive';
  if (files.private && first === files.private) return 'private';
  if (first === files.shared) return 'shared';
  if (files.backups && first === files.backups) return 'backups';
  if ((files.spaces || []).some((s) => s.id === first)) return SPACE_ROW + first;
  return 'drive';
}

/**
 * Shared, in one place (the owner's "its own page of consolidated shared files"): the
 * castle's shared folder, then each shared space this person is in, then what they shared by
 * link, then anything else marked shared. Only what `nodes` (what the box let this person
 * see) holds is shown: a space or a link to something they cannot open is left out. Each
 * keeps its id, so opening one goes where it always went; `sharedAs` says why it is here.
 * @param {object[]} nodes everything this person may open (adapter.all())
 * @param {{ shared?: string|null, spaces?: { id: string, name: string }[], links?: string[] }} where
 */
export function sharedItems(nodes, { shared = null, spaces = [], links = [] } = {}) {
  const live = new Map();
  for (const n of nodes || []) if (n && !n.trashed && !live.has(n.id)) live.set(n.id, n);
  const out = [];
  const seen = new Set();
  const add = (node, sharedAs, extra = {}) => {
    if (!node || seen.has(node.id)) return;
    seen.add(node.id);
    out.push({ ...node, ...extra, shared: true, sharedAs });
  };
  if (shared) add(live.get(shared), 'folder', { name: 'World', tile: 'shared', where: 'Members of this Castle' });
  for (const s of spaces) add(live.get(s.id), 'space', { name: s.name, where: 'Selected members only' });
  for (const id of links) add(live.get(id), 'link', { where: 'Anyone with the link' });
  for (const n of live.values()) if (n.shared) add(n, 'marked');
  return out;
}

/** The order of the Shared page: the shared folder, the spaces, the links, the rest. */
export function sharedRank(node) {
  return { folder: 0, space: 1, link: 2, marked: 3 }[node?.sharedAs] ?? -1;
}

/** The disk path to show under a tile: as it is, or '' when the box gave none. */
export function placeOf(node) {
  return typeof node?.place === 'string' ? node.place : '';
}
