// Test helpers: a D1 stand-in over Node's own SQLite (no packages) with the real migrations
// applied, a real SessionStore SQLite Durable Object harness + real castle-edge worker,
// a fake Clerk (keys, tokens, users), box-request signer, and Pages request builders.

import { readFileSync, readdirSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { b64url, fromHex, hex, hmac, sha256 } from '../lib/util.js';
import edgeWorker, { SessionStore } from '../edge/worker.js';

const here = dirname(fileURLToPath(import.meta.url));
export const MIGRATIONS = join(here, '..', 'migrations');

const value = (v) => (v === true ? 1 : v === false ? 0 : v);

/** A D1-shaped database in memory: prepare/bind/first/all/run and batch, foreign keys on. */
export function makeD1() {
  const sql = new DatabaseSync(':memory:');
  sql.exec('PRAGMA foreign_keys = ON');
  for (const file of readdirSync(MIGRATIONS).filter((f) => f.endsWith('.sql')).sort()) {
    sql.exec(readFileSync(join(MIGRATIONS, file), 'utf8'));
  }
  const statement = (text, args) => ({
    bind: (...given) => statement(text, given.map(value)),
    first: async () => {
      const row = sql.prepare(text).get(...args);
      return row ? { ...row } : null;
    },
    all: async () => ({ results: sql.prepare(text).all(...args).map((row) => ({ ...row })) }),
    run: async () => {
      const info = sql.prepare(text).run(...args);
      return { success: true, meta: { changes: Number(info.changes) } };
    },
    runNow: () => sql.prepare(text).run(...args),
  });
  return {
    sql,
    prepare: (text) => statement(text, []),
    batch: async (list) => {
      sql.exec('BEGIN');
      try {
        const out = list.map((s) => s.runNow());
        sql.exec('COMMIT');
        return out;
      } catch (err) {
        sql.exec('ROLLBACK');
        throw err;
      }
    },
  };
}

/**
 * In-memory SQLite Durable Object namespace running the REAL SessionStore class from
 * accounts/edge/worker.js, using Node's built-in node:sqlite DatabaseSync.
 */
export function makeSessionsNamespace(edgeEnvRef) {
  const instances = new Map();
  const dbs = new Map();

  function makeSqlApi(db) {
    return {
      exec(query, ...args) {
        const stmt = db.prepare(query);
        const trimmed = query.trim().toUpperCase();
        const isSelect = trimmed.startsWith('SELECT') || /\bRETURNING\b/i.test(query);
        const rows = isSelect ? stmt.all(...args.map(value)).map((r) => ({ ...r })) : (stmt.run(...args.map(value)), []);
        return {
          toArray: () => rows,
          one: () => {
            if (rows.length !== 1) throw new Error(`expected 1 row, got ${rows.length}`);
            return rows[0];
          },
          [Symbol.iterator]: () => rows[Symbol.iterator](),
        };
      },
    };
  }

  return {
    dbs,
    idFromName: (name) => ({ name }),
    get(id) {
      if (!instances.has(id.name)) {
        const db = new DatabaseSync(':memory:');
        dbs.set(id.name, db);
        const ctx = { storage: { sql: makeSqlApi(db) } };
        instances.set(id.name, new SessionStore(ctx, edgeEnvRef.current));
      }
      const inst = instances.get(id.name);
      return {
        fetch: (url, init) => inst.fetch(url instanceof Request ? url : new Request(url, init)),
      };
    },
  };
}

/**
 * Real castle-edge Service Binding harness: runs accounts/edge/worker.js with real SQLite
 * SessionStore DOs and an optional mock VPC DOOR fetcher.
 */
export function makeEdge({ doorBoxKeys = JSON.stringify({ home: [BOX_KEY] }), doorFetch, allowTestClock = true, db = null, uplinkFetch = null } = {}) {
  const received = [];
  const defaultDoorFetch = async (request) => {
    received.push({
      url: request.url,
      method: request.method,
      headers: Object.fromEntries(request.headers.entries()),
      body: request.method === 'GET' || request.method === 'HEAD' ? '' : await request.text(),
    });
    return new Response(JSON.stringify({ ok: true, path: new URL(request.url).pathname }), {
      status: 200,
      headers: { 'Content-Type': 'application/json' },
    });
  };
  const edgeEnvRef = { current: null };
  const sessions = makeSessionsNamespace(edgeEnvRef);
  const edgeEnv = {
    DOOR_BOX_KEYS: doorBoxKeys,
    SESSIONS: sessions,
    DOOR: { fetch: doorFetch || defaultDoorFetch },
    ALLOW_TEST_CLOCK: allowTestClock ? '1' : '0',
  };
  // A paired box's uplink: every castle's stub hands its requests to `uplinkFetch(castle, request)`.
  const uplinks = [];
  if (db) edgeEnv.DB = db;
  if (uplinkFetch) {
    edgeEnv.UPLINK = {
      idFromName: (name) => ({ name }),
      get: (id) => ({
        fetch: async (request) => {
          uplinks.push({ castle: id.name, url: request.url, headers: Object.fromEntries(request.headers.entries()) });
          return uplinkFetch(id.name, request);
        },
      }),
    };
  }
  edgeEnvRef.current = edgeEnv;
  return {
    sessions,
    edgeEnv,
    received,
    uplinks,
    fetch: (input, init) => {
      const request = input instanceof Request ? input : new Request(input, init);
      return edgeWorker.fetch(request, edgeEnv);
    },
  };
}

export const FAPI = 'fake-instance-1.clerk.accounts.dev';
export const PUBLISHABLE = `pk_test_${Buffer.from(`${FAPI}$`).toString('base64')}`;
export const BOX_KEY = 'ab'.repeat(32);

export function makeEnv(db, extra = {}) {
  const doorBoxKeys = extra.DOOR_BOX_KEYS ?? JSON.stringify({ home: [BOX_KEY] });
  const edge = extra.EDGE === undefined ? makeEdge({ doorBoxKeys }) : extra.EDGE;
  return {
    DB: db,
    EDGE: edge,
    CLERK_PUBLISHABLE_KEY: PUBLISHABLE,
    CLERK_SECRET_KEY: 'sk_test_not_a_real_key',
    DOOR_BOX_KEYS: doorBoxKeys,
    ALLOW_TEST_CLOCK: '1',
    ...extra,
  };
}

/** An RSA key pair as Clerk's instance would have, and its JWKS. */
export async function makeKeys(kid = 'ins_test_key') {
  const pair = await crypto.subtle.generateKey({ name: 'RSASSA-PKCS1-v1_5', modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: 'SHA-256' }, true, ['sign', 'verify']);
  const jwk = await crypto.subtle.exportKey('jwk', pair.publicKey);
  return { kid, privateKey: pair.privateKey, jwks: { keys: [{ use: 'sig', kty: 'RSA', kid, alg: 'RS256', n: jwk.n, e: jwk.e }] } };
}

const enc = (obj) => b64url(new TextEncoder().encode(JSON.stringify(obj)));

/** A session token the way Clerk signs one. Default azp is canonical https://castle.dogs.red. */
export async function makeToken(keys, claims = {}, head = {}) {
  const at = Math.floor(Date.now() / 1000);
  const header = enc({ alg: 'RS256', kid: keys.kid, typ: 'JWT', ...head });
  const payload = enc({ iss: `https://${FAPI}`, sub: 'user_test1', azp: 'https://castle.dogs.red', sid: 'sess_1', iat: at - 5, nbf: at - 10, exp: at + 60, v: 2, sts: 'active', ...claims });
  const sig = await crypto.subtle.sign('RSASSA-PKCS1-v1_5', keys.privateKey, new TextEncoder().encode(`${header}.${payload}`));
  return `${header}.${payload}.${b64url(sig)}`;
}

/** A fetch that answers as Clerk's instance (JWKS) and Backend API (users) would. */
export function fakeClerkFetch(keys, users = {}) {
  const calls = [];
  const fetcher = async (url, init = {}) => {
    calls.push(String(url));
    if (String(url) === `https://${FAPI}/.well-known/jwks.json`) return Response.json(keys.jwks);
    const user = /^https:\/\/api\.clerk\.com\/v1\/users\/([A-Za-z0-9_]+)$/.exec(String(url));
    if (user) {
      if (init.headers?.Authorization !== 'Bearer sk_test_not_a_real_key') return new Response('no', { status: 401 });
      return users[user[1]] ? Response.json(users[user[1]]) : new Response('missing', { status: 404 });
    }
    return new Response('not here', { status: 404 });
  };
  fetcher.calls = calls;
  return fetcher;
}

/** Builds a box-signed request to /api/door/box/<rest>. */
export async function boxReq(url, { method = 'POST', castle = 'home', secretHex = BOX_KEY, body = '' } = {}) {
  const text = typeof body === 'string' ? body : JSON.stringify(body);
  const parsed = new URL(url);
  const time = Math.floor(Date.now() / 1000);
  const signed = `castle-box\n${castle}\n${time}\n${method}\n${parsed.pathname}${parsed.search}\n${await sha256(text)}`;
  const sig = hex(await hmac(fromHex(secretHex), signed));
  const init = {
    method,
    headers: {
      'CF-Connecting-IP': '203.0.113.9',
      'X-Castle-Name': castle,
      'X-Castle-Time': String(time),
      'X-Castle-Sig': sig,
    },
  };
  if (method !== 'GET' && method !== 'HEAD') {
    init.body = text;
    init.headers['Content-Type'] = 'application/json';
  }
  return new Request(url, init);
}

/** A request as Pages hands it over. */
export function req(url, { method = 'GET', headers = {}, body } = {}) {
  const init = { method, headers: { 'CF-Connecting-IP': '203.0.113.9', ...headers } };
  if (body !== undefined) {
    if (typeof body === 'string') init.body = body;
    else {
      init.body = JSON.stringify(body);
      init.headers['Content-Type'] = 'application/json';
    }
  }
  return new Request(url, init);
}

/** Extracts `name=value` from a Set-Cookie response header. */
export function extractCookie(res, name = '__Host-door') {
  const headers = typeof res.headers.getSetCookie === 'function' ? res.headers.getSetCookie() : [res.headers.get('Set-Cookie') || ''];
  for (const h of headers) {
    if (h.startsWith(`${name}=`)) return h.split(';')[0];
  }
  return '';
}

export const nextFn = () => new Response('static site', { status: 200, headers: { 'X-Static': '1' } });

/** Adds a castle row (as its box's POST box/castle would). */
export async function addCastle(db, name = 'home', title = 'Home', door = `https://castle.dogs.red/${name}`) {
  await db.prepare('INSERT INTO castles (name, title, door, created) VALUES (?, ?, ?, unixepoch())').bind(name, title, door).run();
}

/** Adds a person row directly to D1 for tests. */
export async function addPerson(db, { id = 'person_1', name = 'Sam Doe', handle = 'samdoe', providers = 'google,password' } = {}) {
  await db.prepare('INSERT INTO people (id, name, handle, providers, created) VALUES (?, ?, ?, ?, unixepoch())').bind(id, name, handle, providers).run();
  return { id, name, handle, providers };
}

/** Decodes a ticket's payload. */
export function ticketClaims(ticket) {
  return JSON.parse(Buffer.from(ticket.split('.')[0], 'base64url').toString('utf8'));
}
