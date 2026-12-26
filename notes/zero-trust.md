# Zero trust: castle.dogs.red never reads a castle

Goal: whoever runs castle.dogs.red (its Pages Functions, the castle-edge Worker, the BoxUplink
Durable Object, the Cloudflare account, or changed code in any of them) can't read a castle
owner's files or take over their sessions. castle.dogs.red introduces and relays. It doesn't
look inside.

Two parts:

- **The channel** (this file, built): end-to-end encryption between the Castle Client Apps and the
  Castle Host. castle.dogs.red carries ciphertext.
- **Devices** (built, its own section below): each device has a non-extractable key, and
  the Castle Host approves it itself. A ticket from castle.dogs.red alone opens nothing. The channel
  carries that key's proof.

Isolation between castles is by path (`castle.dogs.red/<castle>`), the channel and device
approval, not by a separate web origin per castle. See "One origin" below.

## Threat model

| Who | Can | Can't (with the channel) |
| --- | --- | --- |
| castle.dogs.red's operator, Cloudflare, changed edge code | see which castle, when, and how many bytes; drop, delay or replay traffic; refuse service; mint door tickets (it holds the Castle Host's door secret) | read requests or answers (paths, files, headers, bearer sessions, tickets in sealed calls); change them undetected; replay a request; pass as the Castle Host once its key is pinned |
| The network (Wi-Fi, ISP) | same as today: TLS to Cloudflare | same |
| A stolen device | whatever its sessions open, until they're ended in Security | read the Castle Host's identity key (it never leaves the Castle Host) |
| A stolen Castle Host disk | everything on it (`seal.key` included) | |

What stays exposed, said plainly:

- **Sizes and timing.** Records are cut at 64 KiB, so the length of a file shows.
- **The web app.** At castle.dogs.red the JavaScript itself comes from castle.dogs.red. Changed
  JS could read everything it shows. The channel still keeps the relay's logs and the Durable
  Object blind, but only the installed apps (desktop, Android) are the strong path. Settings
  says so: "For the strongest privacy, use the Castle Client App."
- **The first contact.** A key first seen through castle.dogs.red could be the operator's own,
  if they were in the way from the very first call. Such a pin is kept as *not checked* until
  it's confirmed (below). A pinned key that changes stops the app. Nothing falls back to plain.
- **Tickets.** castle.dogs.red signs the door tickets with the Castle Host's door secret, so it can still
  let *someone* in as a person. Device keys approved on the Castle Host close that (Devices, below).
  The channel hides each ticket and the session it is traded for, so the relay can't take one
  that a real person used.
- **Media and download links** (`<video src>`, an `<a href>` download) aren't fetched by the
  app's code, so they don't go through the channel yet. The relay sees their short-lived ticket
  and their bytes. Not done yet, see the end.
- **Old Castle Hosts and old apps** speak plain until updated (Rollout).

## The channel

Box: `castled/src/door/seal.rs`. App: `app/src/lib/seal.js`. Both follow
`castled/src/door/seal-vectors.json`. Primitives: P-256 ECDH and ECDSA, HKDF-SHA256 and
AES-256-GCM. The Castle Host uses `ring`; the apps use WebCrypto, which is the same in a browser, in
Tauri's webviews and in Android's.

Why this shape: `ring` can't keep a long-term ECDH private key, so the Castle Host's identity is a
**signing** key, and the handshake is SIGMA-style. It works like TLS 1.3 server authentication:
ephemeral ECDH on both sides, and the Castle Host signs the transcript. P-256 because WebCrypto has it
everywhere; X25519 and Ed25519 aren't there in every webview yet. Requests stay plain HTTP
requests to the door. Each one is an exchange of one session, so the uplink's streams, flow
control and daily share work as they did. The edge and the uplinkGuard see a POST of
`application/octet-stream` each way.

### Identity

- `seal.key` (PKCS#8, ECDSA P-256, mode 0600) is made the first time the Castle Host runs, beside
  `door.key` (the state folder, or the vault's `.castle`). It never leaves the Castle Host.
- `GET /api/v1/hello` names it: `seal: { v, castle, key (hex, 65 bytes), code }`.
- **Code**: 80 bits of SHA-256(`"castle-seal-key\n"` ‖ key) in Crockford base32, four groups of
  four (`7KQ2-...`). The Castle Host shows it in Settings > People > Box key when the app is on it at
  home. `sudo castle-pair` prints it once the Castle Host has run.

### Pinning (per castle name)

- **Checked**: heard straight from the Castle Host, never through castle.dogs.red. That means its
  /hello at a loopback, home-network (10/8, 172.16/12, 192.168/16), `.local`, tailnet
  (100.64/10, `*.ts.net`) or `localhost` address (`box.js` `learnBoxKey`, from `probeBox`,
  `connectBox`, the sign-ins, and the remembered Castle Host). Or the person typed the code the Castle Host shows
  (Settings, Box key, `checkCode`).
- **Not checked**: first seen in a handshake through castle.dogs.red. Kept (trust on first use),
  shown as NOT CHECKED with a field for the code.
- A handshake whose key isn't the pinned one fails with "This castle's key changed...". So
  does a pinned castle whose Castle Host says it has no channel (404 at `/seal/hello`): no downgrade.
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

The Castle Host keeps the session in memory: 2 h idle, 24 h at most, 4096 sessions. A Castle Host that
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

- **No replay**: the Castle Host takes each `n` of a session once, after the head record has decrypted.
  A sliding window of 1024 allows requests out of order. A replayed request gets 403 and does
  nothing.
- **No splicing**: every exchange and direction has its own key, so an answer moved to another
  request doesn't open. The nonce is the sequence number, so reordered records don't open either.
  The last-record flag means a cut-short body is never taken as whole. Anything after the last
  record is refused.
- **The request inside** may name only this castle's own paths, never the channel itself. The
  Castle Host drops the headers the app may not set (`Host`, `X-Forwarded-*`, `X-Castle-*`, `Cookie`,
  `Tailscale-*`, hop-by-hop) and puts in what the edge proved: the visitor address, its place and
  the host. It then runs the request through the door's own routes (`door.rs` `routes`), with
  the same per-call limits (`admit`), the same 60 s call timeout and the same grants as a plain
  door call. Bodies stream both ways, record by record: uploads of any size (the 100 MB request
  cap still applies to the sealed request), downloads, and `Range` requests (206).
- A browser at castle.dogs.red has its door cookie (HttpOnly). It rides outside on the sealed
  POST, and the Castle Host copies only `__Secure-castle` inside. That's the web's accepted limit. The
  apps send `Authorization: Bearer` inside the channel only.
- Live streams (`text/event-stream`) inside the channel: refused with 409 and
  `X-Castle-Live: off` when the Castle Host is on the uplink, as castle.dogs.red did before, because a
  held-open stream keeps the castle's Durable Object awake. On the owner's Castle Host (Workers VPC) they
  stream.

### Device keys inside the channel

The first request of each session carries, in its sealed head:

```
d: { k: deviceKey().publicKey   (hex, 65-byte uncompressed P-256),
     s: deviceKey().sign(SHA-256("castle-seal-v1 device\n" || th))   (hex, 64-byte r||s) }
```

The Castle Host checks the signature (`seal::verify_device`, the same contract as `devices::verify`)
and binds the session to `k`. A later head with another key is refused (403). Every request
inside a bound session carries the extension `door::seal::Sealed { device: Some(k) }`, and
`devices::proven_device` reads it: a call whose session belongs to `k` needs no
`Castle-Proof`. The app still signs every call that carries a session (`box.js`
`signedFetch`: `doorFetch` over the channel), so a Castle Host that did not bind the channel to a
device checks `Castle-Proof` as before. Calls inside the channel are recorded in the access
log one by one (`seal.rs` `dispatch` runs them through `devices::audit`); the envelope is not.

### The owner's Castle Host

`reach = 'vpc'` (cloudflared to the door on 127.0.0.1:8788) runs the same door router, so it gets
the same channel. Every castle is treated the same.

## One origin

Every castle is `castle.dogs.red/<castle>` (like a profile path), on one web origin. The owner
decided against an origin per castle (`<castle>.box.dogs.red`): no new domain, no paid
certificate. So origins don't keep castles apart. What does:

- **Paths and cookies.** A Castle Host's door cookie is `__Secure-castle`, `Path=/<castle>/`,
  `SameSite=Strict`. The edge (`accounts/edge/worker.js`) sends no Castle Host castle.dogs.red's own
  cookies (`__Host-*`, Clerk's, the TV door's) and lets a Castle Host set a cookie only inside its own
  `/<castle>/`, never with a `Domain`. A self-hosted Castle Host sees and sets its door cookie only.
- **No Castle Host code runs on castle.dogs.red.** Every answer from a self-hosted Castle Host is
  `Content-Security-Policy: sandbox` and `nosniff`; a page, SVG, XML or untyped answer is a
  download, a script type is relabelled text (`uplinkGuard`). The app page at `/<castle>/` and
  the sign-in page are castle.dogs.red's own build. `accounts/test/one-origin.test.js` sends
  every active type from a Castle Host under every kind of path and checks none comes back live. The
  owner's own Castle Host (`reach = 'vpc'`) is trusted: its apps' pages run.
- **The limit there, said plainly.** On the owner's Castle Host an app's pages (Money24) run as
  castle.dogs.red itself, unsandboxed: such a page could frame `/<castle>/`, use the IndexedDB
  device key (sign with it, not read it out: it is not extractable), and call anything that
  key may. They are not sandboxed (`sandbox` without `allow-same-origin`) because that would
  break them: Money24 keeps its state in `localStorage`, and a sandboxed page has an opaque
  origin, so the device worker would never see (or sign) its calls and the Castle Host would refuse
  every one. So an app on the owner's Castle Host is trusted as much as the owner's own code; only
  apps the owner wrote or trusts that far go there.
- **App links from elsewhere.** The device worker signs opening an app's page only when the
  browser came from this castle's own page or from that same app's own page (its referrer,
  `openedFrom`: castle.dogs.red is one origin for every castle, so the origin alone says
  nothing), or when it is the app's front page (`/<castle>/apps/<app>/`): another site's link,
  another castle's page or another app's page can open an app, never one of its inner pages as
  the person.
- **Origin checks.** A browser's write or WebSocket that carries cookies must have
  `Origin: https://castle.dogs.red`. A sandboxed answer's `Origin: null` never passes. Installed
  apps send no cookies. The same holds for castle.dogs.red's own `/api/door/*`.
- **The channel and devices** (above and below): the installed apps don't lean on the web
  origin at all. Their calls are sealed end to end and signed by a key the Castle Host approved. A web
  page at castle.dogs.red is only as safe as castle.dogs.red's own code (Threat model).

## Rollout

1. Boxes first: a Castle Host with this build answers `/seal/*` and still takes plain door calls, so
   old apps keep working.
2. Apps: the door adapter (`box.js` `boxFetch`) tries the channel for every castle. A Castle Host that
   says 404 or 405 at `/seal/hello` and was never pinned on this device is "too old": the app
   speaks plain to it, and asks again every 10 minutes. Once a castle has been sealed or pinned,
   plain is never used for it again.
3. Later, when every Castle Host is updated: a Castle Host setting (or the default) to refuse plain door calls
   that carry a session. Not built: it would lock out apps that aren't updated yet.

## Not done yet

- **Media and download links.** Theater's `<video>` and `<img>` sources, music, and saved
  downloads open a ticket URL directly. Plan: in the apps, a Tauri URI-scheme handler
  (`castle-sealed://`) that hands each Range request to the JS channel and streams the answer
  back; on the web, a service worker that does the same. Until then, a relay can see those bytes
  and reuse a ticket within its lifetime.
- Web shell integrity: publish a hash of the build of `static/shell/` (and SRI on its scripts),
  shown by the Castle Host, so a person can compare. Not built.
- A QR code of the Castle Host's code for phones to scan: the code is shown as text only.
- Refusing plain door calls once every Castle Host and app is updated (Rollout 3).
- Not yet run through the real Pages + Durable Object. It is exercised end to end against the
  door router over real HTTP by the app's own client (node), in `cargo test`.

## Devices

### Why

castle.dogs.red holds each Castle Host's door secret (D1 `box_keys`, or the `DOOR_BOX_KEYS` secret).
With it, it can make a ticket for any person in any castle, and it sees every session that
passes. Before this, a ticket was enough for a session, and a session was enough for
everything.

Now neither is. To come in through castle.dogs.red a call needs all three:

1. a **ticket**: castle.dogs.red says this account signed in (as before);
2. a **device the Castle Host allowed**: the device's own key, on a list only the Castle Host keeps;
3. a **signature by that device on every call**.

castle.dogs.red has (1). It cannot have (2) or (3).

### The device's key

`app/src/lib/device-key.js`. P-256, made on the device with WebCrypto, kept in IndexedDB as
a key that cannot be exported: no code, ours included, can read the private half.

- `deviceKey()` → `{ publicKey, sign(bytes) }`. `publicKey`: 65 bytes uncompressed, lowercase
  hex. `sign`: ECDSA SHA-256, 64 bytes `r || s`, lowercase hex.
- One key per app install, and one per browser per site (the Castle Client App on a phone and that
  phone's browser are two devices).
- The **code** people compare is 80 bits of SHA-256("castle-device-key\n" || the public key in hex), Crockford base32 in four groups of four (`ABCD-EFGH-JKMN-PQRS`), the same form as the Castle Host key's code: too many bits to grind a look-alike key while a request waits.

The Castle Host checks signatures with `ring` (`castled/src/door/devices.rs` `verify`).

### What the Castle Host keeps

- `door.json` `devices`: `{ id, person, key, device, place, at, by }` for each allowed device.
- `sessions.json`: each door session's `registration` (the device id it signed in on).
- `door-access.sqlite` beside them: numbers used once, and the record of calls (below).

Nothing of this is at castle.dogs.red.

### Signing in

```
POST /<castle>/api/v1/enter  { mode, t, publicKey, device?, next? }  → { nonce, now }
POST /<castle>/api/v1/prove  { nonce, signature }
     → 200 { sessionId, session | (cookie), ... }     allowed device
     → 202 { pending: true }                          new device: it waits, with nothing
```

The signature is over
`castle-device-v1\n<castle>\n<mode>\n<sha256(ticket)>\n<publicKey>\n<nonce>`.

Modes: `app` and `browser` (a sign-in ticket of that kind), `join` (someone not let in yet
shows their device; never a session), `migrate` (below). `GET /<castle>/enter` gives nothing.

A device that waits is told what to do, with its code:

- the owner: "Open Castle on the castle computer, or over Tailscale, and allow it."
- a member: "Ask the owner to allow it."

Then it tries again. Nothing polls (Workers free plan).

### Every call

```
Castle-Proof: <unix secs>.<nonce, 32 hex>.<sha256(body), hex>.<signature>
signed: castle-request-v1\n<session id>\n<secs>\n<nonce>\n<METHOD>\n<path?query>\n<sha256(body)>
```

`devices::authenticated`, before anything reads the call:

- the session must be bound to a device still on the list, still that person's;
- the signature must be that device's; the body's hash must match (the body is read first);
- the nonce is good once (kept in the database, so also across a restart);
- the time must be within 5 minutes of the Castle Host's. A device with a wrong clock is told the
  Castle Host's time (`X-Castle-Time`, only after its signature checked) and signs once more.
- No extra round trip: one signature in the app, one check on the Castle Host.
- A session is not counted as used until this passes: one read on the way does not even
  stay alive.

So a session copied in transit opens nothing, a call cannot be changed or sent twice, and
Revoke works at once (the session ends with its device).

Play and download links (`/media/<ticket>`, `/download/<ticket>`) carry their own short
permission, made inside a signed call. They die with the session's device.

### Who allows whom

- **The Owner** allows anyone's device. **An admin** allows members' devices, never an
  admin's or the Owner's. **A member** allows nobody; they can revoke their own.
- From an already allowed device (through castle.dogs.red, signed like any call), or from a
  private way in.
- The prompt: **New device wants in** · who · device · where from · time · code.
  Allow / Deny / Later. Also in Security > Through castle.dogs.red.
- Compare the code with the one on the new device's screen. A name alone is what
  castle.dogs.red says; the code is the key itself.

**Trusted without asking**: only what never passes castle.dogs.red (the private router).

- The Castle Client App on the castle computer (the wizard's device is the Owner's first:
  `POST /door/pair`, taken from that computer only).
- The Owner's devices over Tailscale (the one-tap sign-in), or on the home network.
- There the app sends its key by itself (`POST /door/devices/enroll`), and the Owner's
  device is allowed. A member's is not: it is asked about like any other.

### Joining

The owner's approval of a new member is now also the approval of their device.

1. The person asks to join at castle.dogs.red (as before).
2. Their waiting page shows the device to the Castle Host with a `join` ticket; the page shows its code.
3. The owner's prompt shows the device and code beside the request. Approve lets in that
   person **and that device** (`/door/decide { device }`). Without a device shown, Approve
   waits: no key is ever allowed unseen.

The Owner linking their own account (`/claim`) names no device: theirs come from a private
way in.

### Upgrading a live castle (decided)

- **Members**: a session that was live before the upgrade may register this device's key,
  once (`mode: "migrate"`; at home `enroll` once). The app and the entry page do it by
  themselves. Door sessions live at most 24 hours, so this ends a day after the upgrade.
  Whoever held a member's session before the upgrade could use this once too; it shows in
  the Global log ("device-migrated") and in the device list, with Revoke.
- **Owner and admins**: nothing is kept. Their door sessions stop; each device is allowed
  afresh from a private way in.

What the owner does after updating their Castle Host:

1. Open Castle over Tailscale (or on the castle computer). The app adds itself. Done for
   that device, on castle.dogs.red too.
2. Any other device: sign in through castle.dogs.red, see "New device · code", then tap
   Allow in the app from step 1.

**Order of the rollout.** castle.dogs.red updates the moment master is pushed; Castle Hosts and
apps later. So the new site and the new apps still work with a Castle Host that is not updated: a
Castle Host that approves devices says so on every answer (`X-Castle-Devices`), and without that
the entry page and the apps sign in the way the old Castle Host knows (`device-key.js` `LEGACY`),
then switch by themselves when it is updated. That Castle Host is no safer until it is updated; an
updated Castle Host never takes the old way, whatever it is told. The other way round does not
work: an app from before cannot come in to an updated Castle Host. So: 1. push the site, 2. update
the apps (phone and desktop), 3. update the Castle Host.

**Recovery, no terminal**: lost every allowed device? Open Castle on the castle computer or
over Tailscale. That way in never needs castle.dogs.red or an allowed device, and from it
every device can be allowed or revoked.

### The record

Every call that came through castle.dogs.red: time, person, device, where from, what kind
(Sign-in, Files, Media, Apps, Security, Box, Page, Other), let through or not. Never the
address, a file name or a link. The same device doing the same kind of thing within a
minute is one line with a count. 4000 lines kept, 200 shown.

App: **Security > Through castle.dogs.red** (and a member's Settings): Waiting (Allow /
Deny), Devices (Revoke), Recent. The Owner sees everyone's, an admin members', a member
their own (`GET /door/devices`).

### Browsers

- `/<castle>/enter` is castle.dogs.red's own page for every castle (`accounts/lib/pages.js`
  `entryPage`, `door-entry.js`). It may run two scripts, by full address. The Castle Host is not
  asked for a link alone.
- The Castle web app signs its own calls (`doorFetch`).
- An app behind the door (Money24) is someone else's pages: a service worker, registered for
  that castle's path only, signs their calls (`accounts/lib/device-worker.js`). Only on
  castles whose pages may run at castle.dogs.red; a self-hosted castle gets 404 for it.
  An app page asked for with the cookie but no signature goes through `/enter` again.

### The sealed channel

`devices::proven_device` reads the channel's `seal::Sealed { device }` (or a
`devices::Proven(String)`): a device key the transport already proved for this call.
`authenticated` takes it in place of `Castle-Proof` when it is the session's own device.

### What this does not do

- **Reading and changing answers.** That is the Channel's job (above).
- **Web pages are served by castle.dogs.red.** A changed page could use the browser's key
  while that browser is open. It cannot take the key away. The installed apps do not load
  their code from castle.dogs.red.
- **A delayed call.** Telling a device a wrong time could make it sign a call for later; it
  is still one call the person made, once, while the session lives.
- **Play and download links** can be used by whoever carries them, until they run out.
- **Approving the wrong device.** castle.dogs.red can make a device of its own ask under
  anyone's name. Only Allow lets it in: compare the code.

### Cloudflare cost

Sign-in: 2 calls to the Castle Host instead of 1. Every other call: the same count as before. No
polling was added. The device list is read when the app hears of a request, and every
10 minutes with the join requests.

### Where it is

- Box: `castled/src/door/devices.rs` (rules, record, tests), `door.rs` (tickets, decide),
  `sessions.rs` (`registration`, `migrate`), `door/pair.rs` (the wizard's key).
- Apps: `app/src/lib/device-key.js`, `cloud.js` `enterDoor`, `box.js` `send`,
  `door.svelte.js`, `components/JoinPrompt.svelte`, `components/security/DoorAccessView.svelte`.
- castle.dogs.red: `accounts/lib/door-entry.js`, `device-worker.js`, `worker-build.js`,
  `pages.js` `entryPage`, `routes.js`, `box.js` `mintTicket`; `scripts/build-site.mjs`.
- Tests: `cargo test devices` (ticket + unknown device → nothing; Allow from a trusted
  device admits; Revoke at once; forged, swapped and replayed signatures; roles; both
  migration paths; the clock; the sealed hook), `app/src/lib/device-key.test.js`,
  `accounts/test/devices.test.js`.

### Not done

- Not yet run against real Cloudflare or real browsers and phones.
- The phone's background watcher is off through castle.dogs.red (it cannot sign yet): alerts
  come while the app is open. Over Tailscale it works as before.
- A server with no screen and no Tailscale has no trusted way in yet for its first device.
- Opening an app in the browser from the Castle Client App asks to allow that browser, once.
- Uploads through the door are held in memory to check their hash (64 MB pieces).
