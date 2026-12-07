# Castle accounts: c.dogs.red and the public door

How a family member reaches a castle from a phone's browser with nothing installed and no
password: an invite link, Sign in with Google, Apple or Facebook, the Owner's approval in the
Castle app, then straight into the castle's Shared photos, videos and files. The design is
`notes/accounts-and-public-door-plan.md`; this is what is built and how to set it up.

## The flow

1. **The Owner makes an invite** in the Castle app (Settings > People > Invite people): how long
   it works (15 minutes, 1 hour, 1 day, 1 week, 1 month, never) and how many people may use it
   (1, 5, 10, 50, no limit). The app asks the box, the box asks c.dogs.red (a call signed with
   the box's secret). The link, `https://c.dogs.red/<castle>?join=<key>`, is shown once: D1
   keeps only the SHA-256 of the key. Invites can be revoked.
2. **They open it**: "You've been invited to <castle> on Castle", with **Create account** and
   **Sign in to Castle**. Both lead to the sign-in buttons (only the providers that are set up
   show). No email or password form.
3. **They sign in.** Using the invite counts one use in a single conditional `UPDATE` (atomic: a
   capped invite can never be used past its cap) and makes a **pending** request. Never access.
   Their page says "<castle> requires admin approval. We'll notify you soon." with a link to
   download the Castle app, and checks every 5 seconds.
4. **The Owner is told at once.** The box asks c.dogs.red for requests every 20 seconds; a new
   one goes to the Global log and the alert stream, and the Owner's app opens "New member wishes
   to join: Approve / Deny" (`app/src/components/JoinPrompt.svelte`). Deny refuses it and logs it,
   on the box and in D1. Approve makes them a member of the box (a person with a random password
   nobody knows: they sign in only through the door), then tells c.dogs.red.
5. **They are let in.** Their waiting page notices, and c.dogs.red sends the browser to the box's
   public door with a ticket (60 seconds, one use, HMAC-SHA256 with the box's secret). The box
   checks it, checks this is someone it approved itself, and starts a session as a `__Host-`
   cookie. They see the castle's Shared folder: photos and videos to view, files to download,
   and Upload.
6. **Next time** they open `c.dogs.red/<castle>` (or `castle.dogs.red/<castle>`, which moves to
   `c.`): signed in there for 60 days, they go straight in.

Removing someone: Settings > People > Remove access ends their devices' sessions on the box and
marks them refused at c.dogs.red. Their files stay.

## What is where

| Piece | Where |
| --- | --- |
| Pages Functions | `functions/[name].js` (a castle's address), `functions/api/door/[[path]].js` (sign-in, join, status, the box's calls) |
| Shared code | `accounts/lib/` (`providers.js`, `door.js`, `box.js`, `pages.js`, `limits.js`, `util.js`) |
| Schema | `accounts/migrations/` (D1, versioned SQL) |
| The box's side | `castled/src/door.rs` and its member page `castled/src/door/` |
| The Owner's screens | `app/src/components/settings/InvitesPanel.svelte`, `JoinPrompt.svelte`, `app/src/lib/door.svelte.js` |

D1 keeps: people (an id and the name the provider gave), provider subject ids, castles (name,
shown name, the box's public address), the reserved names, invites (hashed), memberships,
sessions (hashed), sign-ins in progress (ten minutes), an event log and rate-limit counters.
No email addresses, no passwords, no provider tokens. Real names of people and castles and the
reserved list live only in D1 and in Cloudflare secrets, never in this repository.

## Cloudflare set-up (done once; the free plan covers it)

- D1 database `castle-accounts`, bound as `DB` to the Pages project `castle` for production,
  and `castle-accounts-preview` for previews (never the production one). Apply each file in
  `accounts/migrations/` to both, in order, before the code that needs it is pushed.
- A castle is a row: `INSERT INTO castles (name, title, door, created) VALUES ('<name>',
  '<Shown name>', 'https://<box>.<tailnet>.ts.net:8443', unixepoch());`
- Secrets on the Pages project (Settings > Variables and Secrets, type Secret, Production):

| Secret | What |
| --- | --- |
| `DOOR_BOX_KEYS` | `{"<castle>": ["<64 hex>"]}`: each box's secret, newest first. The same hex is the box's `door.key`. |
| `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET` | Sign in with Google |
| `APPLE_CLIENT_ID`, `APPLE_TEAM_ID`, `APPLE_KEY_ID`, `APPLE_PRIVATE_KEY` | Sign in with Apple |
| `FACEBOOK_APP_ID`, `FACEBOOK_APP_SECRET` | Facebook Login |
| `TURNSTILE_SITE_KEY` (plain), `TURNSTILE_SECRET` | Optional: Turnstile on the sign-in buttons |

**Pages reads secrets when it deploys.** After adding or changing one, redeploy: Deployments >
the latest production deployment > Retry deployment (or push to `master`).

## Sign in with Google (required)

1. <https://console.cloud.google.com/> > create a project (for example "Castle").
2. APIs & Services > OAuth consent screen (Google Auth Platform > Branding): app name Castle,
   your support email, authorized domain `dogs.red`, privacy policy
   `https://castle.dogs.red/privacy.html`. Audience: **External**, then **Publish app** (in
   production). Castle asks only for `openid` and `profile`, which need no Google review.
3. Clients > Create client > **Web application**, named Castle.
   - Authorized JavaScript origins: `https://c.dogs.red`
   - Authorized redirect URIs: `https://c.dogs.red/api/door/auth/google/callback`
4. Copy the client ID and secret into `GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET`. Redeploy.

## Sign in with Apple (required; needs the paid Apple Developer account)

1. <https://developer.apple.com/account/resources/identifiers/list> > **+** > App IDs > App:
   for example `red.dogs.castle`, with **Sign in with Apple** ticked (skip if the iOS app's ID
   exists: tick it there).
2. **+** > **Services IDs**: description Castle, identifier for example `red.dogs.castle.web`.
   This identifier is `APPLE_CLIENT_ID`. Tick Sign in with Apple > Configure:
   - Primary App ID: the one from step 1
   - Domains and Subdomains: `c.dogs.red`
   - Return URLs: `https://c.dogs.red/api/door/auth/apple/callback`
3. Keys > **+**: name Castle sign-in, tick Sign in with Apple > Configure > the App ID from step
   1. Download the `.p8` file (only once). Its Key ID is `APPLE_KEY_ID`; its whole text,
   `-----BEGIN PRIVATE KEY-----` to `-----END PRIVATE KEY-----`, is `APPLE_PRIVATE_KEY`.
4. Your Team ID (top right of the developer site, 10 characters) is `APPLE_TEAM_ID`. Redeploy.

c.dogs.red makes Apple's client secret itself on every sign-in (an ES256 JWT signed with that
key through Web Crypto), so nothing expires every six months. Apple gives a person's name only
the first time they sign in to Castle; it is kept then.

## Facebook Login (nice to have)

1. <https://developers.facebook.com/apps/> > Create app > use case **Authenticate and request
   data from users with Facebook Login**.
2. Facebook Login > Settings > Valid OAuth Redirect URIs:
   `https://c.dogs.red/api/door/auth/facebook/callback`. Permissions: `public_profile` only.
3. App settings > Basic: privacy policy `https://castle.dogs.red/privacy.html`, app domain
   `c.dogs.red`. Copy App ID and App secret into `FACEBOOK_APP_ID` and `FACEBOOK_APP_SECRET`.
4. Switch the app to **Live**. Redeploy.

## Security notes

- Codes are traded for tokens straight with each provider's token endpoint over TLS, with PKCE
  for Google; the ID token's audience, expiry and nonce are checked (OpenID Connect Core
  3.1.3.7 lets the TLS connection stand for the signature there). Facebook calls carry
  `appsecret_proof`.
- Sign-in state is a random value in a `__Host-` cookie (SameSite=None only because Apple posts
  back from its own site), matched against D1 and used once within ten minutes.
- The c.dogs.red session is a `__Host-door` cookie, HttpOnly, Secure, SameSite=Lax, 60 days;
  D1 keeps its SHA-256.
- Form posts are refused from any other origin. Pages carry a strict content policy (a nonce
  for the one script), `noindex`, no referrer.
- Rate limits per address in D1: pages 60, sign-ins 20, status checks 400 per ten minutes; a
  box's calls 900 per ten minutes.
- A box's calls are signed over its name, the time (90 seconds of skew), the method, the path
  and the body's SHA-256; a ticket is signed under a different label, so neither passes as the
  other.
- A compromised Cloudflare account could mint tickets, but the box lets in only people it
  approved, never an admin, and only into Shared.
