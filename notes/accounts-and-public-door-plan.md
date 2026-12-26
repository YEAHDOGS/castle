# Castle accounts and the public door: build plan

Status: planned 2026-12-06, build starts 2026-12-07. Private beta, invite-only. Not in the demo,
hidden from release builds, not indexed.

Goal: a person reaches their castle by its address alone, with as little typing as possible, and
a non-technical family member uses it from Safari on an iPhone with nothing installed. Personal
usernames and the reserved list live in D1 and Cloudflare secrets, never in this repo (examples
below use `sam`, `alex` and a castle called `home`).

## Addresses

One namespace for people and castles (like GitHub users and organizations): a name is either a
person or a castle, never both. No DNS record per person or castle: each is a row in D1.

| Address | Opens |
| --- | --- |
| `c.dogs.red` | Your castles: recent and pinned first, search; straight in when you have one |
| `c.dogs.red/home` | The castle `home`, as the signed-in person |
| `c.dogs.red/home/photos` | A feature in that castle |
| `c.dogs.red/sam` | Sam's own page: account, sign-in methods, every castle they are in |
| `c.dogs.red/home?join=<key>` | An invite to one castle |

A person may belong to tens or hundreds of castles. `castle.dogs.red/...` works the same; `c.` is
the short form already on the Pages project.

## How a browser reaches a Castle Host

The Castle Host stays closed to the internet except for one narrow door:

- **Private door** (unchanged): the tailnet address, `tailscale serve` 443 -> castled 8787. The
  full API, admin included. Owner devices reach it through castle-net inside the Castle Client Apps.
- **Public door** (new): Tailscale Funnel 8443 -> a second castled listener on 127.0.0.1 with the
  member surface only (sign-in by ticket, the person's own files and photos, Shared, web assets).
  The Castle Host terminal and screen, updates, people admin, host disk browsing, the Castle Host token and
  Money24 do not exist on this listener. The Owner never signs in here.

Funnel keeps TLS end to end: it is terminated on the Castle Host; Tailscale's relay forwards it without
decrypting. No router port, no DNS. The browser lands on the Castle Host's `*.ts.net` name after the
hand-off; nobody types it. Funnel bandwidth is capped by Tailscale (number not published): fine
for photos and documents, not meant for large films.

## Sign-in

1. **At `c.dogs.red`** (Pages Functions + D1 + Turnstile, free tier, no outside auth service):
   - Passkeys first (WebAuthn; ES256 checked with Web Crypto, a small in-house CBOR reader, no
     library). Sign in with Google second (OIDC, checked in-house). Sign in with Apple later: it
     needs the paid Apple developer account, which the iOS app needs anyway.
   - D1 keeps only passkey public keys, Google subject ids, invite keys (hashed, single-use,
     expiring) and which castles each person belongs to.
2. **The ticket**: `c.dogs.red` sends the browser to the Castle Host with a ticket: person, castle,
   nonce, expiry 60 s, signed HMAC-SHA256 with a 256-bit secret per Castle Host (Cloudflare secret on one
   side, the Castle Host's state dir on the other; the Castle Host accepts a short list so the secret can rotate).
3. **At the Castle Host**: verify the HMAC, refuse a used nonce or an expired ticket, check the person is
   a member of this castle, then start the normal per-device session (`sessions.rs`) as a
   `__Host-` cookie: HttpOnly, Secure, SameSite=Strict.
4. **Private space**: a person's encrypted space still opens only with their Castle password,
   typed on the Castle Host's own page. Cloudflare never sees it. A compromised Cloudflare account could
   mint tickets but could not open a private space or reach admin.

## Hardening the public listener

- Member routes only (built as a separate router, not a filter on the full one).
- Rate limits per address and overall; small body limits outside uploads; header and idle
  timeouts.
- Every public sign-in and every new device goes to the Global log and the alert stream.
- A switch in the app (Owner, private door) turns Funnel off; one tap ends a person's sessions;
  passkeys can be revoked at `c.dogs.red`.
- Test through Funnel before any invite goes out:
  - `tailnet::caller` takes the last X-Forwarded-For hop; through Funnel it must be the visitor's
    public address, so a forged header can never name a tailnet device.
  - Funnel must drop `Tailscale-User-Login` / `Tailscale-User-Name` sent by a visitor, or they
    reach the access log.
  - The TLS key exchange negotiated with current Safari and Chrome is the hybrid
    X25519MLKEM768; decide whether to refuse connections without it.
- The Cloudflare account itself is protected by a passkey or hardware key.

## Quantum notes

- HMAC-SHA256 tickets, random session secrets and the private space (argon2 +
  ChaCha20-Poly1305, 256-bit) are symmetric: Shor's algorithm does not apply, Grover leaves about
  128-bit security.
- TLS on both hops should be hybrid X25519MLKEM768: safe while either half holds, which matters
  as long as confidence in lattice schemes is still being tested.
- Passkeys (ECDSA P-256) and WireGuard (Curve25519) are not quantum-safe. Passkeys only matter
  against a quantum computer that exists at sign-in time; switch when WebAuthn gets post-quantum
  algorithms. WireGuard on the owner path is the open gap castle-net already carries.

## Owners leaving the Tailscale app

Owner sign-in keeps its rule (a device on the Castle Host owner's Tailscale account, plus the Castle
password). The device becomes the Castle Client App with castle-net inside it:

- Windows: the app build already carries `castle-tunnel`; check it covers daily use, then the
  standalone Tailscale app can go. LAN ssh to the Castle Host stays as the way in when all else fails.
- Android: castle-net inside the Android app is still to build. Until then, the phone has only
  the public door (member access, no admin).
- The Castle Host keeps tailscaled: Funnel and castle-net both connect to it.

## Build order

1. Public listener in castled: member router, ticket check, rate limits, logging; Funnel on 8443.
   Run the Funnel tests above.
2. `c.dogs.red`: D1 schema (names, people, castles, memberships, passkeys, invites), join page,
   passkey and Google sign-in, castles page, ticket hand-off. Beta flag; noindex; not linked.
3. App: the beta screens behind a build flag that release builds and the demo leave out.
4. The first member's space on the home Castle Host (homes and the `/castle/<name>` layout deployed),
   then copies of their old backups and photos from the read-only drive into it.
5. Send the invite. Watch what they use and for what.
6. Next: castle-net in the Android app, then the iOS app (with Sign in with Apple).
