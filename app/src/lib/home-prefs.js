// Home, as each person set it up: what their Home page shows, in what order, and how much.
// One set per account on one castle (the box's address and the person's id together), kept in
// this device's own storage and never under a shared name: a second person signing in on the
// same browser starts from the defaults, not from the first person's choices.
//
// Nothing here is a secret, and nothing here is anyone's files: only switches, an order, and
// the names of the albums a person picked for Memories. Even so it is forgotten when they sign
// out or the account changes (clearHomePrefs), since album names are theirs.
//
// Personal things on Home (a banner of their own photo, Memories, their own activity) are
// shown only when shouldShowPersonalHomeContent says so: never on a TV, never in Presentation
// Mode, and never before the person said yes. Everything else gets the neutral artwork.

const KEY_PREFIX = 'castle-home-prefs-v1:';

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
  sectionOrder: HOME_SECTIONS,
  density: 'standard',
  presentationMode: false,
});

const fresh = () => ({ ...HOME_DEFAULTS, memoriesAlbums: [], sectionOrder: [...HOME_SECTIONS] });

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
  return `${KEY_PREFIX}${encodeURIComponent(box)}|${encodeURIComponent(person)}`;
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

function cleanAlbums(given) {
  const albums = [];
  for (const item of Array.isArray(given) ? given : []) {
    if (typeof item !== 'string') continue;
    const name = item.trim();
    if (!name || name.length > MAX_ALBUM_CHARS || albums.includes(name)) continue;
    albums.push(name);
    if (albums.length >= MAX_ALBUMS) break;
  }
  return albums;
}

/** Whatever was kept or passed in, as a whole set of Home preferences: unknown things dropped, wrong ones replaced by the default. */
export function sanitizeHomePrefs(raw) {
  const given = raw && typeof raw === 'object' && !Array.isArray(raw) ? raw : {};
  const flag = (name) => (typeof given[name] === 'boolean' ? given[name] : HOME_DEFAULTS[name]);
  return {
    showBanner: flag('showBanner'),
    showMemories: flag('showMemories'),
    memoriesAlbums: cleanAlbums(given.memoriesAlbums),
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
    return sanitizeHomePrefs(JSON.parse(store.getItem(key)));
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
    const had = store.getItem(key) !== null;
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
      if (typeof key === 'string' && key.startsWith(KEY_PREFIX)) keys.push(key);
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
  const personal = shouldShowPersonalHomeContent({ tvMode, presentationMode: home.presentationMode, optedIn: home.showBanner && home.showMemories, authorized });
  return personal ? 'personal' : 'neutral';
}

/**
 * The sections Home shows right now, in the person's order: the ones they turned off left
 * out, and the personal ones left out wherever shouldShowPersonalHomeContent says no.
 */
export function visibleHomeSections(prefs, { tvMode, authorized } = {}) {
  const home = sanitizeHomePrefs(prefs);
  const on = { banner: home.showBanner, memories: home.showMemories, activity: home.showActivity };
  return home.sectionOrder.filter((id) => {
    if (on[id] === false) return false;
    if (!PERSONAL_SECTIONS.includes(id)) return true;
    return shouldShowPersonalHomeContent({ tvMode, presentationMode: home.presentationMode, optedIn: on[id] === true, authorized });
  });
}
