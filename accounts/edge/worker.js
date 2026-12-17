// castle-edge: dedicated Cloudflare Worker for Castle's private VPC door proxy and
// strongly consistent SQLite-backed Durable Object session store (SessionStore).
//
// Zero npm dependencies; Web Crypto + standard Workers APIs only. Not reachable on
// workers.dev — invoked exclusively via Service Binding `env.EDGE` from Pages Functions.
//
// Responsibilities:
// 1. `/_sessions/*` (internal RPC, requires X-Edge-Internal: 1):
//    - Browser sessions: idle 12 h, absolute 7 d, rotated at least every 1 h of use and on
//      sign-in or privilege change.
//    - App tokens: idle 14 d, absolute 30 d, rotated on every POST /api/door/enter.
//    - Device codes: 10 min, one use.
//    - Claim codes & ticket nonces: bounded, one use.
//    - Only SHA-256 hashes of secrets are stored. One Durable Object per person holds that
//      person's sessions and app tokens so revocation and "end all sessions" are atomic and
//      take effect on the very next request.
// 2. `/<castle>/<rest>` (door proxy):
//    - Forwards path unchanged (prefix included) to the castle's box: `env.DOOR` (Workers VPC
//      -> 127.0.0.1:8788) for a castle whose reach is 'vpc', or the castle's BoxUplink Durable
//      Object (uplink.js) for one whose box dials out (reach 'uplink', notes/self-host.md).
//    - The box's secret comes from the DOOR_BOX_KEYS secret, else from D1's box_keys.
//    - Streams request and response bodies, passes through WebSocket upgrades.
//    - Strips all client-sent X-Castle-*, X-Forwarded-*, Forwarded, CF-* headers.
//    - Sets X-Forwarded-For (from CF-Connecting-IP), X-Castle-Place (Cloudflare's "City, CC",
//      percent-encoded), X-Forwarded-Host, X-Forwarded-Proto,
//      and X-Castle-Edge: <unix_secs>.<b64url HMAC-SHA256(secret, "castle-edge\n" + secs +
//      "\n" + METHOD + "\n" + path_and_query)>.
//    - Rejects uploads with Content-Length > 100 MB with a clean 413 response.
// 3. `/_uplink/<castle>/<connect|nudge|state>` (internal, X-Edge-Internal: 1): a paired box's
//    WebSocket (already checked by Pages against the box's secret), and nudges for it.

import { BoxUplink } from './uplink.js';
import { bearer, isAppOrigin, siteOf } from '../lib/util.js';

export { BoxUplink };

export const DAY_SECONDS = 86400;
export const BROWSER_IDLE_SECONDS = 12 * 3600;
export const BROWSER_MAX_SECONDS = 7 * DAY_SECONDS;
export const BROWSER_ROTATE_SECONDS = 3600;
export const APP_IDLE_SECONDS = 14 * DAY_SECONDS;
export const APP_MAX_SECONDS = 30 * DAY_SECONDS;
export const DEVICE_SECONDS = 600;
export const CLAIM_SECONDS = 600;
/** A box being set up waits this long for its owner to approve its code. */
export const PAIR_SECONDS = 1800;
export const MAX_BROWSER_SESSIONS = 30;
export const MAX_APP_TOKENS = 50;
export const MAX_UPLOAD_BYTES = 100 * 1024 * 1024;
export const EDGE_LABEL = 'castle-edge\n';

const CODE_ALPHABET = 'ABCDEFGHJKMNPQRSTVWXYZ23456789';
const USER_CODE_CHARS = 8;
const MAX_KEY_CHARS = 128;
const CASTLE_NAME = /^[a-z0-9](?:[a-z0-9]|-(?=[a-z0-9]))*[a-z0-9]$/;
const DEFAULT_DOOR_ORIGIN = 'http://127.0.0.1:8788';
const DEFAULT_HOST = 'castle.dogs.red';
const encoder = new TextEncoder();

function validCastleSegment(name) {
  return typeof name === 'string' && name.length >= 4 && name.length <= 30 && CASTLE_NAME.test(name);
}

function b64url(bytes) {
  const view = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
  let text = '';
  for (const b of view) text += String.fromCharCode(b);
  return btoa(text).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

function hex(buffer) {
  return [...new Uint8Array(buffer)].map((b) => b.toString(16).padStart(2, '0')).join('');
}

function fromHex(text) {
  if (typeof text !== 'string' || !/^([0-9a-f]{2})+$/i.test(text)) return null;
  return Uint8Array.from(text.match(/../g), (pair) => parseInt(pair, 16));
}

function randomKey(bytes = 32) {
  return b64url(crypto.getRandomValues(new Uint8Array(bytes)));
}

async function sha256(text) {
  return hex(await crypto.subtle.digest('SHA-256', typeof text === 'string' ? encoder.encode(text) : text));
}

async function hmac(keyBytes, text) {
  const key = await crypto.subtle.importKey('raw', keyBytes, { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  return new Uint8Array(await crypto.subtle.sign('HMAC', key, encoder.encode(text)));
}

function userCode() {
  let code = '';
  while (code.length < USER_CODE_CHARS) {
    for (const byte of crypto.getRandomValues(new Uint8Array(USER_CODE_CHARS * 2))) {
      if (byte < 240 && code.length < USER_CODE_CHARS) code += CODE_ALPHABET[byte % CODE_ALPHABET.length];
    }
  }
  return code;
}

function tidyUserCode(given) {
  const code = String(given ?? '').toUpperCase().replace(/[\s-]/g, '');
  return code.length === USER_CODE_CHARS && [...code].every((c) => CODE_ALPHABET.includes(c)) ? code : '';
}

function cleanLabel(text, max = 60) {
  return [...String(text ?? '').replace(/[\u0000-\u001f\u007f-\u009f\u200b-\u200f\u2027-\u202e\u2060-\u2069\ufeff]/g, ' ').replace(/\s+/g, ' ').trim()].slice(0, max).join('').trim();
}

function json(body, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json; charset=utf-8', 'Cache-Control': 'no-store', 'X-Content-Type-Options': 'nosniff' },
  });
}

function nowOf(env, given) {
  if (env?.ALLOW_TEST_CLOCK === '1' && Number.isInteger(given) && given > 0) return given;
  return Math.floor(Date.now() / 1000);
}

function staticSecret(env, castle) {
  try {
    const all = JSON.parse(env?.DOOR_BOX_KEYS || '{}');
    const list = Array.isArray(all[castle]) ? all[castle] : [];
    for (const item of list) {
      const bytes = fromHex(item);
      if (bytes && bytes.length >= 32) return bytes;
    }
  } catch {
    /* invalid secret JSON fails closed */
  }
  return null;
}

/** What castle-edge knows of a castle's box, kept a minute per isolate so a page of many requests asks D1 once. */
const TARGETS = new Map();
const TARGET_TTL_MS = 60_000;
const MAX_TARGETS = 500;

/**
 * The castle's newest secret and how its box is reached: { secret, reach: 'vpc' | 'uplink' },
 * or null when castle-edge knows no secret for it. DOOR_BOX_KEYS wins; D1 (box_keys) holds
 * the boxes that paired themselves.
 */
export async function boxTarget(env, castle) {
  const fixed = staticSecret(env, castle);
  if (!env?.DB) return fixed ? { secret: fixed, reach: 'vpc' } : null;
  let row;
  const kept = TARGETS.get(castle);
  if (kept && kept.until > Date.now() && kept.db === env.DB) {
    row = kept.row;
  } else {
    row = null;
    try {
      row = await env.DB.prepare('SELECT c.reach AS reach, (SELECT k.key FROM box_keys k WHERE k.castle = c.name ORDER BY k.created DESC LIMIT 1) AS key FROM castles c WHERE c.name = ?').bind(castle).first();
    } catch {
      /* D1 not answering (or 0004 not applied): the secret alone */
    }
    if (TARGETS.size >= MAX_TARGETS) TARGETS.clear();
    TARGETS.set(castle, { row, db: env.DB, until: Date.now() + TARGET_TTL_MS });
  }
  const stored = row?.key ? fromHex(row.key) : null;
  const secret = fixed || (stored && stored.length >= 32 ? stored : null);
  return secret ? { secret, reach: row?.reach === 'uplink' ? 'uplink' : 'vpc' } : null;
}

/** Forgets what was kept about a castle (a box just paired, or changed how it is reached). */
export function forgetTarget(castle) {
  TARGETS.delete(castle);
}

function canonicalHost(env) {
  const site = String(env?.DOOR_SITE || '').trim();
  if (site) {
    try {
      return new URL(site).host;
    } catch {
      /* fallback */
    }
  }
  return DEFAULT_HOST;
}

function doorOrigin(env) {
  const given = String(env?.DOOR_ORIGIN || '').trim().replace(/\/+$/, '');
  return /^https?:\/\/[a-z0-9.-]+(:\d{1,5})?$/.test(given) ? given : DEFAULT_DOOR_ORIGIN;
}

/** Signs the X-Castle-Edge header value for a proxied door request. */
export async function signEdgeHeader(secretBytes, secs, method, pathAndQuery) {
  const mac = await hmac(secretBytes, `${EDGE_LABEL}${secs}\n${method.toUpperCase()}\n${pathAndQuery}`);
  return `${secs}.${b64url(mac)}`;
}

// ---- SQLite-backed Durable Object: SessionStore ----

const SCHEMA_SQL = [
  `CREATE TABLE IF NOT EXISTS browser_sessions (
    id TEXT PRIMARY KEY,
    hash TEXT NOT NULL UNIQUE,
    label TEXT NOT NULL,
    ip_hint TEXT NOT NULL,
    created INTEGER NOT NULL,
    last_seen INTEGER NOT NULL,
    rotated INTEGER NOT NULL,
    expires INTEGER NOT NULL
  )`,
  `CREATE TABLE IF NOT EXISTS app_tokens (
    id TEXT PRIMARY KEY,
    hash TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    created INTEGER NOT NULL,
    last_seen INTEGER NOT NULL,
    rotated INTEGER NOT NULL,
    expires INTEGER NOT NULL
  )`,
  `CREATE TABLE IF NOT EXISTS token_map (
    hash TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    person TEXT NOT NULL,
    expires INTEGER NOT NULL
  )`,
  `CREATE TABLE IF NOT EXISTS device_codes (
    hash TEXT PRIMARY KEY,
    user_hash TEXT NOT NULL UNIQUE,
    name TEXT NOT NULL,
    person TEXT,
    created INTEGER NOT NULL,
    expires INTEGER NOT NULL
  )`,
  `CREATE TABLE IF NOT EXISTS claim_codes (
    hash TEXT PRIMARY KEY,
    castle TEXT NOT NULL,
    created INTEGER NOT NULL,
    expires INTEGER NOT NULL
  )`,
  `CREATE INDEX IF NOT EXISTS claim_codes_castle ON claim_codes(castle)`,
  `CREATE TABLE IF NOT EXISTS pair_codes (
    hash TEXT PRIMARY KEY,
    user_hash TEXT NOT NULL UNIQUE,
    box_key TEXT NOT NULL,
    host TEXT NOT NULL,
    place TEXT NOT NULL DEFAULT '',
    castle TEXT,
    title TEXT,
    person TEXT,
    person_name TEXT,
    created INTEGER NOT NULL,
    expires INTEGER NOT NULL
  )`,
  `CREATE TABLE IF NOT EXISTS nonces (
    hash TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    expires INTEGER NOT NULL
  )`,
];

export class SessionStore {
  constructor(ctx, env) {
    this.ctx = ctx;
    this.env = env;
    this.sql = ctx.storage.sql;
    this.ready = false;
  }

  init() {
    if (this.ready) return;
    for (const stmt of SCHEMA_SQL) this.sql.exec(stmt);
    this.ready = true;
  }

  rows(query, ...args) {
    return this.sql.exec(query, ...args).toArray();
  }

  first(query, ...args) {
    const list = this.rows(query, ...args);
    return list.length ? list[0] : null;
  }

  // A reserved code is still pending until the whole castle, key and owner batch
  // has committed. Checking here also works if Pages loses the D1 reply.
  async paired(row) {
    if (!row.person) return false;
    return !!(await this.env.DB.prepare(`SELECT 1 FROM box_keys k JOIN members m ON m.castle = k.castle
      WHERE k.castle = ? AND k.key = ? AND m.person = ? AND m.role = 'owner' AND m.status = 'approved'`)
      .bind(row.castle, row.box_key, row.person).first());
  }

  async fetch(request) {
    this.init();
    const url = new URL(request.url);
    const action = url.pathname.replace(/^\/+/, '');
    let body = {};
    try {
      body = request.method === 'POST' ? await request.json() : {};
    } catch {
      return json({ error: 'bad json' }, 400);
    }
    const at = nowOf(this.env, body.now);

    // ---- Person-scoped session & token operations ----

    if (action === 'person/browser/create') {
      const { id, hash, label, ipHint } = body;
      const expires = at + BROWSER_MAX_SECONDS;
      this.sql.exec(
        'INSERT INTO browser_sessions (id, hash, label, ip_hint, created, last_seen, rotated, expires) VALUES (?, ?, ?, ?, ?, ?, ?, ?)',
        id,
        hash,
        cleanLabel(label, 60) || 'Browser',
        cleanLabel(ipHint, 45) || '',
        at,
        at,
        at,
        expires,
      );
      const evicted = this.rows(
        'SELECT hash FROM browser_sessions WHERE expires <= ? OR (? - last_seen) >= ? OR id NOT IN (SELECT id FROM browser_sessions ORDER BY created DESC, id LIMIT ?)',
        at,
        at,
        BROWSER_IDLE_SECONDS,
        MAX_BROWSER_SESSIONS,
      ).map((r) => r.hash);
      for (const oldHash of evicted) this.sql.exec('DELETE FROM browser_sessions WHERE hash = ?', oldHash);
      return json({ ok: true, id, expires, maxAge: BROWSER_MAX_SECONDS, evicted });
    }

    if (action === 'person/browser/check') {
      const { hash, forceRotate = false, nextHash = null } = body;
      const row = this.first('SELECT id, hash, label, ip_hint, created, last_seen, rotated, expires FROM browser_sessions WHERE hash = ?', hash);
      if (!row) return json({ ok: false, reason: 'missing' });
      if (at >= row.expires || at - row.last_seen >= BROWSER_IDLE_SECONDS) {
        this.sql.exec('DELETE FROM browser_sessions WHERE id = ?', row.id);
        return json({ ok: false, reason: 'expired', removedHash: row.hash });
      }
      const needsRotate = forceRotate || at - row.rotated >= BROWSER_ROTATE_SECONDS;
      if (needsRotate && nextHash) {
        this.sql.exec('UPDATE browser_sessions SET hash = ?, last_seen = ?, rotated = ? WHERE id = ?', nextHash, at, at, row.id);
        return json({ ok: true, id: row.id, rotated: true, oldHash: row.hash, newHash: nextHash, expires: row.expires, maxAge: Math.max(1, row.expires - at) });
      }
      this.sql.exec('UPDATE browser_sessions SET last_seen = ? WHERE id = ?', at, row.id);
      return json({ ok: true, id: row.id, rotated: false, expires: row.expires, maxAge: Math.max(1, row.expires - at) });
    }

    if (action === 'person/browser/revoke') {
      const { id, hash } = body;
      const row = id
        ? this.first('SELECT id, hash FROM browser_sessions WHERE id = ?', id)
        : hash
          ? this.first('SELECT id, hash FROM browser_sessions WHERE hash = ?', hash)
          : null;
      if (!row) return json({ ok: true, revoked: false, removedHash: null });
      this.sql.exec('DELETE FROM browser_sessions WHERE id = ?', row.id);
      return json({ ok: true, revoked: true, removedHash: row.hash });
    }

    if (action === 'person/token/create') {
      const { id, hash, name } = body;
      const expires = at + APP_MAX_SECONDS;
      this.sql.exec(
        'INSERT INTO app_tokens (id, hash, name, created, last_seen, rotated, expires) VALUES (?, ?, ?, ?, ?, ?, ?)',
        id,
        hash,
        cleanLabel(name, 60) || 'Castle app',
        at,
        at,
        at,
        expires,
      );
      const evicted = this.rows(
        'SELECT hash FROM app_tokens WHERE expires <= ? OR (? - last_seen) >= ? OR id NOT IN (SELECT id FROM app_tokens ORDER BY created DESC, id LIMIT ?)',
        at,
        at,
        APP_IDLE_SECONDS,
        MAX_APP_TOKENS,
      ).map((r) => r.hash);
      for (const oldHash of evicted) this.sql.exec('DELETE FROM app_tokens WHERE hash = ?', oldHash);
      return json({ ok: true, id, expires, evicted });
    }

    if (action === 'person/token/check') {
      const { hash, rotate = false, nextHash = null } = body;
      const row = this.first('SELECT id, hash, name, created, last_seen, rotated, expires FROM app_tokens WHERE hash = ?', hash);
      if (!row) return json({ ok: false, reason: 'missing' });
      if (at >= row.expires || at - row.last_seen >= APP_IDLE_SECONDS) {
        this.sql.exec('DELETE FROM app_tokens WHERE id = ?', row.id);
        return json({ ok: false, reason: 'expired', removedHash: row.hash });
      }
      if (rotate && nextHash) {
        this.sql.exec('UPDATE app_tokens SET hash = ?, last_seen = ?, rotated = ? WHERE id = ?', nextHash, at, at, row.id);
        return json({ ok: true, id: row.id, rotated: true, oldHash: row.hash, newHash: nextHash, expires: row.expires });
      }
      this.sql.exec('UPDATE app_tokens SET last_seen = ? WHERE id = ?', at, row.id);
      return json({ ok: true, id: row.id, rotated: false, expires: row.expires });
    }

    if (action === 'person/token/revoke') {
      const { id, hash } = body;
      const row = id
        ? this.first('SELECT id, hash FROM app_tokens WHERE id = ?', id)
        : hash
          ? this.first('SELECT id, hash FROM app_tokens WHERE hash = ?', hash)
          : null;
      if (!row) return json({ ok: true, revoked: false, removedHash: null });
      this.sql.exec('DELETE FROM app_tokens WHERE id = ?', row.id);
      return json({ ok: true, revoked: true, removedHash: row.hash });
    }

    if (action === 'person/list') {
      const staleSessions = this.rows('SELECT hash FROM browser_sessions WHERE expires <= ? OR (? - last_seen) >= ?', at, at, BROWSER_IDLE_SECONDS).map((r) => r.hash);
      for (const h of staleSessions) this.sql.exec('DELETE FROM browser_sessions WHERE hash = ?', h);
      const staleTokens = this.rows('SELECT hash FROM app_tokens WHERE expires <= ? OR (? - last_seen) >= ?', at, at, APP_IDLE_SECONDS).map((r) => r.hash);
      for (const h of staleTokens) this.sql.exec('DELETE FROM app_tokens WHERE hash = ?', h);
      const sessions = this.rows('SELECT id, label, ip_hint AS ipHint, created, last_seen AS lastSeen, rotated, expires FROM browser_sessions ORDER BY last_seen DESC, id LIMIT ?', MAX_BROWSER_SESSIONS);
      const tokens = this.rows('SELECT id, name, created, last_seen AS lastSeen, rotated, expires FROM app_tokens ORDER BY last_seen DESC, id LIMIT ?', MAX_APP_TOKENS);
      return json({ sessions, tokens, purged: [...staleSessions, ...staleTokens] });
    }

    if (action === 'person/revoke-all') {
      const { exceptSessionId = '', includeTokens = true } = body;
      const sessions = exceptSessionId
        ? this.rows('SELECT id, hash FROM browser_sessions WHERE id != ?', exceptSessionId)
        : this.rows('SELECT id, hash FROM browser_sessions');
      for (const row of sessions) this.sql.exec('DELETE FROM browser_sessions WHERE id = ?', row.id);
      const tokens = includeTokens ? this.rows('SELECT id, hash FROM app_tokens') : [];
      if (includeTokens) this.sql.exec('DELETE FROM app_tokens');
      return json({
        ok: true,
        revokedSessions: sessions.length,
        revokedTokens: tokens.length,
        removedHashes: [...sessions.map((r) => r.hash), ...tokens.map((r) => r.hash)],
      });
    }

    // ---- Lookup / global DO operations (token index, device codes, claim codes, nonces) ----

    if (action === 'lookup/map') {
      const { hash, kind, person, expires } = body;
      this.sql.exec('INSERT OR REPLACE INTO token_map (hash, kind, person, expires) VALUES (?, ?, ?, ?)', hash, kind, person, expires);
      return json({ ok: true });
    }

    if (action === 'lookup/get') {
      const { hash, kind } = body;
      const row = this.first('SELECT person, expires FROM token_map WHERE hash = ? AND kind = ?', hash, kind);
      if (!row) return json({ found: false });
      if (at >= row.expires) {
        this.sql.exec('DELETE FROM token_map WHERE hash = ?', hash);
        return json({ found: false });
      }
      return json({ found: true, person: row.person });
    }

    if (action === 'lookup/unmap') {
      const hashes = Array.isArray(body.hashes) ? body.hashes : body.hash ? [body.hash] : [];
      for (const h of hashes) {
        if (typeof h === 'string' && h) this.sql.exec('DELETE FROM token_map WHERE hash = ?', h);
      }
      return json({ ok: true });
    }

    if (action === 'lookup/rotate') {
      const { oldHash, newHash, kind, person, expires } = body;
      if (oldHash) this.sql.exec('DELETE FROM token_map WHERE hash = ?', oldHash);
      if (newHash) this.sql.exec('INSERT OR REPLACE INTO token_map (hash, kind, person, expires) VALUES (?, ?, ?, ?)', newHash, kind, person, expires);
      return json({ ok: true });
    }

    if (action === 'device/start') {
      const { deviceHash, userHash, name } = body;
      this.sql.exec('DELETE FROM device_codes WHERE expires <= ?', at);
      const existing = this.first('SELECT hash FROM device_codes WHERE user_hash = ?', userHash);
      if (existing) return json({ ok: false, collision: true });
      this.sql.exec(
        'INSERT INTO device_codes (hash, user_hash, name, person, created, expires) VALUES (?, ?, ?, NULL, ?, ?)',
        deviceHash,
        userHash,
        cleanLabel(name, 60) || 'Castle app',
        at,
        at + DEVICE_SECONDS,
      );
      return json({ ok: true });
    }

    if (action === 'device/lookup') {
      const { userHash } = body;
      const row = this.first('SELECT name, person FROM device_codes WHERE user_hash = ? AND expires > ?', userHash, at);
      if (!row) return json({ found: false });
      return json({ found: true, name: row.name, approved: !!row.person });
    }

    if (action === 'device/approve') {
      const { userHash, person } = body;
      const row = this.first('SELECT hash, name FROM device_codes WHERE user_hash = ? AND expires > ? AND person IS NULL', userHash, at);
      if (!row) return json({ ok: false });
      this.sql.exec('UPDATE device_codes SET person = ? WHERE hash = ? AND person IS NULL', person, row.hash);
      return json({ ok: true, name: row.name });
    }

    if (action === 'device/cancel') {
      const { userHash } = body;
      const row = this.first('SELECT hash FROM device_codes WHERE user_hash = ? AND person IS NULL', userHash);
      if (!row) return json({ ok: false });
      this.sql.exec('DELETE FROM device_codes WHERE hash = ? AND person IS NULL', row.hash);
      return json({ ok: true });
    }

    if (action === 'device/poll') {
      const { deviceHash } = body;
      const row = this.first('SELECT hash, person, name, expires FROM device_codes WHERE hash = ?', deviceHash);
      if (!row || at >= row.expires) {
        if (row) this.sql.exec('DELETE FROM device_codes WHERE hash = ?', deviceHash);
        return json({ status: 'expired' });
      }
      if (!row.person) return json({ status: 'pending' });
      this.sql.exec('DELETE FROM device_codes WHERE hash = ?', deviceHash);
      return json({ status: 'approved', person: row.person, name: row.name });
    }

    if (action === 'claim/create') {
      const { hash, castle } = body;
      this.sql.exec('DELETE FROM claim_codes WHERE castle = ? OR expires <= ?', castle, at);
      this.sql.exec('INSERT INTO claim_codes (hash, castle, created, expires) VALUES (?, ?, ?, ?)', hash, castle, at, at + CLAIM_SECONDS);
      return json({ ok: true, expiresIn: CLAIM_SECONDS });
    }

    if (action === 'claim/lookup') {
      const { hash } = body;
      const row = this.first('SELECT castle FROM claim_codes WHERE hash = ? AND expires > ?', hash, at);
      return row ? json({ found: true, castle: row.castle }) : json({ found: false });
    }

    if (action === 'claim/consume') {
      const { hash } = body;
      const row = this.first('SELECT castle FROM claim_codes WHERE hash = ? AND expires > ?', hash, at);
      if (!row) return json({ found: false });
      this.sql.exec('DELETE FROM claim_codes WHERE hash = ?', hash);
      return json({ found: true, castle: row.castle });
    }

    // ---- A box pairing itself (notes/self-host.md): its secret waits here for its owner ----

    if (action === 'pair/start') {
      const { hash, userHash, key, host, place } = body;
      this.sql.exec('DELETE FROM pair_codes WHERE expires <= ?', at);
      if (this.first('SELECT hash FROM pair_codes WHERE user_hash = ?', userHash)) return json({ ok: false, collision: true });
      this.sql.exec(
        'INSERT INTO pair_codes (hash, user_hash, box_key, host, place, created, expires) VALUES (?, ?, ?, ?, ?, ?, ?)',
        hash,
        userHash,
        key,
        cleanLabel(host, 60) || 'A computer',
        cleanLabel(place, 80),
        at,
        at + PAIR_SECONDS,
      );
      return json({ ok: true });
    }

    if (action === 'pair/lookup') {
      const row = this.first('SELECT host, place, castle, box_key, person FROM pair_codes WHERE user_hash = ? AND expires > ?', body.userHash, at);
      return row ? json({ found: true, host: row.host, place: row.place || '', approved: await this.paired(row) }) : json({ found: false });
    }

    if (action === 'pair/approve') {
      const { userHash, castle, title, person, personName } = body;
      const row = this.first('SELECT hash, box_key FROM pair_codes WHERE user_hash = ? AND expires > ? AND person IS NULL', userHash, at);
      if (!row) return json({ ok: false });
      this.sql.exec('UPDATE pair_codes SET castle = ?, title = ?, person = ?, person_name = ? WHERE hash = ? AND person IS NULL', castle, title, person, cleanLabel(personName, 60), row.hash);
      return json({ ok: true, key: row.box_key });
    }

    if (action === 'pair/undo') {
      this.sql.exec('UPDATE pair_codes SET castle = NULL, title = NULL, person = NULL, person_name = NULL WHERE user_hash = ?', body.userHash);
      return json({ ok: true });
    }

    if (action === 'pair/poll') {
      // Older boxes never acknowledge. Their result lasts only until the original expiry.
      if (body.saved) {
        this.sql.exec('DELETE FROM pair_codes WHERE hash = ? AND person IS NOT NULL', body.hash);
        return json({ status: 'saved' });
      }
      const row = this.first('SELECT hash, box_key, castle, title, person, person_name, expires FROM pair_codes WHERE hash = ?', body.hash);
      if (!row || at >= row.expires) {
        if (row) this.sql.exec('DELETE FROM pair_codes WHERE hash = ?', row.hash);
        return json({ status: 'expired' });
      }
      if (!(await this.paired(row))) return json({ status: 'pending' });
      return json({ status: 'approved', castle: row.castle, title: row.title, person: row.person, personName: row.person_name || '' });
    }

    if (action === 'nonce/consume') {
      const { hash, kind, exp } = body;
      this.sql.exec('DELETE FROM nonces WHERE expires <= ?', at);
      const exists = this.first('SELECT hash FROM nonces WHERE hash = ?', hash);
      if (exists) return json({ ok: false });
      const until = Number.isInteger(exp) && exp > at ? exp : at + 60;
      this.sql.exec('INSERT INTO nonces (hash, kind, expires) VALUES (?, ?, ?)', hash, String(kind || 'ticket'), until);
      return json({ ok: true });
    }

    return json({ error: 'unknown action' }, 404);
  }
}

// ---- Durable Object helpers for the Worker's /_sessions/* RPC ----

function stubFor(env, name) {
  return env.SESSIONS.get(env.SESSIONS.idFromName(name));
}

async function doCall(env, name, action, payload) {
  const res = await stubFor(env, name).fetch(`https://do.internal/${action}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(payload),
  });
  return res.json();
}

async function handleSessionRpc(request, env, action) {
  if (request.headers.get('X-Edge-Internal') !== '1') return json({ error: 'forbidden' }, 403);
  if (request.method !== 'POST') return json({ error: 'method not allowed' }, 405);
  if (!env?.SESSIONS) return json({ error: 'session store not bound' }, 503);
  let body;
  try {
    body = await request.json();
  } catch {
    return json({ error: 'bad json' }, 400);
  }
  const at = nowOf(env, body.now);

  if (action === 'browser/create') {
    const person = String(body.person || '');
    if (!person || person.length > MAX_KEY_CHARS) return json({ error: 'bad person' }, 400);
    const secret = randomKey(32);
    const id = randomKey(12);
    const hash = await sha256(secret);
    const created = await doCall(env, `person:${person}`, 'person/browser/create', { id, hash, label: body.label || '', ipHint: body.ipHint || '', now: at });
    await doCall(env, 'lookup', 'lookup/map', { hash, kind: 'browser', person, expires: created.expires, now: at });
    if (created.evicted?.length) await doCall(env, 'lookup', 'lookup/unmap', { hashes: created.evicted, now: at });
    return json({ ok: true, id, secret, maxAge: created.maxAge, expires: created.expires });
  }

  if (action === 'browser/check') {
    const secret = typeof body.secret === 'string' ? body.secret : '';
    if (!secret || secret.length > MAX_KEY_CHARS) return json({ ok: false });
    const hash = await sha256(secret);
    const mapped = await doCall(env, 'lookup', 'lookup/get', { hash, kind: 'browser', now: at });
    if (!mapped.found) return json({ ok: false });
    const candidateSecret = randomKey(32);
    const candidateHash = await sha256(candidateSecret);
    const checked = await doCall(env, `person:${mapped.person}`, 'person/browser/check', {
      hash,
      forceRotate: body.forceRotate === true,
      nextHash: candidateHash,
      now: at,
    });
    if (!checked.ok) {
      await doCall(env, 'lookup', 'lookup/unmap', { hash: checked.removedHash || hash, now: at });
      return json({ ok: false });
    }
    if (checked.rotated) {
      await doCall(env, 'lookup', 'lookup/rotate', { oldHash: checked.oldHash, newHash: checked.newHash, kind: 'browser', person: mapped.person, expires: checked.expires, now: at });
      return json({ ok: true, person: mapped.person, id: checked.id, rotatedSecret: candidateSecret, maxAge: checked.maxAge, expires: checked.expires });
    }
    return json({ ok: true, person: mapped.person, id: checked.id, rotatedSecret: null, maxAge: checked.maxAge, expires: checked.expires });
  }

  if (action === 'browser/revoke') {
    let person = typeof body.person === 'string' ? body.person : '';
    let hash = null;
    if (typeof body.secret === 'string' && body.secret && body.secret.length <= MAX_KEY_CHARS) {
      hash = await sha256(body.secret);
      if (!person) {
        const mapped = await doCall(env, 'lookup', 'lookup/get', { hash, kind: 'browser', now: at });
        if (mapped.found) person = mapped.person;
      }
    }
    if (!person) return json({ ok: true, revoked: false });
    const res = await doCall(env, `person:${person}`, 'person/browser/revoke', { id: body.id || null, hash, now: at });
    if (res.removedHash) await doCall(env, 'lookup', 'lookup/unmap', { hash: res.removedHash, now: at });
    return json({ ok: true, revoked: !!res.revoked });
  }

  if (action === 'token/create') {
    const person = String(body.person || '');
    if (!person || person.length > MAX_KEY_CHARS) return json({ error: 'bad person' }, 400);
    const token = randomKey(32);
    const id = randomKey(12);
    const hash = await sha256(token);
    const created = await doCall(env, `person:${person}`, 'person/token/create', { id, hash, name: body.name || '', now: at });
    await doCall(env, 'lookup', 'lookup/map', { hash, kind: 'app', person, expires: created.expires, now: at });
    if (created.evicted?.length) await doCall(env, 'lookup', 'lookup/unmap', { hashes: created.evicted, now: at });
    return json({ ok: true, id, token, expires: created.expires });
  }

  if (action === 'token/check') {
    const token = typeof body.token === 'string' ? body.token : '';
    if (!token || token.length > MAX_KEY_CHARS) return json({ ok: false });
    const hash = await sha256(token);
    const mapped = await doCall(env, 'lookup', 'lookup/get', { hash, kind: 'app', now: at });
    if (!mapped.found) return json({ ok: false });
    const rotate = body.rotate === true;
    const nextToken = rotate ? randomKey(32) : null;
    const nextHash = nextToken ? await sha256(nextToken) : null;
    const checked = await doCall(env, `person:${mapped.person}`, 'person/token/check', { hash, rotate, nextHash, now: at });
    if (!checked.ok) {
      await doCall(env, 'lookup', 'lookup/unmap', { hash: checked.removedHash || hash, now: at });
      return json({ ok: false });
    }
    if (checked.rotated) {
      await doCall(env, 'lookup', 'lookup/rotate', { oldHash: checked.oldHash, newHash: checked.newHash, kind: 'app', person: mapped.person, expires: checked.expires, now: at });
      return json({ ok: true, person: mapped.person, id: checked.id, rotatedToken: nextToken, expires: checked.expires });
    }
    return json({ ok: true, person: mapped.person, id: checked.id, rotatedToken: null, expires: checked.expires });
  }

  if (action === 'token/revoke') {
    const person = String(body.person || '');
    const id = String(body.id || '');
    if (!person || !id || id.length > MAX_KEY_CHARS) return json({ ok: true, revoked: false });
    const res = await doCall(env, `person:${person}`, 'person/token/revoke', { id, now: at });
    if (res.removedHash) await doCall(env, 'lookup', 'lookup/unmap', { hash: res.removedHash, now: at });
    return json({ ok: true, revoked: !!res.revoked });
  }

  if (action === 'person/list') {
    const person = String(body.person || '');
    if (!person || person.length > MAX_KEY_CHARS) return json({ sessions: [], tokens: [] });
    const res = await doCall(env, `person:${person}`, 'person/list', { now: at });
    if (res.purged?.length) await doCall(env, 'lookup', 'lookup/unmap', { hashes: res.purged, now: at });
    return json({ sessions: res.sessions || [], tokens: res.tokens || [] });
  }

  if (action === 'person/revoke-all') {
    const person = String(body.person || '');
    if (!person || person.length > MAX_KEY_CHARS) return json({ ok: false }, 400);
    const res = await doCall(env, `person:${person}`, 'person/revoke-all', {
      exceptSessionId: typeof body.exceptSessionId === 'string' ? body.exceptSessionId : '',
      includeTokens: body.includeTokens !== false,
      now: at,
    });
    if (res.removedHashes?.length) await doCall(env, 'lookup', 'lookup/unmap', { hashes: res.removedHashes, now: at });
    return json({ ok: true, revokedSessions: res.revokedSessions || 0, revokedTokens: res.revokedTokens || 0 });
  }

  if (action === 'device/start') {
    const deviceCode = randomKey(32);
    const deviceHash = await sha256(deviceCode);
    const name = cleanLabel(body.name, 60) || 'Castle app';
    for (let tries = 0; tries < 4; tries++) {
      const code = userCode();
      const userHash = await sha256(`user:${code}`);
      const res = await doCall(env, 'lookup', 'device/start', { deviceHash, userHash, name, now: at });
      if (res.ok) return json({ ok: true, deviceCode, userCode: code, name });
    }
    return json({ ok: false }, 503);
  }

  if (action === 'device/lookup') {
    const code = tidyUserCode(body.code);
    if (!code) return json({ found: false });
    const res = await doCall(env, 'lookup', 'device/lookup', { userHash: await sha256(`user:${code}`), now: at });
    return res.found ? json({ found: true, code, name: res.name, approved: !!res.approved }) : json({ found: false });
  }

  if (action === 'device/approve') {
    const code = tidyUserCode(body.code);
    const person = String(body.person || '');
    if (!code || !person) return json({ ok: false });
    const res = await doCall(env, 'lookup', 'device/approve', { userHash: await sha256(`user:${code}`), person, now: at });
    return json({ ok: !!res.ok, name: res.name || '' });
  }

  if (action === 'device/cancel') {
    const code = tidyUserCode(body.code);
    if (!code) return json({ ok: false });
    return json(await doCall(env, 'lookup', 'device/cancel', { userHash: await sha256(`user:${code}`), now: at }));
  }

  if (action === 'device/poll') {
    const deviceCode = typeof body.deviceCode === 'string' ? body.deviceCode : '';
    if (!deviceCode || deviceCode.length > MAX_KEY_CHARS) return json({ status: 'expired' });
    const res = await doCall(env, 'lookup', 'device/poll', { deviceHash: await sha256(deviceCode), now: at });
    if (res.status !== 'approved') return json({ status: res.status || 'expired' });
    // Mint an app token atomically once the device code is consumed.
    const token = randomKey(32);
    const id = randomKey(12);
    const hash = await sha256(token);
    const created = await doCall(env, `person:${res.person}`, 'person/token/create', { id, hash, name: res.name, now: at });
    await doCall(env, 'lookup', 'lookup/map', { hash, kind: 'app', person: res.person, expires: created.expires, now: at });
    if (created.evicted?.length) await doCall(env, 'lookup', 'lookup/unmap', { hashes: created.evicted, now: at });
    return json({ status: 'approved', token, tokenId: id, personId: res.person, name: res.name });
  }

  if (action === 'claim/create') {
    const castle = String(body.castle || '');
    if (!validCastleSegment(castle)) return json({ error: 'bad castle' }, 400);
    const code = randomKey(24);
    const res = await doCall(env, 'lookup', 'claim/create', { hash: await sha256(code), castle, now: at });
    return json({ ok: true, code, expiresIn: res.expiresIn });
  }

  if (action === 'claim/lookup') {
    const code = typeof body.code === 'string' ? body.code : '';
    if (!code || code.length > MAX_KEY_CHARS) return json({ found: false });
    return json(await doCall(env, 'lookup', 'claim/lookup', { hash: await sha256(code), now: at }));
  }

  if (action === 'claim/consume') {
    const code = typeof body.code === 'string' ? body.code : '';
    if (!code || code.length > MAX_KEY_CHARS) return json({ found: false });
    return json(await doCall(env, 'lookup', 'claim/consume', { hash: await sha256(code), now: at }));
  }

  if (action === 'pair/start') {
    const key = typeof body.key === 'string' ? body.key.toLowerCase() : '';
    if (!/^[0-9a-f]{64}$/.test(key)) return json({ error: 'bad key' }, 400);
    const pairCode = randomKey(32);
    const hash = await sha256(pairCode);
    for (let tries = 0; tries < 4; tries++) {
      const code = userCode();
      const res = await doCall(env, 'lookup', 'pair/start', { hash, userHash: await sha256(`pair:${code}`), key, host: body.host || '', place: body.place || '', now: at });
      if (res.ok) return json({ ok: true, pairCode, userCode: code, expiresIn: PAIR_SECONDS });
    }
    return json({ ok: false }, 503);
  }

  if (action === 'pair/lookup') {
    const code = tidyUserCode(body.code);
    if (!code) return json({ found: false });
    const res = await doCall(env, 'lookup', 'pair/lookup', { userHash: await sha256(`pair:${code}`), now: at });
    return res.found ? json({ found: true, code, host: res.host, place: res.place || '', approved: !!res.approved }) : json({ found: false });
  }

  if (action === 'pair/approve') {
    const code = tidyUserCode(body.code);
    const castle = String(body.castle || '');
    const person = String(body.person || '');
    if (!code || !validCastleSegment(castle) || !person || person.length > MAX_KEY_CHARS) return json({ ok: false });
    const res = await doCall(env, 'lookup', 'pair/approve', {
      userHash: await sha256(`pair:${code}`),
      castle,
      title: cleanLabel(body.title, 80) || castle,
      person,
      personName: body.personName || '',
      now: at,
    });
    return json(res.ok ? { ok: true, key: res.key } : { ok: false });
  }

  if (action === 'pair/undo') {
    const code = tidyUserCode(body.code);
    if (!code) return json({ ok: false });
    return json(await doCall(env, 'lookup', 'pair/undo', { userHash: await sha256(`pair:${code}`), now: at }));
  }

  if (action === 'pair/poll') {
    const pairCode = typeof body.pairCode === 'string' ? body.pairCode : '';
    if (!pairCode || pairCode.length > MAX_KEY_CHARS) return json({ status: 'expired' });
    return json(await doCall(env, 'lookup', 'pair/poll', { hash: await sha256(pairCode), saved: body.saved === true, now: at }));
  }

  if (action === 'nonce/consume') {
    const kind = String(body.kind || 'ticket');
    const nonce = typeof body.nonce === 'string' ? body.nonce : '';
    if (!nonce || nonce.length > MAX_KEY_CHARS) return json({ ok: false });
    const hash = await sha256(`${kind}:${nonce}`);
    return json(await doCall(env, 'lookup', 'nonce/consume', { hash, kind, exp: body.exp, now: at }));
  }

  return json({ error: 'unknown session action' }, 404);
}

// ---- VPC Door Proxy ----

function isStrippedHeader(lowerName) {
  return (
    lowerName === 'host' ||
    lowerName === 'forwarded' ||
    lowerName === 'x-edge-internal' ||
    lowerName.startsWith('x-castle-') ||
    lowerName.startsWith('x-forwarded-') ||
    lowerName.startsWith('cf-')
  );
}

/**
 * Where Cloudflare places the visitor, "City, CC" (or just "CC"), percent-encoded so a city
 * like São Paulo stays a valid header. The box shows it beside the IP in sign-in alerts.
 */
function visitorPlace(request) {
  // request.cf when Cloudflare hands it over; its own location headers otherwise (the Pages
  // front passes the request on, and these are set by Cloudflare, like CF-Connecting-IP).
  const cf = request.cf || {};
  const pick = (value, header) => (typeof value === 'string' && value.trim()) || (request.headers.get(header) || '').trim();
  const city = pick(cf.city, 'CF-IPCity');
  const country = pick(cf.country, 'CF-IPCountry').replace(/^XX$/, '').replace(/^T1$/, 'Tor');
  const place = [city, country].filter(Boolean).join(', ').slice(0, 80);
  return place ? encodeURIComponent(place) : '';
}

function payloadTooLarge(request) {
  const accept = request.headers.get('Accept') || '';
  const url = new URL(request.url);
  if (accept.includes('application/json') || url.pathname.includes('/api/')) {
    return json({ error: 'Upload too large. Files sent through the public door are limited to 100 MB per request.' }, 413);
  }
  const html = `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Upload too large</title></head><body style="font-family:system-ui,sans-serif;max-width:460px;margin:10vh auto;padding:0 20px"><h1>Upload too large</h1><p>Requests through the public door are limited to 100 MB. Use chunked uploads or smaller files.</p></body></html>`;
  return new Response(html, {
    status: 413,
    headers: { 'Content-Type': 'text/html; charset=utf-8', 'Cache-Control': 'no-store', 'X-Content-Type-Options': 'nosniff' },
  });
}

async function handleDoorProxy(request, env) {
  const contentLength = Number(request.headers.get('Content-Length') || 0);
  if (Number.isFinite(contentLength) && contentLength > MAX_UPLOAD_BYTES) {
    return payloadTooLarge(request);
  }

  const url = new URL(request.url);
  const firstSlash = url.pathname.indexOf('/', 1);
  const castle = firstSlash < 0 ? url.pathname.slice(1) : url.pathname.slice(1, firstSlash);
  if (!validCastleSegment(castle)) {
    return json({ error: 'not found' }, 404);
  }

  const target = await boxTarget(env, castle);
  if (!target) {
    return json({ error: 'this castle is not ready: its box has not been linked yet' }, 503);
  }
  const { secret, reach } = target;
  if (!allowedRequest(request, env, castle, url)) return json({ error: 'forbidden' }, 403);
  const through = reach === 'uplink' ? uplinkOf(env, castle) : env?.DOOR;
  if (!through || typeof through.fetch !== 'function') {
    return json({ error: 'this castle tunnel is not connected' }, 503);
  }

  // Capture the real visitor IP from Cloudflare before stripping CF-* headers.
  const clientIp = (request.headers.get('CF-Connecting-IP') || '').trim();
  const outbound = new Headers();
  for (const [name, value] of request.headers.entries()) {
    if (!isStrippedHeader(name.toLowerCase())) outbound.append(name, value);
  }
  // No box is given castle.dogs.red's own cookies (the account session, Clerk's, the TV
  // door's). A self-hosted box sees only its own door cookie (uplinkGuard below); the owner's
  // box also its apps' own cookies, which the browser sends only under /<castle>/apps/<app>/.
  const own = reach === 'uplink' ? ownDoorCookies(request.headers.get('Cookie')) : boxCookies(request.headers.get('Cookie'));
  if (own) outbound.set('Cookie', own);
  else outbound.delete('Cookie');
  if (reach === 'uplink' && wantsEventStream(request)) return liveOff(request);
  if (clientIp) outbound.set('X-Forwarded-For', clientIp);
  const place = visitorPlace(request);
  if (place) outbound.set('X-Castle-Place', place);
  outbound.set('X-Forwarded-Host', canonicalHost(env));
  outbound.set('X-Forwarded-Proto', 'https');

  const pathAndQuery = `${url.pathname}${url.search}`;
  const secs = nowOf(env);
  outbound.set('X-Castle-Edge', await signEdgeHeader(secret, secs, request.method, pathAndQuery));

  const method = request.method.toUpperCase();
  const upstreamUrl = `${doorOrigin(env)}${pathAndQuery}`;
  const init = {
    method,
    headers: outbound,
    redirect: 'manual',
  };
  if (method !== 'GET' && method !== 'HEAD') {
    init.body = request.body;
    // Required by Node.js Undici when passing a ReadableStream body; harmless in Workers.
    if (request.body) init.duplex = 'half';
  }

  try {
    const res = await through.fetch(new Request(upstreamUrl, init));
    if (reach === 'uplink') return uplinkGuard(res, castle, env, request);
    if (!res.headers.has('Set-Cookie')) return res;
    // Even the owner's box sets cookies only inside its own castle's path.
    const headers = new Headers(res.headers);
    headers.delete('Set-Cookie');
    for (const line of setCookiesOf(res)) if (castleCookie(line, castle)) headers.append('Set-Cookie', line);
    return new Response(res.body, { status: res.status, statusText: res.statusText, headers, webSocket: res.webSocket });
  } catch {
    return json({ error: 'This castle could not be reached right now. Check that its box is online.' }, 502);
  }
}

// ---- What a self-hosted (uplink) box may send to a browser at castle.dogs.red ----
//
// Its answers share castle.dogs.red's origin, so none of them may run anything there or touch
// another castle's or the account's cookies (notes/self-host.md, "Untrusted boxes"):
// - only its own door cookie goes to it, and only that cookie, path-scoped to /<castle>/, may
//   come back;
// - every answer is `Content-Security-Policy: sandbox` (no script, an opaque origin) and
//   nosniff; a file a browser would render as a page is a download;
// - headers that reach past the castle are dropped (Clear-Site-Data, Refresh, ...), and a
//   redirect may only go somewhere inside the castle;
// - the app page itself (/<castle>/ and its scripts) is castle.dogs.red's own build, never the
//   box's (accounts/lib/routes.js `uplinkShell`);
// - live updates (text/event-stream) are off: they would keep the castle's object awake.

const DOOR_COOKIE = '__Secure-castle';
const ACTIVE_TYPES = /^(text\/html|application\/xhtml\+xml|text\/xml|application\/xml|text\/xsl|application\/x-shockwave-flash|application\/pdf|multipart\/)|\+xml\b/i;
const SCRIPT_TYPES = /(java|ecma)script|wasm|x-javascript|jscript|livescript/i;
// Only these headers come back from a box: anything else (NEL, Report-To, HSTS, Alt-Svc,
// Accept-CH, Speculation-Rules, ...) could set a policy for all of castle.dogs.red.
const ALLOWED_FROM_BOX = new Set([
  'content-type',
  'content-length',
  'content-disposition',
  'content-range',
  'content-encoding',
  'content-language',
  'accept-ranges',
  'etag',
  'last-modified',
  'cache-control',
  'expires',
  'vary',
  'date',
  'retry-after',
  'www-authenticate',
]);
const fromBox = (name) => {
  const n = name.toLowerCase();
  return ALLOWED_FROM_BOX.has(n) || (n.startsWith('x-castle-') && n !== 'x-castle-edge') || n.startsWith('access-control-');
};

// ---- Every castle shares castle.dogs.red: paths keep them apart ----
//
// Castles are castle.dogs.red/<castle> (one origin, no per-castle host). What keeps one
// castle's box from another castle and from the account (notes/zero-trust.md, "One origin"):
// cookies scoped to /<castle>/ and never castle.dogs.red's own; a browser write must come from
// castle.dogs.red's own page (no box page can run script there: uplinkGuard); the apps talk to
// the box end to end (door/seal.rs) and sign with a key the box approved (door/devices.rs).

/** castle.dogs.red's own cookies (the account session, Clerk's, the TV door): never to a box. */
const SITE_COOKIE = /^(__host-|__secure-(?!castle$)|__session|__client|__clerk|__refresh|castle_tv)/i;

/** The visitor's cookies the owner's box may see: everything but castle.dogs.red's own. */
export function boxCookies(header) {
  return String(header || '')
    .split(';')
    .map((part) => part.trim())
    .filter((part) => part.includes('=') && !SITE_COOKIE.test(part.slice(0, part.indexOf('=')).trim()))
    .join('; ');
}

/** A Set-Cookie any box may send: path-scoped inside its castle, no Domain, never a site name. */
export function castleCookie(line, castle) {
  const [pair, ...attrs] = String(line || '').split(';').map((part) => part.trim());
  const name = pair.slice(0, pair.indexOf('=')).trim();
  if (!name || (SITE_COOKIE.test(name) && name !== DOOR_COOKIE)) return false;
  let path = '';
  let sawPath = false;
  for (const attr of attrs) {
    const [key, ...rest] = attr.split('=');
    const field = key.trim().toLowerCase();
    if (field === 'domain') return false;
    if (field === 'path') {
      if (sawPath) return false;
      sawPath = true;
      path = rest.join('=').trim();
    }
  }
  if (path.includes('..') || path.includes('%') || path.includes('\\')) return false;
  return path === `/${castle}` || path.startsWith(`/${castle}/`);
}

const setCookiesOf = (res) => (typeof res.headers.getSetCookie === 'function' ? res.headers.getSetCookie() : [res.headers.get('Set-Cookie')].filter(Boolean));

/**
 * A browser's write (any method but GET, HEAD, OPTIONS, or a WebSocket) that carries cookies
 * must come from castle.dogs.red's own page. An installed app sends no cookies (its Origin is
 * the app's own, or none); its calls carry their own proof (bearer, ticket, sealed channel).
 * Entering by a ticket link is a plain navigation.
 */
export function allowedRequest(request, env, castle, url = new URL(request.url)) {
  const origin = request.headers.get('Origin');
  const upgrade = request.headers.has('Upgrade');
  const write = upgrade || !['GET', 'HEAD', 'OPTIONS'].includes(request.method);
  if (url.pathname === `/${castle}/enter` && request.method === 'GET') {
    const mode = request.headers.get('Sec-Fetch-Mode');
    return !upgrade && (!mode || mode === 'navigate') && (origin === null || origin === siteOf(env));
  }
  if (!write || origin === siteOf(env)) return true;
  if (request.headers.has('Cookie')) return false;
  if (origin === null) return !request.headers.has('Sec-Fetch-Site') || !!bearer(request);
  return isAppOrigin(origin);
}

/** The visitor's cookies a box may see: its own door cookie only. */
export function ownDoorCookies(header) {
  return String(header || '')
    .split(';')
    .map((part) => part.trim())
    .filter((part) => part.startsWith(`${DOOR_COOKIE}=`))
    .join('; ');
}

/** A Set-Cookie a box may send: its door cookie, path-scoped to its castle, no Domain. */
export function allowedBoxCookie(line, castle) {
  const [pair, ...attrs] = String(line || '').split(';').map((part) => part.trim());
  if (!pair.startsWith(`${DOOR_COOKIE}=`)) return false;
  let path = '';
  let sawPath = false;
  for (const attr of attrs) {
    const [key, ...rest] = attr.split('=');
    const name = key.trim().toLowerCase();
    if (name === 'domain') return false;
    if (name === 'path') {
      if (sawPath) return false;
      sawPath = true;
      path = rest.join('=').trim();
    }
  }
  if (path.includes('..') || path.includes('%') || path.includes('\\')) return false;
  return path === `/${castle}/` || path === `/${castle}`;
}

function wantsEventStream(request) {
  return (request.headers.get('Accept') || '').toLowerCase().includes('text/event-stream');
}

function liveOff(request) {
  const headers = { 'Content-Type': 'application/json; charset=utf-8', 'Cache-Control': 'no-store', 'X-Castle-Live': 'off' };
  // The desktop and phone apps ask from their own origin: they must be able to read this.
  // Nothing in it is private, and no credentials go with it.
  const origin = request?.headers.get('Origin');
  if (origin) Object.assign(headers, { 'Access-Control-Allow-Origin': origin, 'Access-Control-Expose-Headers': 'X-Castle-Live', Vary: 'Origin' });
  return new Response(JSON.stringify({ error: 'Live updates are off on self-hosted castles: ask again in a while.', live: false }), { status: 409, headers });
}

/** A redirect from a box may only stay inside its castle. */
function insideCastle(location, castle, env) {
  try {
    const base = `https://${canonicalHost(env)}`;
    const to = new URL(location, `${base}/${castle}/`);
    return to.origin === base && (to.pathname === `/${castle}` || to.pathname.startsWith(`/${castle}/`)) ? `${to.pathname}${to.search}${to.hash}` : null;
  } catch {
    return null;
  }
}

export function uplinkGuard(res, castle, env, request) {
  const type = res.headers.get('Content-Type') || '';
  if (type.toLowerCase().startsWith('text/event-stream')) {
    try {
      res.body?.cancel();
    } catch {
      /* already done */
    }
    return liveOff(request);
  }
  const headers = new Headers();
  for (const [name, value] of res.headers) {
    if (fromBox(name)) headers.append(name, value);
  }
  for (const line of setCookiesOf(res)) if (allowedBoxCookie(line, castle)) headers.append('Set-Cookie', line);
  const location = res.headers.get('Location');
  if (location) {
    const inside = insideCastle(location, castle, env);
    headers.set('Location', inside || `/${castle}/`);
  }
  // No script a page on castle.dogs.red could load: nosniff then refuses it as text.
  if (!type) headers.set('Content-Type', 'application/octet-stream');
  else if (SCRIPT_TYPES.test(type)) headers.set('Content-Type', 'text/plain; charset=utf-8');
  headers.set('Content-Security-Policy', 'sandbox');
  headers.set('X-Content-Type-Options', 'nosniff');
  headers.set('Cross-Origin-Resource-Policy', 'same-origin');
  // Anything a browser would render as a page is a download, but for the box's own short
  // error pages (link expired, busy), which the sandbox above already keeps script-free.
  const errorPage = res.status >= 400 && /^text\/html/i.test(type);
  // An error page shows as its words only: no styled page at a castle.dogs.red address.
  if (errorPage) headers.set('Content-Type', 'text/plain; charset=utf-8');
  else if (!type || ACTIVE_TYPES.test(type)) {
    // Its file name is kept; "inline" is not.
    const given = res.headers.get('Content-Disposition') || '';
    headers.set('Content-Disposition', /^\s*attachment/i.test(given) ? given : `attachment${given.replace(/^\s*[^;]*/, '')}`);
  }
  return new Response(res.body, { status: res.status, statusText: res.statusText, headers });
}

// ---- Uplink: a paired box's own WebSocket (uplink.js) ----

function uplinkOf(env, castle) {
  if (!env?.UPLINK) return null;
  return env.UPLINK.get(env.UPLINK.idFromName(castle));
}

/**
 * `/_uplink/<castle>/connect` hands the box's WebSocket to its castle's BoxUplink (Pages has
 * checked the box's signature); `/nudge` tells the box to look for join requests now;
 * `/state` says whether the box is connected. Internal only.
 */
async function handleUplinkRpc(request, env, rest) {
  if (request.headers.get('X-Edge-Internal') !== '1') return json({ error: 'forbidden' }, 403);
  const [castle, op] = rest.split('/');
  if (!validCastleSegment(castle) || !['connect', 'nudge', 'state'].includes(op)) return json({ error: 'not found' }, 404);
  const stub = uplinkOf(env, castle);
  if (!stub) return json({ error: 'uplink not bound' }, 503);
  if (op === 'connect') forgetTarget(castle);
  const headers = new Headers();
  if (op === 'connect') headers.set('Upgrade', request.headers.get('Upgrade') || '');
  return stub.fetch(new Request(`https://uplink.internal/_uplink/${op}`, { method: 'GET', headers }));
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (url.pathname.startsWith('/_sessions/')) {
      return handleSessionRpc(request, env, url.pathname.slice('/_sessions/'.length));
    }
    if (url.pathname.startsWith('/_uplink/')) {
      return handleUplinkRpc(request, env, url.pathname.slice('/_uplink/'.length));
    }
    return handleDoorProxy(request, env);
  },
};
