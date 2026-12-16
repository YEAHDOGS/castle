// Signs an app page's calls with this device's key (castled/src/door/devices.rs).
//
// A castle's box takes no call through castle.dogs.red without `Castle-Proof`. The Castle
// app's own pages sign theirs (app/src/lib/device-key.js). An app behind the door (Money24)
// is somebody else's pages: its links, forms, pictures and scripts are plain browser
// requests that cannot carry a signature. This service worker, registered for one castle's
// own path by castle.dogs.red's entry page, adds it.
//
// It is served only for castles whose pages may run on castle.dogs.red (never a self-hosted
// box's: accounts/lib/routes.js), at /<castle>/device-worker.js, so its reach is that castle
// and no other. scripts/build-site.mjs puts device-key.js in front of this file to make the
// one script a browser loads: `doorFetch` comes from there.

/** The castle's own old member page asks these with nothing but its cookie. */
const MEMBER_PAGE = ['/me', '/signout', '/api/v1/list', '/api/v1/file', '/api/v1/thumb', '/api/v1/upload', '/api/v1/folder'];

/** The app a path under /<castle> belongs to ('money24' for /apps/money24/... and its approval), or ''. */
export function appOf(path) {
  const page = /^\/apps\/([^/?#]+)(?:\/|$)/.exec(path);
  if (page) return page[1];
  const approval = /^\/api\/v1\/apps\/([^/?#]+)\/approval$/.exec(path);
  return approval ? approval[1] : '';
}

/**
 * Whose page made a request, from the page's address: { castle: true } for one of the
 * castle's own pages, { app: name } for a page of an app behind the door, null for anything
 * else (another site, another castle, no page at all).
 */
export function clientOf(root, address) {
  let path;
  try {
    const url = new URL(address);
    path = decodeURIComponent(url.pathname);
  } catch {
    return null;
  }
  if (!path.startsWith(`${root}/`)) return null;
  const rest = path.slice(root.length);
  if (/^\/apps(?:[/?#]|$)/i.test(rest)) {
    const app = appOf(rest);
    return app ? { app } : null;
  }
  return { castle: true };
}

/**
 * Whether a request under the castle is one this worker signs. `path` is the address after
 * /<castle>; `signed`: it carries a proof or a bearer session already (the Castle app's own
 * calls); `client`: whose page made it (`clientOf`); `navigate`: the browser is opening a page.
 *
 * - The member page's calls (its files): only for the castle's own pages. An app behind the
 *   door is somebody else's pages: it never reaches the person's files this way.
 * - An app's own paths: for the castle's pages, and for that app's own pages. A page of
 *   another app, or of another site (a picture, a form), gets nothing signed. Opening an
 *   app's page (a navigation, GET or HEAD) is signed when it was opened from this castle's
 *   own page or that app's own page (`fromHere`, from the referrer: `openedFrom`), or when it
 *   is the app's front page (/apps/<app> or /apps/<app>/): another site's link, another
 *   castle's page or another app's can open an app, never one of its inner pages
 *   (/apps/money24/export?all=1) as the person.
 */
export function signs(path, method, { signed = false, client = null, navigate = false, fromHere = false } = {}) {
  if (signed) return false;
  const app = appOf(path);
  if (!app && !MEMBER_PAGE.includes(path)) return false;
  if (client?.castle) return true;
  if (!app) return false;
  if (client?.app === app) return true;
  if (!navigate || (method !== 'GET' && method !== 'HEAD')) return false;
  return fromHere || /^\/apps\/[^/?#]+\/?$/.test(path);
}

/**
 * Whether a navigation to `path` (under /<castle>) was opened from this castle's own page or
 * from the same app's own page, by its referrer: castle.dogs.red is one origin for every
 * castle, so the origin alone says nothing.
 */
export function openedFrom(root, referrer, path, origin) {
  try {
    if (!referrer || new URL(referrer).origin !== origin) return false;
  } catch {
    return false;
  }
  const from = clientOf(root, referrer);
  if (from?.castle) return true;
  const app = appOf(path);
  return !!app && from?.app === app;
}

if (typeof ServiceWorkerGlobalScope !== 'undefined' && self instanceof ServiceWorkerGlobalScope) {
  const base = self.registration.scope.replace(/\/$/, '');
  const root = new URL(base).pathname;
  self.addEventListener('install', () => self.skipWaiting());
  self.addEventListener('activate', (event) => event.waitUntil(self.clients.claim()));
  self.addEventListener('fetch', (event) => {
    const request = event.request;
    const url = new URL(request.url);
    if (url.origin !== self.location.origin || !url.pathname.startsWith(`${root}/`)) return;
    const path = url.pathname.slice(root.length);
    const signed = request.headers.has('Castle-Proof') || request.headers.has('Authorization');
    // Cheap answer first: most requests are the Castle app's own, already signed.
    if (!signs(path, request.method, { signed, client: { castle: true } })) return;
    const navigate = request.mode === 'navigate';
    event.respondWith(
      (async () => {
        const page = event.clientId ? await self.clients.get(event.clientId) : null;
        const client = page ? clientOf(root, page.url) : null;
        const fromHere = openedFrom(root, request.referrer, path, self.location.origin);
        if (!signs(path, request.method, { signed, client, navigate, fromHere })) return fetch(request);
        const body = request.method === 'GET' || request.method === 'HEAD' ? undefined : await request.arrayBuffer();
        // eslint-disable-next-line no-undef -- device-key.js is put in front of this file when the site is built
        return doorFetch(base, request.url, { method: request.method, headers: request.headers, credentials: 'same-origin', redirect: request.redirect, body });
      })(),
    );
  });
}
