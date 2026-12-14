// Where the entry page (door-entry.js) goes once this device is in: `next` comes from the
// page's own address, so anyone's link can set it. Only this castle's own page, or an app's
// front page: an app's inner pages (/apps/money24/export?all=1) are opened from inside, never
// by a link that signs the person in on the way.

const APP_NAME = /^[A-Za-z0-9._-]+$/;

/** The address to open after signing in at /<castle>/enter, or null when `next` is not one. */
export function entryNext(castle, next, origin) {
  let url;
  try {
    url = new URL(next || `/${castle}/`, origin);
  } catch {
    return null;
  }
  if (url.origin !== origin) return null;
  const path = url.pathname;
  if (path === `/${castle}` || path === `/${castle}/`) return `${origin}/${castle}/${url.search}${url.hash}`;
  const apps = `/${castle}/apps/`;
  if (!path.startsWith(apps)) return null;
  const app = path.slice(apps.length).replace(/\/$/, '');
  return APP_NAME.test(app) && app !== '.' && app !== '..' ? `${origin}${apps}${app}/` : null;
}
