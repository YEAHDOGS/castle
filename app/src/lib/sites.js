// Sites: websites the box serves from folders in the vault (castled/src/sites.rs). Plain
// rules here, so they can be tested with node --test.

/**
 * Where a site answers, as this device would open it: the box's own name (the one this
 * device reaches it by) with the site's port. The box itself may listen on every address
 * (0.0.0.0), which no browser can open.
 * @param {string} boxUrl the address this device uses for the box
 * @param {number} port the site's port
 * @returns {string} '' when the box address is not known
 */
export function siteAddress(boxUrl, port) {
  if (!boxUrl || !Number.isInteger(port) || port < 1 || port > 65535) return '';
  try {
    const url = new URL(boxUrl);
    return `http://${url.hostname.includes(':') && !url.hostname.startsWith('[') ? `[${url.hostname}]` : url.hostname}:${port}/`;
  } catch {
    return '';
  }
}

/** A folder as the box takes it: no slashes at either end, '\' turned to '/'. */
export function cleanFolder(folder) {
  const raw = String(folder || '').trim().replaceAll('\\', '/');
  let start = 0;
  let end = raw.length;
  while (start < end && raw.charCodeAt(start) === 47) start += 1;
  while (end > start && raw.charCodeAt(end - 1) === 47) end -= 1;
  return raw.slice(start, end);
}

/** What a site is doing, in a word. */
export function siteState(site) {
  if (!site.on) return { word: 'OFF', tone: 'faint' };
  if (site.running) return { word: 'ANSWERING', tone: 'good' };
  return { word: 'NOT ANSWERING', tone: 'bad' };
}

/** "3 min ago", from a time in milliseconds. */
export function ago(at, now = Date.now()) {
  if (!at) return 'never';
  const s = Math.max(0, Math.round((now - at) / 1000));
  if (s < 60) return 'just now';
  const m = Math.round(s / 60);
  if (m < 60) return `${m} min ago`;
  const h = Math.round(m / 60);
  if (h < 48) return `${h} h ago`;
  return `${Math.round(h / 24)} days ago`;
}
