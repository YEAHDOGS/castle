// Shared by the installed app, Pages entry screen and the VPC apps worker.
// Keep the private CryptoKey in IndexedDB. Only sign() leaves this module.
const utf8 = (s) => new TextEncoder().encode(s);
const hex = (bytes) => Array.from(new Uint8Array(bytes), (b) => b.toString(16).padStart(2, '0')).join('');
const hash = async (bytes) => hex(await crypto.subtle.digest('SHA-256', bytes));
const request = (op) => new Promise((resolve, reject) => {
  op.onsuccess = () => resolve(op.result);
  op.onerror = () => reject(op.error);
});

let database;
async function db() {
  if (!database) {
    const open = indexedDB.open('castle-device-v1', 1);
    open.onupgradeneeded = () => open.result.createObjectStore('keys');
    database = request(open);
  }
  return database;
}

async function save(name, value, onlyIfMissing = false) {
  const tx = (await db()).transaction('keys', 'readwrite');
  const store = tx.objectStore('keys');
  // Two tabs on the first visit must converge on the same key pair.
  const done = new Promise((resolve, reject) => {
    tx.oncomplete = resolve;
    tx.onabort = () => reject(tx.error);
  });
  if (onlyIfMissing) {
    const read = store.get(name);
    read.onsuccess = () => { if (!read.result) store.add(value, name); };
  } else store.put(value, name);
  await done;
}

async function read(name) {
  return request((await db()).transaction('keys').objectStore('keys').get(name));
}

let current;
async function load() {
  let pair = await read('device');
  if (!pair) {
    const generated = await crypto.subtle.generateKey({ name: 'ECDSA', namedCurve: 'P-256' }, false, ['sign', 'verify']);
    await save('device', generated, true);
    pair = await read('device');
  }
  if (pair.privateKey.extractable) throw new Error('Insecure device key');
  return {
    publicKey: hex(await crypto.subtle.exportKey('raw', pair.publicKey)),
    sign: async (bytes) => hex(await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, pair.privateKey, bytes)),
  };
}

export function deviceKey() {
  return current ??= load().catch((error) => { current = undefined; throw error; });
}

export const deviceCode = async (key) => (await hash(utf8(key.publicKey))).slice(0, 10);

export async function proveDevice(base, fields, post, getKey = deviceKey) {
  const key = await getKey();
  const { nonce } = await post('/enter', { ...fields, publicKey: key.publicKey });
  if (!/^[a-f0-9]{64}$/.test(nonce)) throw new Error('Invalid device challenge');
  const castle = new URL(base).pathname.slice(1);
  const digest = await hash(utf8(fields.t || fields.join || ''));
  const signature = await key.sign(utf8(['castle-device-v1', castle, fields.mode, digest, key.publicKey, nonce].join('\n')));
  const answer = await post('/prove', { nonce, signature });
  if (answer.pending) return { pending: true, code: await deviceCode(key) };
  if (!answer.sessionId) throw new Error('Missing device binding');
  return answer;
}

// Session ids are public. A cookie's secret stays HttpOnly, a native session's
// secret never goes into the browser's key store.
async function slot(base, secret) {
  return 'session:' + base + ':' + (secret ? await hash(utf8(secret)) : 'cookie');
}

export async function rememberDevice(base, answer) {
  await save(await slot(base, answer.session), answer.sessionId);
}

export async function requestProof(key, sessionId, url, method, body, master = '') {
  const at = Math.floor(Date.now() / 1000);
  const nonce = hex(crypto.getRandomValues(new Uint8Array(16)));
  const bytes = body instanceof Blob ? await body.arrayBuffer() : typeof body === 'string' ? utf8(body) : body ?? new Uint8Array();
  const digest = await hash(bytes);
  const target = new URL(url);
  const signed = ['castle-request-v1', sessionId, at, nonce, method, target.pathname + target.search, master, digest].join('\n');
  return [at, nonce, digest, await key.sign(utf8(signed))].join('.');
}

const migrating = new Map();
async function binding(base, secret, fetcher) {
  const name = await slot(base, secret);
  const known = await read(name);
  if (known) return known;
  if (!migrating.has(name)) {
    const migrate = async () => {
      // Only live, pre-upgrade member sessions are eligible. Never send a
      // private token or an account token here.
      const post = async (path, body) => {
        const res = await fetcher(base + '/api/v1' + path, {
          method: 'POST', credentials: secret ? 'omit' : 'same-origin', cache: 'no-store',
          headers: { 'Content-Type': 'application/json', ...(secret ? { Authorization: 'Bearer ' + secret } : {}) },
          body: JSON.stringify(body),
        });
        if (!res.ok) throw Object.assign(new Error('Session expired'), { status: res.status });
        return res.json();
      };
      const answer = await proveDevice(base, { mode: 'migrate' }, post);
      await save(name, answer.sessionId);
      return answer.sessionId;
    };
    migrating.set(name, migrate().finally(() => migrating.delete(name)));
  }
  return migrating.get(name);
}

export async function doorFetch(base, url, init = {}, fetcher = fetch) {
  const headers = new Headers(init.headers);
  const secret = headers.get('Authorization')?.replace(/^Bearer /, '') || '';
  let id;
  try {
    id = await binding(base, secret, fetcher);
  } catch (e) {
    if ([401, 403, 404].includes(e.status)) return new Response(null, { status: 401 });
    throw e;
  }
  headers.set('Castle-Proof', await requestProof(await deviceKey(), id, url, init.method || 'GET', init.body, headers.get('X-Castle-Master') || ''));
  return fetcher(url, { ...init, headers });
}
