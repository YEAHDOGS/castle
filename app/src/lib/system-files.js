// System files: folders a drive keeps for itself ($RECYCLE.BIN, System Volume Information,
// found.000, LOST.DIR). The box marks them with the folder type "system"; they stay exactly
// where they are on the disk. Storage shows them apart, gathered under one "System files"
// folder at the top of the folder they are in, so nobody mistakes them for their own. That
// folder exists only here: its id names the real folder it was gathered from.

export const SYSTEM_GROUP = 'system-files:';
export const SYSTEM_NAME = 'System files';
/** What may be done in System files: look only. */
export const SYSTEM_RULE = Object.freeze({ rule: 'system', add: false, change: false });

export const isSystemGroup = (id) => typeof id === 'string' && id.startsWith(SYSTEM_GROUP);
/** The real folder a System files group was gathered from. */
export const groupParent = (id) => (isSystemGroup(id) ? id.slice(SYSTEM_GROUP.length) : '');

const isSystem = (node) => node?.kind === 'folder' && node.rule === 'system';

/** A folder's items with its system folders gathered into one System files folder. */
export function gatherSystem(items, parentId) {
  const system = items.filter(isSystem);
  if (!system.length) return items;
  const newest = Math.max(0, ...system.map((n) => n.modified || 0));
  const group = { id: SYSTEM_GROUP + parentId, parentId, name: SYSTEM_NAME, kind: 'folder', rule: 'system', group: true, count: system.length, size: 0, modified: newest, mime: '', starred: false, hidden: false };
  return [...items.filter((n) => !isSystem(n)), group];
}

/** What is inside a System files folder: the system folders alone. */
export const systemOnly = (items) => items.filter(isSystem);
