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

/**
 * Whether a request under the castle is one this worker signs. `path` is the address after
 * /<castle>; `signed`: it carries a proof or a bearer session already (the Castle app's own
 * calls); `fromCastle`: a page of this castle made it.
 *
 * A link or an address typed anywhere may open an app's page (GET): the same as before, when
 * the cookie alone did. Anything that changes something, and every call that is not an app's,
 * is signed only for a page of this castle.
 */
export function signs(path, method, { signed = false, fromCastle = false } = {}) {
  if (signed) return false;
  const app = path.startsWith('/apps/') || /^\/api\/v1\/apps\/[^/]+\/approval$/.test(path);
  if (!app && !MEMBER_PAGE.includes(path)) return false;
  const reads = method === 'GET' || method === 'HEAD';
  return (app && reads) || fromCastle;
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
    if (!signs(path, request.method, { signed, fromCastle: true })) return;
    event.respondWith(
      (async () => {
        const client = event.clientId ? await self.clients.get(event.clientId) : null;
        const fromCastle = !!client && new URL(client.url).pathname.startsWith(`${root}/`);
        if (!signs(path, request.method, { signed, fromCastle })) return fetch(request);
        const body = request.method === 'GET' || request.method === 'HEAD' ? undefined : await request.arrayBuffer();
        // eslint-disable-next-line no-undef -- device-key.js is put in front of this file when the site is built
        return doorFetch(base, request.url, { method: request.method, headers: request.headers, credentials: 'same-origin', redirect: request.redirect, body });
      })(),
    );
  });
}
