// Test helpers: a D1 stand-in over Node's own SQLite (no packages) with the real migrations
// applied, a fake Clerk (keys, tokens, users), and requests the way Pages hands them over.

import { readFileSync, readdirSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { b64url } from '../lib/util.js';

const here = dirname(fileURLToPath(import.meta.url));
export const MIGRATIONS = join(here, '..', 'migrations');

const value = (v) => (v === true ? 1 : v === false ? 0 : v);

/** A D1-shaped database in memory: prepare/bind/first/all/run and batch, foreign keys on. */
export function makeD1() {
  const sql = new DatabaseSync(':memory:');
  sql.exec('PRAGMA foreign_keys = ON');
  for (const file of readdirSync(MIGRATIONS).filter((f) => f.endsWith('.sql')).sort()) sql.exec(readFileSync(join(MIGRATIONS, file), 'utf8'));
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

export const FAPI = 'fake-instance-1.clerk.accounts.dev';
export const PUBLISHABLE = `pk_test_${Buffer.from(`${FAPI}$`).toString('base64')}`;
export const BOX_KEY = 'ab'.repeat(32);

export function makeEnv(db, extra = {}) {
  return { DB: db, CLERK_PUBLISHABLE_KEY: PUBLISHABLE, CLERK_SECRET_KEY: 'sk_test_not_a_real_key', DOOR_BOX_KEYS: JSON.stringify({ home: [BOX_KEY] }), ...extra };
}

/** An RSA key pair as Clerk's instance would have, and its JWKS. */
export async function makeKeys(kid = 'ins_test_key') {
  const pair = await crypto.subtle.generateKey({ name: 'RSASSA-PKCS1-v1_5', modulusLength: 2048, publicExponent: new Uint8Array([1, 0, 1]), hash: 'SHA-256' }, true, ['sign', 'verify']);
  const jwk = await crypto.subtle.exportKey('jwk', pair.publicKey);
  return { kid, privateKey: pair.privateKey, jwks: { keys: [{ use: 'sig', kty: 'RSA', kid, alg: 'RS256', n: jwk.n, e: jwk.e }] } };
}

const enc = (obj) => b64url(new TextEncoder().encode(JSON.stringify(obj)));

/** A session token the way Clerk signs one. */
export async function makeToken(keys, claims = {}, head = {}) {
  const at = Math.floor(Date.now() / 1000);
  const header = enc({ alg: 'RS256', kid: keys.kid, typ: 'JWT', ...head });
  const payload = enc({ iss: `https://${FAPI}`, sub: 'user_test1', azp: 'https://c.dogs.red', sid: 'sess_1', iat: at - 5, nbf: at - 10, exp: at + 60, v: 2, sts: 'active', ...claims });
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

export const nextFn = () => new Response('static site', { status: 200, headers: { 'X-Static': '1' } });

/** Adds a castle row (as its box's POST box/castle would). */
export async function addCastle(db, name = 'home', title = 'Home', door = 'https://box.tail0000.ts.net:8443') {
  await db.prepare('INSERT INTO castles (name, title, door, created) VALUES (?, ?, ?, unixepoch())').bind(name, title, door).run();
}

/** Decodes a ticket's payload. */
export function ticketClaims(ticket) {
  return JSON.parse(Buffer.from(ticket.split('.')[0], 'base64url').toString('utf8'));
}
