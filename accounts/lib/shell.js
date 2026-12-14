// The uplink shell and its files come from castle-edge's own app/dist asset binding.
// Leave Vite's relative paths intact so the build stays under /<castle>/ on each origin.
import { escapeHtml, SITE } from './util.js';

/** Scripts only from the shell's own build folder: never a file a box handed out. */
export function shellPolicy(origin, castle) {
  return [
    "default-src 'self'",
    `script-src ${origin}/${castle}/assets/`,
    "style-src 'self' 'unsafe-inline'",
    "font-src 'self' data:",
    "img-src 'self' blob: data:",
    "media-src 'self' blob:",
    `connect-src 'self' ${SITE}`,
    "worker-src 'none'",
    "object-src 'none'",
    "base-uri 'none'",
    "form-action 'none'",
    "frame-ancestors 'none'",
  ].join('; ');
}

const missing = () => new Response('This castle is not ready', { status: 503 });

/** The castle's app page: the shell's index.html, told which castle it is for. */
export async function uplinkShell(env, request, castle) {
  if (!env?.ASSETS) return missing();
  const origin = new URL(request.url).origin;
  let html;
  try {
    const res = await env.ASSETS.fetch(new Request(`${origin}/`));
    if (!res.ok) return missing();
    html = await res.text();
  } catch {
    return missing();
  }
  const metas = `<meta name="castle-door" content="/${escapeHtml(castle.name)}"><meta name="castle-door-title" content="${escapeHtml(castle.title || castle.name)}">`;
  html = html.includes('</head>') ? html.replace('</head>', `${metas}</head>`) : `${metas}${html}`;
  return new Response(html, {
    headers: {
      'Content-Type': 'text/html; charset=utf-8',
      'Cache-Control': 'no-cache',
      'Content-Security-Policy': shellPolicy(origin, castle.name),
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
  const res = await env.ASSETS.fetch(new Request(`${origin}/${path}`, { method: request.method }));
  if (!res.ok) return new Response('Not found', { status: 404, headers: { 'Content-Type': 'text/plain; charset=utf-8' } });
  const headers = new Headers(res.headers);
  headers.set('X-Content-Type-Options', 'nosniff');
  if (path.startsWith('assets/')) headers.set('Cache-Control', 'public, max-age=31536000, immutable');
  return new Response(res.body, { status: res.status, headers });
}
