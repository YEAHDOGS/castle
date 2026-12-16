export const categories = [
  'Documents',
  'Music',
  'Photos',
  'Videos',
  'Projects',
  'Games',
  'Devices',
  'Downloads',
  'App Data',
];

export const PERSONAL_ONLY_CATEGORIES = new Set(['App Data']);

export function isPersonalOnly(category) {
  return PERSONAL_ONLY_CATEGORIES.has(category);
}

/** Physical folder name on disk: Photos aliases Pictures so existing data never breaks or duplicates. */
export function physicalCategory(category) {
  return category === 'Photos' ? 'Pictures' : category;
}

/** Two names for one category: Photos and Pictures are the same folder. */
export function sameCategory(a, b) {
  return physicalCategory(a) === physicalCategory(b);
}

/** The folder in `nodes` that holds a category: the one with its own name first, then its other name. */
export function categoryFolder(nodes, category) {
  const folders = (nodes || []).filter((n) => n.kind === 'folder');
  return folders.find((n) => n.name === category) || folders.find((n) => sameCategory(n.name, category)) || null;
}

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
  return folders.filter((folder) => {
    if (sources.size !== 1 || !sources.has(sourceOf(folder.id))) return false;
    const src = sourceOf(folder.id);
    if ((src === 'shared' || src === 'common') && isPersonalOnly(categoryOf(folder.id))) return false;
    return true;
  });
}
