// The link between c.dogs.red and each castle's box: one 256-bit secret per box, kept as the
// Pages secret DOOR_BOX_KEYS on this side ({"<castle>": ["<hex>", ...]}, newest first, so a
// secret can rotate) and in the box's state folder on the other (castled/src/door.rs).
//
// - Tickets: c.dogs.red sends an approved member to the box with a ticket (person, castle,
//   nonce, 60 s), signed HMAC-SHA256. The box checks it, refuses a used nonce, and checks the
//   person is one it approved itself. A browser's ticket has no kind and works only at the
//   door's GET /enter; an app's ticket says a: 'app' and works only at POST /api/v1/enter.
// - Box calls: the box asks for join requests and manages invites with calls signed by the
//   same secret over its name, the time, the method, the path and the body's SHA-256.
// The two signatures start with different labels, so one can never pass as the other.

import { b64url, fromHex, hmac, now, randomKey, sameBytes, sha256 } from './util.js';

const TICKET_SECONDS = 60;
const BOX_CLOCK_SKEW = 90;
const TICKET_LABEL = 'castle-ticket\n';
const BOX_LABEL = 'castle-box\n';
const encoder = new TextEncoder();

/** The castle's secrets, newest first, as bytes. Empty when the castle has none. */
export function boxKeys(env, castle) {
  try {
    const all = JSON.parse(env.DOOR_BOX_KEYS || '{}');
    const list = Array.isArray(all[castle]) ? all[castle] : [];
    return list.map(fromHex).filter((key) => key && key.length >= 32);
  } catch {
    return [];
  }
}

/**
 * A ticket for an approved member, signed with the castle's newest secret. `app` makes it an
 * app's ticket, which the door refuses in a browser's address bar (and the other way round).
 */
export async function mintTicket(env, { castle, person, name, app = false }) {
  const [key] = boxKeys(env, castle);
  if (!key) return null;
  const claims = { v: 1, c: castle, p: person, n: name, nonce: randomKey(16), exp: now() + TICKET_SECONDS };
  if (app) claims.a = 'app';
  const payload = b64url(encoder.encode(JSON.stringify(claims)));
  return `${payload}.${b64url(await hmac(key, TICKET_LABEL + payload))}`;
}

/**
 * Checks a call from a box. Answers the castle's name when it is signed by one of its
 * secrets within the allowed clock skew, '' otherwise.
 * @param {Request} request
 * @param {string} body the raw body, '' for a GET
 */
export async function boxCaller(env, request, body) {
  const castle = request.headers.get('X-Castle-Name') || '';
  const time = Number(request.headers.get('X-Castle-Time') || 0);
  const given = fromHex(request.headers.get('X-Castle-Sig') || '');
  if (!castle || !given || !Number.isFinite(time) || Math.abs(now() - time) > BOX_CLOCK_SKEW) return '';
  const url = new URL(request.url);
  const signed = `${BOX_LABEL}${castle}\n${time}\n${request.method}\n${url.pathname}${url.search}\n${await sha256(body)}`;
  for (const key of boxKeys(env, castle)) {
    if (sameBytes(await hmac(key, signed), given)) return castle;
  }
  return '';
}

