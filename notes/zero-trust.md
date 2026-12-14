# Zero trust in castle.dogs.red

Goal (owner): whoever runs castle.dogs.red must never be able to get into someone else's
castle. castle.dogs.red signs people in and carries their calls. It decides nothing: the
castle's own box does, with what only the box and the person's own devices hold.

Two parts. **Devices** (this section): who may come in at all. **Channel**: hiding and
sealing what passes through (its own section, written with that work).

## Devices

### Why

castle.dogs.red holds each box's door secret (D1 `box_keys`, or the `DOOR_BOX_KEYS` secret).
With it, it can make a ticket for any person in any castle, and it sees every session that
passes. Before this, a ticket was enough for a session, and a session was enough for
everything.

Now neither is. To come in through castle.dogs.red a call needs all three:

1. a **ticket**: castle.dogs.red says this account signed in (as before);
2. a **device the box allowed**: the device's own key, on a list only the box keeps;
3. a **signature by that device on every call**.

castle.dogs.red has (1). It cannot have (2) or (3).

### The device's key

`app/src/lib/device-key.js`. P-256, made on the device with WebCrypto, kept in IndexedDB as
a key that cannot be exported: no code, ours included, can read the private half.

- `deviceKey()` → `{ publicKey, sign(bytes) }`. `publicKey`: 65 bytes uncompressed, lowercase
  hex. `sign`: ECDSA SHA-256, 64 bytes `r || s`, lowercase hex.
- One key per app install, and one per browser per site (the Castle app on a phone and that
  phone's browser are two devices).
- The **code** people compare is the first 10 hex characters of the SHA-256 of the public key.

The box checks signatures with `ring` (`castled/src/door/devices.rs` `verify`).

### What the box keeps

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
- the time must be within 5 minutes of the box's. A device with a wrong clock is told the
  box's time (`X-Castle-Time`, only after its signature checked) and signs once more.
- No extra round trip: one signature in the app, one check on the box.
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

- The Castle app on the castle computer (the wizard's device is the Owner's first:
  `POST /door/pair`, taken from that computer only).
- The Owner's devices over Tailscale (the one-tap sign-in), or on the home network.
- There the app sends its key by itself (`POST /door/devices/enroll`), and the Owner's
  device is allowed. A member's is not: it is asked about like any other.

### Joining

The owner's approval of a new member is now also the approval of their device.

1. The person asks to join at castle.dogs.red (as before).
2. Their waiting page shows the device to the box with a `join` ticket; the page shows its code.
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

What the owner does after updating their box:

1. Open Castle over Tailscale (or on the castle computer). The app adds itself. Done for
   that device, on castle.dogs.red too.
2. Any other device: sign in through castle.dogs.red, see "New device · code", then tap
   Allow in the app from step 1.

**Order of the rollout.** castle.dogs.red updates the moment master is pushed; boxes and
apps later. So the new site and the new apps still work with a box that is not updated: a
box that approves devices says so on every answer (`X-Castle-Devices`), and without that
the entry page and the apps sign in the way the old box knows (`device-key.js` `LEGACY`),
then switch by themselves when it is updated. That box is no safer until it is updated; an
updated box never takes the old way, whatever it is told. The other way round does not
work: an app from before cannot come in to an updated box. So: 1. push the site, 2. update
the apps (phone and desktop), 3. update the box.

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
  `entryPage`, `door-entry.js`). It may run two scripts, by full address. The box is not
  asked for a link alone.
- The Castle web app signs its own calls (`doorFetch`).
- An app behind the door (Money24) is someone else's pages: a service worker, registered for
  that castle's path only, signs their calls (`accounts/lib/device-worker.js`). Only on
  castles whose pages may run at castle.dogs.red; a self-hosted castle gets 404 for it.
  An app page asked for with the cookie but no signature goes through `/enter` again.

### The sealed channel plugs in here

`devices::Proven(String)`: a device key the transport already proved for this call.
`authenticated` takes it in place of `Castle-Proof` when it is the session's own device.
When `door/seal.rs` lands, read its `Sealed { device }` in `devices::proven_device` (one
line); the handshake's signature is checked with `devices::verify`.

### What this does not do

- **Reading and changing answers.** castle.dogs.red still sees what passes and could change
  what comes back. That is the Channel's job.
- **Web pages are served by castle.dogs.red.** A changed page could use the browser's key
  while that browser is open. It cannot take the key away. The installed apps do not load
  their code from castle.dogs.red.
- **A delayed call.** Telling a device a wrong time could make it sign a call for later; it
  is still one call the person made, once, while the session lives.
- **Play and download links** can be used by whoever carries them, until they run out.
- **Approving the wrong device.** castle.dogs.red can make a device of its own ask under
  anyone's name. Only Allow lets it in: compare the code.

### Cloudflare cost

Sign-in: 2 calls to the box instead of 1. Every other call: the same count as before. No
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
- Opening an app in the browser from the Castle app asks to allow that browser, once.
- Uploads through the door are held in memory to check their hash (64 MB pieces).
