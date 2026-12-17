import { cleanFiles } from './storage-root.js';
import { cleanGrants, sameGrants } from './grants.js';
import { homeDigest } from './home-prefs.js';

// Home doesn't use a theater, shared, host, bucket, or encrypted vault library.
// The user's Pictures directory is only available on boxes with a storage root.
const safeName = (name) => typeof name === 'string' && !!name.trim() && !/^[.]|[\\/:\u0000-\u001f\u007f\u202a-\u202e\u2066-\u2069]/.test(name);
export const photoType = (mime) => /^image\/(jpeg|png|webp|avif)$/i.test(mime);

export function verifiedHome(access, me, files) {
  const id = access?.person?.id;
  if (!id || access.unknown || me?.person?.id !== id || typeof me.admin !== 'boolean' ||
      me.admin !== access.admin || me.door !== access.door || (me.castle || '') !== access.castle ||
      (!me.admin && !me.grants) || !sameGrants(access.grants, me.grants)) return null;
  const current = cleanFiles(me.files);
  const home = current?.home;
  if (home !== files?.home || current?.private !== files?.private) return null;
  const grants = cleanGrants(me.grants);
  const allowed = me.admin || (grants.apps.includes('storage') && grants.storage.home !== 'none');
  const personal = allowed && home?.startsWith('user/') && safeName(home.slice(5)) && current.private === 'People/' + id;
  return { pictures: personal ? home + '/Pictures' : '' };
}

export function pictureChoices(nodes, parent, key, allowAlbums) {
  const photos = [];
  const albums = [];
  const folder = homeDigest(key, parent);
  for (const n of Array.isArray(nodes) ? nodes : []) {
    if (!safeName(n?.name) || n.parentId !== parent || n.id !== parent + '/' + n.name ||
        n.trashed !== false || n.shared !== false || n.tile) continue;
    if (allowAlbums && n.kind === 'folder') {
      albums.push({ id: n.id, name: n.name, token: homeDigest(key, n.id) });
    } else if (n.kind === 'file' && photoType(n.mime) && Number.isSafeInteger(n.modified) &&
        n.modified > 0 && Number.isSafeInteger(n.size) && n.size > 0) {
      photos.push({ id: n.id, name: n.name, size: n.size, token: folder + ':' + homeDigest(key, n.id, n.size, n.modified) });
    }
  }
  return { photos, albums };
}

// Resolve approvals against current listings. An album selection is a snapshot.
// New files, replacements and files now marked shared need a new choice.
export async function approvedPictures(box, root, key, tokens, signal) {
  if (signal.aborted || !root || !key || !tokens.length) return [];
  const folder = tokens[0].split(':')[0];
  let { photos, albums } = pictureChoices(await box.listChildren(root), root, key, true);
  if (signal.aborted) return [];
  if (folder !== homeDigest(key, root)) {
    const album = albums.find((a) => a.token === folder);
    if (!album) return [];
    photos = pictureChoices(await box.listChildren(album.id), album.id, key, false).photos;
  }
  const available = new Map(photos.map((p) => [p.token, p]));
  return signal.aborted ? [] : tokens.map((token) => available.get(token)).filter(Boolean);
}
