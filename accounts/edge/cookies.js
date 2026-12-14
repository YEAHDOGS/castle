// The browser sees only host-only cookies. Keep castled's existing private door protocol
// and the app path restrictions from castled/src/door/apps.rs on the other side of the edge.
const DOOR = '__Host-castle';
const PRIVATE_DOOR = '__Secure-castle';
const APP = '__Host-app-';
const ATTRS = '; Path=/; Secure; HttpOnly; SameSite=Strict';
const TOKEN = /^[a-z0-9!#$%&'*+.^_`|~-]+$/i;

function pairOf(pair) {
  const at = pair.indexOf('=');
  if (at <= 0 || !TOKEN.test(pair.slice(0, at)) || /[\s;,\\]/.test(pair)) return [];
  return [pair.slice(0, at), pair.slice(at + 1)];
}

function attrsOf(attrs) {
  const map = new Map();
  for (const attr of attrs) {
    const [key, ...rest] = attr.split('=');
    const name = key.trim().toLowerCase();
    if (name === 'domain' || map.has(name)) return null;
    map.set(name, rest.join('=').trim());
  }
  return map;
}

function validAppCookie(name, path, pathname, castle) {
  const app = pathname.match(/^\/[^/]+\/apps\/[a-z0-9-]{1,32}(?=\/|$)/)?.[0];
  return app && app.startsWith(`/${castle}/`) && TOKEN.test(name) && !/^__(host-|secure-castle$)/i.test(name) &&
    typeof path === 'string' && (path === app || path.startsWith(app + '/')) && !path.includes('..') && !/[\s;\\]/.test(path);
}

function publicCookie(line, castle, pathname) {
  const [pair, ...attrs] = line.split(';').map((part) => part.trim());
  const [name, value] = pairOf(pair);
  if (!name) return '';
  const map = attrsOf(attrs);
  if (!map) return '';
  const path = map.get('path');
  let key;
  if (name === PRIVATE_DOOR) {
    if (path !== `/${castle}/` && path !== `/${castle}`) return '';
    key = DOOR;
  } else if (validAppCookie(name, path, pathname, castle)) {
    // __Host- requires Path=/. Carry the original scope in the key and enforce it on reads.
    key = APP + encodeURIComponent(JSON.stringify([name, path]));
  } else return '';
  let cookie = `${key}=${value}${ATTRS}`;
  if (/^-?\d+$/.test(map.get('max-age'))) cookie += `; Max-Age=${map.get('max-age')}`;
  const expires = Date.parse(map.get('expires'));
  if (Number.isFinite(expires)) cookie += `; Expires=${new Date(expires).toUTCString()}`;
  return cookie;
}

export function allowedBoxCookie(line, castle) {
  return !!publicCookie(line, castle, '');
}

export function copyCookies(res, headers, castle, appPath = '') {
  const lines = res.headers.getSetCookie?.() ?? res.headers.getAll?.('Set-Cookie') ?? [res.headers.get('Set-Cookie')].filter(Boolean);
  headers.delete('Set-Cookie');
  for (const line of lines) {
    const cookie = publicCookie(line, castle, appPath);
    if (cookie) headers.append('Set-Cookie', cookie);
  }
}

/** Return only this door's cookie and, for a VPC app, its own matching cookies. */
export function ownDoorCookies(header, castle, appPath = '') {
  const out = [];
  for (const pair of (header || '').split(';')) {
    const [key, value] = pairOf(pair.trim());
    if (key === DOOR && value) out.push(`${PRIVATE_DOOR}=${value}`);
    if (!appPath || !key?.startsWith(APP)) continue;
    try {
      const [name, path] = JSON.parse(decodeURIComponent(key.slice(APP.length)));
      if (typeof name === 'string' && validAppCookie(name, path, appPath, castle) &&
          (appPath === path || appPath.startsWith(path.endsWith('/') ? path : path + '/'))) {
        out.push(`${name}=${value}`);
      }
    } catch {
      // An invalid cookie never reaches a box.
    }
  }
  return out.join('; ');
}
