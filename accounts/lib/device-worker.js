// Scoped to one VPC castle. A self-hosted box can never supply this script.
import { doorFetch } from '/static/device-key.js';

const base = self.registration.scope.slice(0, -1);
self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', (event) => event.waitUntil(self.clients.claim()));
self.addEventListener('fetch', (event) => {
  const req = event.request;
  if (!req.url.startsWith(base + '/') || req.headers.has('Castle-Proof') || req.headers.has('Authorization')) return;
  const path = new URL(req.url).pathname.slice(new URL(base).pathname.length);
  // The legacy member page uses ordinary resource URLs. Never sign an
  // arbitrary API call on behalf of another page or castle.
  const legacy = ['/me', '/signout', '/api/v1/list', '/api/v1/file', '/api/v1/thumb', '/api/v1/upload', '/api/v1/folder'].includes(path);
  const app = path.startsWith('/apps/') || /^\/api\/v1\/apps\/[^/]+\/approval$/.test(path);
  if (!app && !legacy) return;
  event.respondWith((async () => {
    if (!app || !['GET', 'HEAD'].includes(req.method)) {
      const client = event.clientId && await self.clients.get(event.clientId);
      if (!client || !client.url.startsWith(base + '/')) return fetch(req);
    }
    const body = req.body ? await req.arrayBuffer() : undefined;
    return doorFetch(base, req.url, { headers: req.headers, method: req.method, credentials: 'same-origin', body, redirect: req.redirect });
  })());
});
