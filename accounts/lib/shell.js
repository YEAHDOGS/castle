// The app page for a self-hosted (uplink) castle, from castle.dogs.red's own build.
//
// A box that hosts itself is not trusted: its answers share castle.dogs.red's origin, so the
// page that runs scripts there must never be the box's. scripts/build-site.mjs puts the app's
// own build at /static/shell/; this serves its index.html at /<castle>/ with the castle's name
// in it, and its files, while the edge (accounts/edge/worker.js `uplinkGuard`) makes every
// answer the box gives inert. notes/self-host.md, "Untrusted boxes".

import { escapeHtml } from './util.js';
import { messagePage } from './pages.js';

export const SHELL = '/static/shell/';

/** Scripts only from the shell's own build folder: never a file a box handed out. */
export function shellPolicy(origin) {
  return [
    "default-src 'self'",
    `script-src ${origin}${SHELL}assets/`,
    "style-src 'self' 'unsafe-inline'",
    "font-src 'self' data:",
    "img-src 'self' blob: data:",
    "media-src 'self' blob:",
    "connect-src 'self'",
    "worker-src 'none'",
    "object-src 'none'",
    "base-uri 'none'",
    "form-action 'none'",
    "frame-ancestors 'none'",
  ].join('; ');
}

const missing = () => messagePage('This castle is not ready', 'Try again in a minute.', 503);

/** The castle's app page: the shell's index.html, told which castle it is for. */
export async function uplinkShell(env, request, castle) {
  if (!env?.ASSETS) return missing();
  const origin = new URL(request.url).origin;
  let html;
  try {
    const res = await env.ASSETS.fetch(new Request(`${origin}${SHELL}`));
    if (!res.ok) return missing();
    html = await res.text();
  } catch {
    return missing();
  }
  const metas = `<meta name="castle-door" content="/${escapeHtml(castle.name)}"><meta name="castle-door-title" content="${escapeHtml(castle.title || castle.name)}">`;
  html = html.replace(/(\s(?:src|href))="\.\//g, `$1="${SHELL}`);
  html = html.includes('</head>') ? html.replace('</head>', `${metas}</head>`) : `${metas}${html}`;
  return new Response(html, {
    headers: {
      'Content-Type': 'text/html; charset=utf-8',
      'Cache-Control': 'no-cache',
      'Content-Security-Policy': shellPolicy(origin),
      'X-Content-Type-Options': 'nosniff',
      'Referrer-Policy': 'same-origin',
      'X-Frame-Options': 'DENY',
    },
  });
}

/** `/<castle>/assets/...` and `/<castle>/<file.ext>`: the shell's files, never the box's. */
export function shellFile(parts) {
  if (parts[0] === 'assets' && parts.length > 1) return parts.join('/');
  // A page (index.html) is never served raw: only uplinkShell sends it, with its policy.
  if (parts.length === 1 && /^[\w-]+\.[a-z0-9]+$/i.test(parts[0]) && !/\.x?html?$/i.test(parts[0])) return parts[0];
  return null;
}

export async function serveShellFile(env, request, path) {
  if (!env?.ASSETS) return missing();
  const origin = new URL(request.url).origin;
  const res = await env.ASSETS.fetch(new Request(`${origin}${SHELL}${path}`, { method: request.method }));
  if (!res.ok) return new Response('Not found', { status: 404, headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
  const headers = new Headers(res.headers);
  headers.set('X-Content-Type-Options', 'nosniff');
  return new Response(res.body, { status: res.status, headers });
}
