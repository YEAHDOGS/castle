// Home, as each person set it up: what their Home page shows, in what order, and how much.
// One set per account on one castle (the box's address and the person's id together), kept in
// this device's own storage and never under a shared name: a second person signing in on the
// same browser starts from the defaults, not from the first person's choices.
//
// Keep only account-scoped hashes for picture selections. Never write names, paths,
// image bytes, object URLs or activity to device storage.
import { Sha256 } from './hashing.js';

const LEGACY_PREFIX = 'castle-home-prefs-v1:';
const KEY_PREFIX = 'castle-home-prefs-v2:';

export function homeDigest(...parts) {
  const hash = new Sha256();
  hash.update(new TextEncoder().encode(JSON.stringify(parts)));
  return hash.hex();
}

/** Home's sections, in the order a new account sees them. */
export const HOME_SECTIONS = Object.freeze(['banner', 'memories', 'activity', 'folders', 'recent']);
/** The sections that show something of the person's own, hidden wherever others can look on. */
export const PERSONAL_SECTIONS = Object.freeze(['memories', 'activity']);
export const DENSITIES = Object.freeze(['simple', 'standard', 'advanced']);
export const MAX_ALBUMS = 50;
export const MAX_ALBUM_CHARS = 300;

/** What a new account gets. Memories is off until the person turns it on: it shows their photos. */
export const HOME_DEFAULTS = Object.freeze({
  showBanner: true,
  showMemories: false,
  memoriesAlbums: Object.freeze([]),
  showActivity: true,
  tileOrder: Object.freeze([]),
  hiddenTiles: Object.freeze([]),
  sectionOrder: HOME_SECTIONS,
  density: 'standard',
  presentationMode: false,
});

const fresh = () => sanitizeHomePrefs(null);

function storageOf(given) {
  if (given) return given;
  try {
    return typeof localStorage === 'undefined' ? null : localStorage;
  } catch {
    return null; // storage blocked
  }
}

function trimTrailingSlashes(value) {
  let end = value.length;
  while (end > 0 && value.charCodeAt(end - 1) === 47) end -= 1;
  return value.slice(0, end);
}

/** A box's address as one account key part: no spaces, no trailing slash, host in lowercase. */
function cleanBox(boxUrl) {
  if (typeof boxUrl !== 'string') return '';
  const text = trimTrailingSlashes(boxUrl.trim());
  if (!text) return '';
  try {
    const url = new URL(text);
    return `${url.protocol}//${url.host.toLowerCase()}${trimTrailingSlashes(url.pathname)}`;
  } catch {
    return text;
  }
}

/**
 * The storage key of one account's Home on one castle, or '' when either half is missing.
 * With no key nothing is read and nothing is kept: there is no "everyone" set to fall back to.
 */
export function homePrefsKey(boxUrl, personId) {
  const box = cleanBox(boxUrl);
  const person = typeof personId === 'string' ? personId.trim() : '';
  if (!box || !person) return '';
  return `${KEY_PREFIX}${homeDigest(box, person)}`;
}

function legacyKey(boxUrl, personId) {
  return LEGACY_PREFIX + encodeURIComponent(cleanBox(boxUrl)) + '|' + encodeURIComponent(personId.trim());
}

function cleanOrder(given) {
  const order = [];
  for (const id of Array.isArray(given) ? given : []) {
    if (HOME_SECTIONS.includes(id) && !order.includes(id)) order.push(id);
  }
  // A section this list did not know (added since it was saved) goes where a new account has it.
  for (const id of HOME_SECTIONS) if (!order.includes(id)) order.push(id);
  return order;
}

// Each selection contains only a folder digest and the digest of one file revision.
function uniqueIds(given, pattern, limit) {
  const ids = new Set();
  for (const id of Array.isArray(given) ? given : []) {
    if (typeof id === 'string' && pattern.test(id)) ids.add(id);
    if (ids.size >= limit) break;
  }
  return [...ids];
}

const tileIds = (given) => uniqueIds(given, /^[a-z]{1,24}$/, 64);

export function homeTiles(available, prefs, includeHidden = false) {
  const { tileOrder, hiddenTiles } = sanitizeHomePrefs(prefs);
  const tiles = new Map(available.map((tile) => [tile.id, tile]));
  return [...new Set([...tileOrder, ...tiles.keys()])]
    .filter((id) => tiles.has(id) && (includeHidden || !hiddenTiles.includes(id)))
    .map((id) => tiles.get(id));
}

/** Whatever was kept or passed in, as a whole set of Home preferences: unknown things dropped, wrong ones replaced by the default. */
export function sanitizeHomePrefs(raw) {
  const given = raw && typeof raw === 'object' && !Array.isArray(raw) ? raw : {};
  const flag = (name) => (typeof given[name] === 'boolean' ? given[name] : HOME_DEFAULTS[name]);
  return {
    showBanner: flag('showBanner'),
    showMemories: flag('showMemories'),
    memoriesAlbums: uniqueIds(given.memoriesAlbums, /^[a-f0-9]{64}:[a-f0-9]{64}$/, MAX_ALBUMS),
    tileOrder: tileIds(given.tileOrder),
    hiddenTiles: tileIds(given.hiddenTiles),
    showActivity: flag('showActivity'),
    sectionOrder: cleanOrder(given.sectionOrder),
    density: DENSITIES.includes(given.density) ? given.density : HOME_DEFAULTS.density,
    presentationMode: flag('presentationMode'),
  };
}

/** This account's Home on this castle. The defaults when nothing was kept, or no account is given. */
export function loadHomePrefs(boxUrl, personId, storage) {
  const key = homePrefsKey(boxUrl, personId);
  const store = storageOf(storage);
  if (!key || !store) return fresh();
  try {
    // Older builds could store clear-text album names. Keep safe layout choices only.
    const old = legacyKey(boxUrl, personId);
    const legacy = store.getItem(old);
    if (legacy !== null) store.removeItem(old);
    const saved = store.getItem(key);
    if (saved === null && legacy !== null) {
      const migrated = sanitizeHomePrefs({ ...JSON.parse(legacy), showMemories: false, memoriesAlbums: [] });
      store.setItem(key, JSON.stringify(migrated));
      return migrated;
    }
    return sanitizeHomePrefs(JSON.parse(saved));
  } catch {
    return fresh();
  }
}

/**
 * Changes some of this account's Home (`patch`: only the fields to change) and keeps the whole
 * set. Answers what Home is now. With no account, or storage blocked, nothing is kept and the
 * answer is the defaults with the patch applied: it lasts for this visit only.
 */
export function saveHomePrefs(boxUrl, personId, patch, storage) {
  const key = homePrefsKey(boxUrl, personId);
  const store = storageOf(storage);
  const change = patch && typeof patch === 'object' && !Array.isArray(patch) ? patch : {};
  const next = sanitizeHomePrefs({ ...loadHomePrefs(boxUrl, personId, store), ...change });
  if (!key || !store) return next;
  try {
    store.setItem(key, JSON.stringify(next));
  } catch {
    /* storage full or blocked: the change lasts for this visit only */
  }
  return next;
}

/** Forgets this account's Home on this castle: at sign-out, and when the account changes. */
export function clearHomePrefs(boxUrl, personId, storage) {
  const key = homePrefsKey(boxUrl, personId);
  const store = storageOf(storage);
  if (!key || !store) return false;
  try {
    const old = legacyKey(boxUrl, personId);
    const had = store.getItem(key) !== null || store.getItem(old) !== null;
    store.removeItem(old);
    store.removeItem(key);
    return had;
  } catch {
    return false;
  }
}

/** Forgets every account's Home kept on this device (a device being handed on). Answers how many. */
export function clearAllHomePrefs(storage) {
  const store = storageOf(storage);
  if (!store) return 0;
  try {
    const keys = [];
    for (let i = 0; i < store.length; i += 1) {
      const key = store.key(i);
      if (typeof key === 'string' && (key.startsWith(KEY_PREFIX) || key.startsWith(LEGACY_PREFIX))) keys.push(key);
    }
    for (const key of keys) store.removeItem(key);
    return keys.length;
  } catch {
    return 0;
  }
}

/**
 * Whether Home may show something of the person's own (their photo as the banner, Memories,
 * their own activity). Only when all four are plainly so: it is not a TV, Presentation Mode
 * is off, the person turned it on, and the box let this session see it. Anything missing,
 * unknown or of the wrong kind is a no, and Home shows the neutral artwork instead.
 * @param {{ tvMode?: boolean, presentationMode?: boolean, optedIn?: boolean, authorized?: boolean }} [about]
 */
export function shouldShowPersonalHomeContent(about) {
  const { tvMode, presentationMode, optedIn, authorized } = about && typeof about === 'object' ? about : {};
  return tvMode === false && presentationMode === false && optedIn === true && authorized === true;
}

/** Which banner Home shows: 'personal' (their own picture) only when allowed, else 'neutral'. */
export function homeArtwork(prefs, { tvMode, authorized } = {}) {
  const home = sanitizeHomePrefs(prefs);
  const personal = shouldShowPersonalHomeContent({ tvMode, presentationMode: home.presentationMode, optedIn: home.showBanner && home.showMemories && home.memoriesAlbums.length > 0, authorized });
  return personal ? 'personal' : 'neutral';
}

/**
 * The sections Home shows right now, in the person's order: the ones they turned off left
 * out, and the personal ones left out wherever shouldShowPersonalHomeContent says no.
 */
export function visibleHomeSections(prefs, { tvMode, authorized } = {}) {
  const home = sanitizeHomePrefs(prefs);
  const on = { banner: home.showBanner, memories: home.showBanner && home.showMemories && home.memoriesAlbums.length > 0, activity: home.showActivity };
  return home.sectionOrder.filter((id) => {
    if (on[id] === false) return false;
    if (!PERSONAL_SECTIONS.includes(id)) return true;
    return shouldShowPersonalHomeContent({ tvMode, presentationMode: home.presentationMode, optedIn: on[id] === true, authorized });
  });
}
