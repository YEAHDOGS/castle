// The file whose Convert is open (components/ConvertDialog.svelte), from any menu that has one.

import { store } from '../store.svelte.js';
import { isBucketId } from '../bucket.js';
import { convertible } from './rules.js';

class Converting {
  /** The file, or null. */
  node = $state(null);
}

export const converting = new Converting();

/** Whether a file's menu shows Convert: a kind it knows, on a box, and never in a bucket. */
export function canConvert(node) {
  return typeof store.adapter.convertLook === 'function' && !store.isTrash && !isBucketId(node?.id) && convertible(node);
}

export function openConvert(node) {
  converting.node = { id: node.id, name: node.name, size: node.size };
}
