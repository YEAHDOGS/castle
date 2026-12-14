// The link between c.dogs.red and each castle's box: one 256-bit secret per box, kept as the
// Pages secret DOOR_BOX_KEYS on this side ({"<castle>": ["<hex>", ...]}, newest first, so a
// secret can rotate) or, for a box that paired itself, in D1's box_keys; and in the box's state
// folder on the other (castled/src/door.rs).
//
// - Tickets: c.dogs.red sends an approved member to the box with a ticket (person, castle,
//   nonce, 60 s), signed HMAC-SHA256. The box checks it, refuses a used nonce, and checks the
//   person is one it approved itself. A ticket only says who signed in here: the box gives a
//   session when the device also proves itself with a key the box was told to allow
//   (castled/src/door/devices.rs), so nothing made with this secret alone opens a castle.
//   A browser's ticket has no kind, an app's says a: 'app', and a: 'join' is for someone not
//   let in yet, to show the box the device they ask from: each works only as its own kind.
// - Box calls: the box asks for join requests and manages invites with calls signed by the
//   same secret over its name, the time, the method, the path and the body's SHA-256.
// The two signatures start with different labels, so one can never pass as the other.

import { b64url, fromHex, hmac, now, randomKey, sameBytes, sha256 } from './util.js';

const TICKET_SECONDS = 60;
const BOX_CLOCK_SKEW = 90;
const TICKET_LABEL = 'castle-ticket\n';
const BOX_LABEL = 'castle-box\n';
const encoder = new TextEncoder();

/** The castle's secrets from the DOOR_BOX_KEYS secret, newest first, as bytes. */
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
 * Every secret the castle's box may sign with, newest first: the DOOR_BOX_KEYS secret (the
 * owner's first box), then the ones paired boxes left in D1 (box_keys, notes/self-host.md).
 */
export async function allBoxKeys(env, castle) {
  const keys = boxKeys(env, castle);
  if (!env?.DB) return keys;
  try {
    const { results } = await env.DB.prepare('SELECT key FROM box_keys WHERE castle = ? ORDER BY created DESC LIMIT 4').bind(castle).all();
    for (const row of results) {
      const key = fromHex(row.key);
      if (key && key.length >= 32) keys.push(key);
    }
  } catch {
    /* no box_keys table yet (0004 not applied): the secret alone */
  }
  return keys;
}

/**
 * A ticket for an approved member, signed with the castle's newest secret. `app` makes it an
 * app's ticket, which the door refuses from a browser (and the other way round). `join`
 * makes one for someone waiting to be let in: it can only show their device to the box.
 */
export async function mintTicket(env, { castle, person, name, app = false, join = false }) {
  const [key] = await allBoxKeys(env, castle);
  if (!key) return null;
  const claims = { v: 1, c: castle, p: person, n: name, nonce: randomKey(16), exp: now() + TICKET_SECONDS };
  if (join) claims.a = 'join';
  else if (app) claims.a = 'app';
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
  for (const key of await allBoxKeys(env, castle)) {
    if (sameBytes(await hmac(key, signed), given)) return castle;
  }
  return '';
}

