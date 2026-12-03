// What was dropped on the app, or picked with "Upload folder", as files with the path they
// had under what was dropped: a dropped folder "Trip" holding "day 1/beach.jpg" gives
// { file, path: 'Trip/day 1/beach.jpg' }; a loose file gives { file, path: 'beach.jpg' }.
// The store makes the folders on the box first (planFolders), then sends each file into its
// own (lib/store.svelte.js, uploadItems).

/** Whether a drag is carrying files or folders from the computer (not text or a link). */
export const carriesFiles = (dataTransfer) => !!dataTransfer && [...(dataTransfer.types || [])].includes('Files');

/**
 * Reads a drop. The entries must be taken while the drop event is still being handled, so
 * this is called right away; walking into the folders happens after.
 */
export function readDrop(dataTransfer) {
  const entries = [];
  const loose = [];
  for (const item of dataTransfer?.items || []) {
    if (item.kind !== 'file') continue;
    const entry = item.webkitGetAsEntry?.();
    if (entry) entries.push(entry);
    else {
      const file = item.getAsFile();
      if (file) loose.push({ file, path: file.name });
    }
  }
  // A browser without entries still gives the files themselves (folders are left out).
  if (!entries.length && !loose.length) {
    for (const file of dataTransfer?.files || []) loose.push({ file, path: file.name });
  }
  return Promise.all(entries.map((e) => walk(e, ''))).then((found) => [...loose, ...found.flat()]);
}

async function walk(entry, under) {
  const path = under ? `${under}/${entry.name}` : entry.name;
  if (entry.isFile) {
    const file = await new Promise((ok, fail) => entry.file(ok, fail));
    return [{ file, path }];
  }
  if (!entry.isDirectory) return [];
  const reader = entry.createReader();
  const children = [];
  // A folder is read a part at a time (about 100 entries) until a read comes back empty.
  for (;;) {
    const part = await new Promise((ok, fail) => reader.readEntries(ok, fail));
    if (!part.length) break;
    children.push(...part);
  }
  const inside = [];
  for (const child of children) inside.push(...(await walk(child, path)));
  // An empty folder still comes over as a folder.
  return inside.length ? inside : [{ file: null, path }];
}

/** Files picked with a file input; "Upload folder" gives each its path in the folder. */
export function fromPicked(fileList) {
  return [...(fileList || [])].map((file) => ({ file, path: file.webkitRelativePath || file.name }));
}

/** The folder part of a path: 'Trip/day 1/beach.jpg' → 'Trip/day 1'; 'beach.jpg' → ''. */
export function folderOf(path) {
  const cut = path.lastIndexOf('/');
  return cut < 0 ? '' : path.slice(0, cut);
}

/** Every folder the items need, each after the one it is in. An empty folder item is one too. */
export function planFolders(items) {
  const all = new Set();
  for (const item of items) {
    const dir = item.file ? folderOf(item.path) : item.path;
    const parts = dir.split('/').filter(Boolean);
    for (let i = 1; i <= parts.length; i++) all.add(parts.slice(0, i).join('/'));
  }
  return [...all].sort((a, b) => a.split('/').length - b.split('/').length || a.localeCompare(b));
}

/**
 * What a set of items is called in the transfer list and history: the folder's name when one
 * folder was dropped, else "3 files" or "2 folders and 5 files", or the file's own name.
 */
export function batchName(items) {
  const tops = new Set(items.map((i) => i.path.split('/')[0]));
  const folders = [...tops].filter((t) => items.some((i) => i.path.startsWith(`${t}/`) || (!i.file && i.path === t)));
  const files = items.filter((i) => i.file && !i.path.includes('/')).length;
  if (folders.length === 1 && !files) return folders[0];
  if (!folders.length) return files === 1 ? items[0].path : `${files} files`;
  const f = (n, word) => `${n} ${word}${n === 1 ? '' : 's'}`;
  return files ? `${f(folders.length, 'folder')} and ${f(files, 'file')}` : f(folders.length, 'folder');
}
