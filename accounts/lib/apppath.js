// castle.dogs.red/<castle>/apps/<app>[/<rest>][?query]: the address of a program that runs
// on a castle's box behind its public door (Money24, for example). The cloud keeps no list of
// apps: it checks only that the address is well formed and hands it to the door, which knows
// its own apps and decides who may open them (castled, the apps registry).

import { validCastleName } from './util.js';

export const APP_NAME = /^[a-z0-9-]{1,32}$/;
export const MAX_REST = 1024;
export const MAX_QUERY = 1024;
const CONTROL = /[\u0000-\u001f\u007f-\u009f]/;

/** Percent-decoding that never throws: null when the text is not valid percent-encoding. */
function decoded(text) {
  try {
    return decodeURIComponent(text);
  } catch {
    return null;
  }
}

/**
 * Reads an app's address. `pathname` and `search` are exactly as the request had them
 * (still percent-encoded). Answers { castle, app, next } where `next` is the prefixed path
 * the door opens (`/<castle>/apps/<app>/<rest>?<query>`, passed on encoded exactly as it came),
 * or null when the address is not one: a bad castle or app name, a rest over 1024 characters,
 * or anything in it that could lead somewhere else (`//`, a backslash, a scheme, `.` or `..`
 * steps, control characters).
 */
export function appTarget(pathname, search = '') {
  if (typeof pathname !== 'string') return null;
  const found = /^\/([a-z0-9-]{4,30})\/apps\/([^/]*)(\/.*)?$/.exec(pathname);
  if (!found) return null;
  const [, castle, app, tail = ''] = found;
  if (!validCastleName(castle)) return null;
  if (!APP_NAME.test(app)) return null;
  if (tail.startsWith('//')) return null;
  const rest = tail.slice(1);
  if (rest.length > MAX_REST) return null;
  const query = typeof search === 'string' ? search : '';
  if (query && (!query.startsWith('?') || query.length > MAX_QUERY + 1)) return null;
  for (const [part, isQuery] of [[rest, false], [query, true]]) {
    // The door refuses a `next` with `//` anywhere, the query included, so it is refused here too.
    if (part.includes('\\') || part.includes('//') || CONTROL.test(part) || /\s/.test(part)) return null;
    const plain = decoded(part);
    if (plain === null || plain.includes('\\') || CONTROL.test(plain)) return null;
    // An app may carry an encoded address in its query; the path itself never holds one.
    if (isQuery) continue;
    if (plain.includes('//') || /^[a-z][a-z0-9+.-]*:/i.test(plain) || /[a-z][a-z0-9+.-]*:\/\//i.test(plain)) return null;
    if (plain.split('/').some((step) => step === '.' || step === '..')) return null;
  }
  return { castle, app, next: `/${castle}/apps/${app}/${rest}${query === '?' ? '' : query}` };
}
