// Run by castled's test (door/seal_tests.rs, the_apps_client_talks_to_this_box): this app's
// sealed channel against a real box. node seal.interop.mjs <door base> <app ticket> <device key, PKCS#8 hex>
// Prints one JSON line of what it found.
import { Channel, SealError, memoryPins, pinFromHello, hex, CHANGED } from './seal.js';
import { proveDevice } from './device-key.js';

const [base, ticket, pkcs8] = process.argv.slice(2);
const castle = new URL(base).pathname.split('/')[1];
const store = memoryPins();
const out = {};

// Straight from the box on this computer (as the app beside its box would): pinned as checked.
const hello = await (await fetch(`${base}/api/v1/hello`)).json();
await pinFromHello(hello.seal, { verified: true, store });
out.pinned = (await store.get(castle)).key;

// This device's key (the box was told to allow it), as device-key.js gives one.
const bytes = Uint8Array.from(pkcs8.match(/../g), (b) => parseInt(b, 16));
const privateKey = await crypto.subtle.importKey('pkcs8', bytes, { name: 'ECDSA', namedCurve: 'P-256' }, true, ['sign']);
const jwk = await crypto.subtle.exportKey('jwk', privateKey);
const publicKey = await crypto.subtle.importKey('jwk', { kty: 'EC', crv: 'P-256', x: jwk.x, y: jwk.y }, { name: 'ECDSA', namedCurve: 'P-256' }, true, ['verify']);
out.device = hex(new Uint8Array(await crypto.subtle.exportKey('raw', publicKey)));
const key = {
  publicKey: out.device,
  sign: async (data) => hex(new Uint8Array(await crypto.subtle.sign({ name: 'ECDSA', hash: 'SHA-256' }, privateKey, data))),
};
const device = async () => key;

const ch = new Channel({ base, pins: store, device });
// Sign in as the app does (cloud.js enterDoor): challenge, signature, session; all sealed.
const post = async (path, body) => (await ch.fetch(`${base}/api/v1${path}`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) })).json();
const entered = await proveDevice(base, { mode: 'app', t: ticket, device: 'node' }, post, device);
const auth = { Authorization: `Bearer ${entered.session}` };
out.hello = (await (await ch.fetch(`${base}/api/v1/hello`)).json()).name;
out.me = (await ch.fetch(`${base}/api/v1/me`, { headers: auth })).status;

const file = new Uint8Array(200_000).map((_, i) => (i * 13) & 255);
const put = await ch.fetch(`${base}/api/v1/upload?parent=Shared&name=from-node.bin`, { method: 'PUT', headers: auth, body: new Blob([file]) });
out.put = put.status;
const part = await ch.fetch(`${base}/api/v1/file?path=Shared/from-node.bin`, { headers: { ...auth, Range: 'bytes=1000-70999' } });
const got = new Uint8Array(await part.arrayBuffer());
out.range = part.status === 206 && got.length === 70_000 && got.every((b, i) => b === file[1000 + i]);

// A relay that changes one byte of an answer is caught.
const evil = new Channel({
  base,
  pins: store,
  fetch: async (url, init) => {
    const res = await fetch(url, init);
    if (!String(url).endsWith('/api/v1/seal')) return res;
    const bytes = new Uint8Array(await res.arrayBuffer());
    bytes[bytes.length - 5] ^= 1;
    return new Response(bytes, { status: res.status, headers: res.headers });
  },
});
try {
  await (await evil.fetch(`${base}/api/v1/hello`)).text();
  out.altered = false;
} catch (err) {
  out.altered = err instanceof SealError && err.kind === 'altered';
}

// A box that is not the pinned one is refused before anything is sent.
const other = memoryPins();
await other.set(castle, { key: `04${'ab'.repeat(64)}`, verified: true });
try {
  await new Channel({ base, pins: other }).fetch(`${base}/api/v1/hello`);
  out.changed = false;
} catch (err) {
  out.changed = err.message === CHANGED;
}

console.log(JSON.stringify(out));
