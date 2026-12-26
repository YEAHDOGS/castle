# Castle accounts: `castle.dogs.red`, `castle-edge`, and the public door

How a person reaches a castle from a phone's browser or the Castle Client App with no Tailscale
Funnel and no Castle Host password: Clerk sign-in (email/username + password, or Google, Apple,
Facebook), strongly consistent Durable Object sessions, Owner approval on the private Castle Host,
and a Workers VPC reverse proxy under `https://castle.dogs.red/<castle>/`.

## Canonical URLs

- `https://castle.dogs.red/` — static landing page (`_routes.json` excluded)
- `https://castle.dogs.red/demo/` — static public demo (`_routes.json` excluded)
- `https://castle.dogs.red/account` — Welcome to Castle when signed out; `302` to `/u/<handle>` when signed in
- `https://castle.dogs.red/u/<username>` (+ `/castles`, `/devices`, `/security`) — strictly private user hub (identical plain `404` for anyone other than the signed-in owner; zero handle enumeration)
- `https://castle.dogs.red/sso-callback`, `/link`, `/claim` — Clerk callback, device-flow approval, and Owner castle claim
- `https://castle.dogs.red/<castle>` — approved member receives a browser ticket redirect to `/<castle>/enter?t=...`; everyone else sees the castle's customizable base page
- `https://castle.dogs.red/<castle>/enter?t=...` — castle.dogs.red's own page (never a Castle Host's): the browser signs in at the castle's door with this device's own key. The ticket only says who signed in; the Castle Host lets a device in when it was allowed there (`notes/zero-trust.md`, "Devices")
- `https://castle.dogs.red/<castle>/device-worker.js` — the worker that signs an app page's calls, for castles whose pages run here (404 for a self-hosted castle)
- `https://castle.dogs.red/<castle>/invite?k=<key>` — expiring invite page (only `?k=` is read; permissions live on the Castle Host; note and grant summary rendered escaped)
- `https://castle.dogs.red/<castle>/<rest>` — proxied through the `castle-edge` Worker over Workers VPC to `http://127.0.0.1:8788` with path unchanged and `X-Castle-Edge` HMAC-SHA256 authentication
- `https://c.dogs.red/<anything>` — `301` redirect to `https://castle.dogs.red/<same path and query>`

## Architecture

| Piece | Where |
| --- | --- |
| Pages Functions | `functions/_middleware.js`, `functions/account.js`, `functions/u/[handle].js`, `functions/u/[handle]/[[section]].js`, `functions/[name].js`, `functions/[name]/invite.js`, `functions/[name]/apps/[[path]].js`, `functions/[name]/[segment]/[[rest]].js`, `functions/api/door/[[path]].js`, `functions/sso-callback.js`, `functions/link.js`, `functions/claim.js` |
| Cloud libraries | `accounts/lib/` (`util.js`, `clerk.js`, `sessions.js`, `door.js`, `box.js`, `basepage.js`, `markdown.js`, `apppath.js`, `pages.js`, `routes.js`, `api.js`, `limits.js`) |
| Device scripts (browser) | `accounts/lib/door-entry.js`, `accounts/lib/device-worker.js` (+ `worker-build.js`), with `app/src/lib/device-key.js`: `scripts/build-site.mjs` puts them in `/static/` |
| Dedicated Edge Worker | `accounts/edge/wrangler.jsonc` + `accounts/edge/worker.js` (`castle-edge`: Workers VPC `DOOR` binding + SQLite-backed `SessionStore` Durable Object) |
| D1 Schema | `accounts/migrations/` (`0001_accounts.sql`, `0002_clerk_accounts.sql`, `0003_handles_invites_edge.sql`, `0004_self_host.sql`, `0005_tutorials.sql`) |
| Self-hosted Castle Hosts | `accounts/edge/uplink.js` (`BoxUplink` Durable Object: a paired Castle Host's own WebSocket), pairing at `/pair` and `/new` (`notes/self-host.md`) |

## Session Store (`SessionStore` SQLite Durable Object)

- **Browser sessions (`__Host-door`)**: idle 12 hours, absolute 7 days, rotated at least every 1 hour of use and on every sign-in or privilege change.
- **App tokens (`Authorization: Bearer ...`)**: idle 14 days, absolute 30 days, rotated on every `POST /api/door/enter`.
- **Device codes & claim codes**: 10 minutes, one use.
- **Ticket nonces**: 60 seconds, one use.
- Only SHA-256 hashes of secrets are stored. One Durable Object per person (`idFromName("person:" + id)`) makes single-session revocation and "End all sessions" atomic and immediate.

## Cloudflare Deployment Checklist

1. **Apply D1 migrations** `0003_handles_invites_edge.sql` and `0004_self_host.sql` (Castle Host keys in D1, `castles.reach`) to `castle-accounts` (and preview DB).
2. **Deploy `castle-edge` Worker** (`cd accounts/edge && wrangler deploy`):
   - Workers VPC binding `DOOR` -> service ID `01a25cc7-d9cd-71d1-8d63-ff7255acc6f1`
   - SQLite Durable Object `SESSIONS` -> `SessionStore` (`migrations` tag `v1`, `new_sqlite_classes`)
   - SQLite Durable Object `UPLINK` -> `BoxUplink` (`migrations` tag `v2`): self-hosted Castle Hosts
   - D1 binding `DB` -> `castle-accounts` (fill in `database_id`: the file says `REPLACE_WITH_CASTLE_ACCOUNTS_ID`)
   - Secret `DOOR_BOX_KEYS` (same JSON map `{"<castle>": ["<64 hex>"]}` as on Pages)
3. **Pages Project (`castle`) Bindings & Secrets**:
   - D1 binding: `DB` -> `castle-accounts`
   - Service Binding: `EDGE` -> `castle-edge`
   - Secrets: `CLERK_PUBLISHABLE_KEY`, `CLERK_SECRET_KEY`, `DOOR_BOX_KEYS`
4. **Clerk Instance Settings**:
   - Email required, password required, username required (username sign-in enabled), Google/Apple/Facebook OAuth enabled, no phone sign-in.
   - Authorized origin / redirect URLs for `https://castle.dogs.red` (`https://c.dogs.red` accepted during transition).
5. **Cloudflare Redirect Rule (optional for static paths on legacy host)**:
   - `http.host eq "c.dogs.red"` -> `301` to `concat("https://castle.dogs.red", http.request.full_uri)` (covers `/` and `/demo/*` which `_routes.json` excludes from Pages Functions).
