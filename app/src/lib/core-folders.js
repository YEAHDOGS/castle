export const categories = ['Documents', 'Games', 'Music', 'Pictures'];

export function categoryOf(id) {
  return id.split('/')[0].slice('core:'.length);
}

export function sourceOf(id) {
  return id.split('/')[1];
}

// Source tags are never a level in the visible trail.
export function categoryParent(id) {
  const parts = id.split('/');
  if (parts.length < 3) return null;
  return parts.length === 3 ? parts[0] : parts.slice(0, -1).join('/');
}

export function moveTargets(ids, folders) {
  const sources = new Set(ids.map(sourceOf));
  return folders.filter((folder) => sources.size === 1 && sources.has(sourceOf(folder.id)));
}
