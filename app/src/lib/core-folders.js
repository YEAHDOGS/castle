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

// Keep the grid quiet except where identical names need a second line.
export function distinguishNames(items) {
  const counts = new Map();
  const labels = { mine: 'My files', fast: 'Core', private: 'Private', common: 'Shared vault', shared: 'Shared' };
  for (const item of items) counts.set(item.name, (counts.get(item.name) || 0) + 1);
  for (const item of items) {
    if (counts.get(item.name) > 1) item.where = labels[sourceOf(item.id)] || 'Personal';
  }
}

export function moveTargets(ids, folders) {
  const sources = new Set(ids.map(sourceOf));
  return folders.filter((folder) => sources.size === 1 && sources.has(sourceOf(folder.id)));
}
