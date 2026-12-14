# Zero trust: castle.dogs.red never reads a castle

Goal: whoever runs castle.dogs.red (its Pages Functions, the castle-edge Worker, the BoxUplink
Durable Object, the Cloudflare account, or changed code in any of them) can't read a castle
owner's files or take over their sessions. castle.dogs.red introduces and relays. It doesn't
look inside.

Two parts:

- **The channel** (this file, built): end-to-end encryption between the Castle apps and the
  box. castle.dogs.red carries ciphertext.
- **Device keys** (another branch, `app/src/lib/device-key.js`, `castled/src/door/devices.rs`):
  each device has a non-extractable key, and the box approves it itself. The channel carries
  that key's proof (below).

## Threat model

| Who | Can | Can't (with the channel) |
| --- | --- | --- |
| castle.dogs.red's operator, Cloudflare, changed edge code | see which castle, when, and how many bytes; drop, delay or replay traffic; refuse service; mint door tickets (it holds the box's door secret) | read requests or answers (paths, files, headers, bearer sessions, tickets in sealed calls); change them undetected; replay a request; pass as the box once its key is pinned |
| The network (Wi-Fi, ISP) | same as today: TLS to Cloudflare | same |
| A stolen device | whatever its sessions open, until they're ended in Security | read the box's identity key (it never leaves the box) |
| A stolen box disk | everything on it (`seal.key` included) | |

What stays exposed, said plainly:

- **Sizes and timing.** Records are cut at 64 KiB, so the length of a file shows.
- **The web app.** At castle.dogs.red the JavaScript itself comes from castle.dogs.red. Changed
  JS could read everything it shows. The channel still keeps the relay's logs and the Durable
  Object blind, but only the installed apps (desktop, Android) are the strong path. Settings
  says so: "For the strongest privacy, use the Castle app."
- **The first contact.** A key first seen through castle.dogs.red could be the operator's own,
  if they were in the way from the very first call. Such a pin is kept as *not checked* until
  it's confirmed (below). A pinned key that changes stops the app. Nothing falls back to plain.
- **Tickets.** castle.dogs.red signs the door tickets with the box's door secret, so it can still
  let *someone* in as a person. Device keys approved on the box close that (the other branch).
  The channel hides each ticket and the session it is traded for, so the relay can't take one
  that a real person used.
- **Media and download links** (`<video src>`, an `<a href>` download) aren't fetched by the
  app's code, so they don't go through the channel yet. The relay sees their short-lived ticket
  and their bytes. Not done yet, see the end.
- **Old boxes and old apps** speak plain until updated (Rollout).

## The channel

Box: `castled/src/door/seal.rs`. App: `app/src/lib/seal.js`. Both follow
`castled/src/door/seal-vectors.json`. Primitives: P-256 ECDH and ECDSA, HKDF-SHA256 and
AES-256-GCM. The box uses `ring`; the apps use WebCrypto, which is the same in a browser, in
Tauri's webviews and in Android's.

Why this shape: `ring` can't keep a long-term ECDH private key, so the box's identity is a
**signing** key, and the handshake is SIGMA-style. It works like TLS 1.3 server authentication:
ephemeral ECDH on both sides, and the box signs the transcript. P-256 because WebCrypto has it
everywhere; X25519 and Ed25519 aren't there in every webview yet. Requests stay plain HTTP
requests to the door. Each one is an exchange of one session, so the uplink's streams, flow
control and daily share work as they did. The edge and the uplinkGuard see a POST of
`application/octet-stream` each way.

### Identity

- `seal.key` (PKCS#8, ECDSA P-256, mode 0600) is made the first time the box runs, beside
  `door.key` (the state folder, or the vault's `.castle`). It never leaves the box.
- `GET /api/v1/hello` names it: `seal: { v, castle, key (hex, 65 bytes), code }`.
- **Code**: 80 bits of SHA-256(`"castle-seal-key\n"` ‖ key) in Crockford base32, four groups of
  four (`7KQ2-...`). The box shows it in Settings > People > Box key when the app is on it at
  home. `sudo castle-pair` prints it once the box has run.

### Pinning (per castle name)

- **Checked**: heard straight from the box, never through castle.dogs.red. That means its
  /hello at a loopback, home-network (10/8, 172.16/12, 192.168/16), `.local`, tailnet
  (100.64/10, `*.ts.net`) or `localhost` address (`box.js` `learnBoxKey`, from `probeBox`,
  `connectBox`, the sign-ins, and the remembered box). Or the person typed the code the box shows
  (Settings, Box key, `checkCode`).
- **Not checked**: first seen in a handshake through castle.dogs.red. Kept (trust on first use),
  shown as NOT CHECKED with a field for the code.
- A handshake whose key isn't the pinned one fails with "This castle's key changed...". So
  does a pinned castle whose box says it has no channel (404 at `/seal/hello`): no downgrade.
- Kept in IndexedDB (`castle-seal` / `pins`) and mirrored in localStorage.

### Handshake: `POST /<castle>/api/v1/seal/hello`

```
app  -> [1][ce: P-256 ephemeral, 65 bytes uncompressed][cn: 32 random bytes]
box  -> [1][identity 65][be: P-256 ephemeral 65][sid 16][sig 64]

th   = SHA-256("castle-seal-v1\n" || u8 len(castle) || castle || identity || ce || cn || be || sid)
sig  = ECDSA-P256-SHA256(identity key, th), raw r||s
ss   = ECDH(ephemerals), the x-coordinate, 32 bytes
c2s  = HKDF-SHA256(salt = th, ikm = ss, info = "castle-seal-v1 c2s", 32)
s2c  = HKDF-SHA256(salt = th, ikm = ss, info = "castle-seal-v1 s2c", 32)
```

The app checks `identity` against its pin and `sig` over `th`, then forgets its ephemeral key.
A relay that swaps either ephemeral key can't produce the signature, and the castle name inside
`th` keeps one castle's answer from passing as another's. Forward secrecy comes from the
ephemeral keys: a stolen `seal.key` doesn't open past sessions.

The box keeps the session in memory: 2 h idle, 24 h at most, 4096 sessions. A box that
restarts forgets its sessions. The app gets `409 { seal: "again" }` (`X-Castle-Seal: again`),
makes a new session and sends the request once more.

### Exchange: `POST /<castle>/api/v1/seal`

```
request   [1][sid 16][n: u64 BE][records...]
answer    [1][records...]
keys      req = HKDF(salt = th, ikm = c2s, info = "castle-seal-v1 req" || n, 44) -> key 32 || iv 12
          res = HKDF(salt = th, ikm = s2c, info = "castle-seal-v1 res" || n, 44)
record    [length u32 BE][AES-256-GCM(key, iv XOR (0^32 || seq u64), data || flag)]
          data at most 64 KiB; flag 1 on the last record, 0 before it
first     request:  { m: method, p: "/<castle>/...", h: [[name, value]...], d?: device proof }
record    answer:   { s: status, h: [[name, value]...] }
```

- **No replay**: the box takes each `n` of a session once, after the head record has decrypted.
  A sliding window of 1024 allows requests out of order. A replayed request gets 403 and does
  nothing.
- **No splicing**: every exchange and direction has its own key, so an answer moved to another
  request doesn't open. The nonce is the sequence number, so reordered records don't open either.
  The last-record flag means a cut-short body is never taken as whole. Anything after the last
  record is refused.
- **The request inside** may name only this castle's own paths, never the channel itself. The
  box drops the headers the app may not set (`Host`, `X-Forwarded-*`, `X-Castle-*`, `Cookie`,
  `Tailscale-*`, hop-by-hop) and puts in what the edge proved: the visitor address, its place and
  the host. It then runs the request through the door's own routes (`door.rs` `routes`), with
  the same per-call limits (`admit`), the same 60 s call timeout and the same grants as a plain
  door call. Bodies stream both ways, record by record: uploads of any size (the 100 MB request
  cap still applies to the sealed request), downloads, and `Range` requests (206).
- A browser at castle.dogs.red has its door cookie (HttpOnly). It rides outside on the sealed
  POST, and the box copies only `__Secure-castle` inside. That's the web's accepted limit. The
  apps send `Authorization: Bearer` inside the channel only.
- Live streams (`text/event-stream`) inside the channel: refused with 409 and
  `X-Castle-Live: off` when the box is on the uplink, as castle.dogs.red did before, because a
  held-open stream keeps the castle's Durable Object awake. On the owner's box (Workers VPC) they
  stream.

### Device keys (the interface with the other branch)

The first request of each session carries, in its sealed head:

```
d: { k: deviceKey().publicKey   (hex, 65-byte uncompressed P-256),
     s: deviceKey().sign(SHA-256("castle-seal-v1 device\n" || th))   (hex, 64-byte r||s) }
```

The box checks the signature (`seal::verify_device`, the same contract as `devices::verify`)
and binds the session to `k`. A later head with another key is refused (403). Every request
inside a bound session carries the extension `door::seal::Sealed { device: Some(k) }`. The
device-key code decides whether `k` is approved and whether a door session belongs to it. The
app loads `./device-key.js` if the build has it (`box.js`, `import.meta.glob`). Without it no
`d` is sent and `Sealed.device` is `None`.

### The owner's box

`reach = 'vpc'` (cloudflared to the door on 127.0.0.1:8788) runs the same door router, so it gets
the same channel. Every castle is treated the same.

## Rollout

1. Boxes first: a box with this build answers `/seal/*` and still takes plain door calls, so
   old apps keep working.
2. Apps: the door adapter (`box.js` `boxFetch`) tries the channel for every castle. A box that
   says 404 or 405 at `/seal/hello` and was never pinned on this device is "too old": the app
   speaks plain to it, and asks again every 10 minutes. Once a castle has been sealed or pinned,
   plain is never used for it again.
3. Later, when every box is updated: a box setting (or the default) to refuse plain door calls
   that carry a session. Not built: it would lock out apps that aren't updated yet.

## Not done yet

- **Media and download links.** Theater's `<video>` and `<img>` sources, music, and saved
  downloads open a ticket URL directly. Plan: in the apps, a Tauri URI-scheme handler
  (`castle-sealed://`) that hands each Range request to the JS channel and streams the answer
  back; on the web, a service worker that does the same. Until then, a relay can see those bytes
  and reuse a ticket within its lifetime.
- Web shell integrity: publish a hash of the build of `static/shell/` (and SRI on its scripts),
  shown by the box, so a person can compare. Not built.
- A QR code of the box's code for phones to scan: the code is shown as text only.
- Refusing plain door calls once every box and app is updated (Rollout 3).
- Not yet run through the real Pages + Durable Object. It is exercised end to end against the
  door router over real HTTP by the app's own client (node), in `cargo test`.
