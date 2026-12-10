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
export const TILE_WORDS = { folder: 'FOLDER', backups: 'BACKUPS', shared: 'SHARED WITH EVERYONE' };

/**
 * `files` as the box sent it (or did not), made safe: ids are plain text or null, and
 * without a shared folder there is no storage root to speak of. `hidden` is the folders of
 * the eight this person hid from My Drive's top, in the usual order.
 * @returns {{ home: string|null, shared: string, private: string|null, hidden: string[] } | null}
 */
export function cleanFiles(raw) {
  if (!raw || typeof raw !== 'object') return null;
  const id = (v) => (typeof v === 'string' && v.length > 0 && v.length <= 512 ? v : null);
  const shared = id(raw.shared);
  if (!shared) return null;
  return { home: id(raw.home), shared, private: id(raw.private), hidden: cleanHidden(raw.hidden) };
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

/**
 * Which rail row is lit for a trail in My Drive: 'private' inside the Private space,
 * 'shared' inside the shared folder, otherwise 'drive'.
 */
export function railFor(files, trail) {
  const first = trail?.[1]?.id;
  if (!files || !first) return 'drive';
  if (files.private && first === files.private) return 'private';
  if (first === files.shared) return 'shared';
  return 'drive';
}

/** The disk path to show under a tile: as it is, or '' when the box gave none. */
export function placeOf(node) {
  return typeof node?.place === 'string' ? node.place : '';
}
