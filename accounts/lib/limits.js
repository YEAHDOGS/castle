// Rate limits for c.dogs.red, kept in D1 (the free plan has no rate limiting binding for
// Pages). One row per hashed address, kind and window; old rows are swept now and then.

import { now, sha256 } from './util.js';

/** Calls allowed per window, by kind. */
export const LIMITS = {
  page: { max: 60, window: 600 },
  auth: { max: 20, window: 600 },
  status: { max: 400, window: 600 },
  box: { max: 900, window: 600 },
  // An app or TV asking to sign in, and its wait for the answer (one call every 3 seconds).
  device: { max: 20, window: 600 },
  poll: { max: 500, window: 600 },
  // An app's own calls with its token: who am I, open this castle.
  app: { max: 300, window: 600 },
};
const SWEEP_CHANCE = 0.02;

/**
 * Counts one call and says whether it is allowed. Fails open when D1 cannot be reached, so a
 * database hiccup does not lock a family member out (the box still checks every ticket).
 * @param {D1Database} db
 * @param {string} kind a key of LIMITS
 * @param {string} who an address or castle name
 */
export async function allow(db, kind, who) {
  const limit = LIMITS[kind];
  const at = now();
  const until = at - (at % limit.window) + limit.window;
  const bucket = await sha256(`${kind}|${who}|${until}`);
  try {
    const row = await db
      .prepare('INSERT INTO hits (bucket, count, until) VALUES (?, 1, ?) ON CONFLICT(bucket) DO UPDATE SET count = count + 1 RETURNING count')
      .bind(bucket, until)
      .first();
    if (Math.random() < SWEEP_CHANCE) await db.prepare('DELETE FROM hits WHERE until < ?').bind(at).run();
    return !row || row.count <= limit.max;
  } catch {
    return true;
  }
}
