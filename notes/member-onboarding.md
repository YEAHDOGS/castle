# Inviting a member

A member uses a browser only: nothing to install, no Tailscale, no password on the Castle Host.
Names here are examples (`home`, Sam).

## Before the first invite

- **Box**: runs this build of `castled` and the app (older builds stop a new member at
  "Choose your own password"). `CASTLE_DOOR_NAME` is set, the door's key matches
  `DOOR_BOX_KEYS` on Cloudflare, `castle-cloudflared` is up.
- **Cloudflare**: Pages `castle` is deployed from master (this change touches
  `accounts/lib/pages.js` and `routes.js`; no migration, no `castle-edge` change).
- **Clerk**: sign-up is Restricted (invitation only); email, username and password are on;
  `https://castle.dogs.red` is an allowed origin. A new person can only make an account from
  the invitation email, so the invite must carry their address.
- **Theater**, if you will give it: set every library they must not see to **Admins**
  (Theater > Libraries). Members see the rest.

## The Owner

1. Castle > **Invites** > **New invite**.
2. **Their email**: required for someone with no Castle account.
3. Pick what they get:
   - **Member** (default): Shared, a folder of their own, their own Comms, Contacts, Calendar.
   - **Family**: the same, plus Theater.
   - **Shared files** / **Look only**: Shared and nothing else.
4. **Create invite**. "Invitation emailed to …" confirms it went. The link shown works too,
   but only for someone who already has an account.
5. When they have signed up, a prompt appears: **New member wishes to join · Sam · Gets …**.
   Tap **Approve**. (Missed it: Invites > Join requests.)
6. Later, to change or end access: Settings > People > **Permissions** or **Remove**, or
   Invites > their request > Deny. Narrowing signs them out at once.

Put files in their folder after approving, not before: a name whose folder already holds
something is never handed to a newcomer (they become "Guest").

## The member

1. Opens the email from Castle's sign-in (a development instance: the subject starts with
   "Development", and it may land in spam) and taps the link.
2. Sees "You've been invited to Home on Castle", your note, and what the invite opens.
   Chooses a username and password.
3. Is asked once: "What should we call you?"
4. "Waiting for approval". The page opens the castle by itself when you approve.
5. Lands on **Home**: Storage, Comms, Contacts, Calendar, Settings (and Theater with Family).
   Storage opens in **My files** (Documents, Music, Pictures, Videos, …); Shared is beside it.
6. Coming back: `castle.dogs.red/home`, or the same email link. Either signs them in again.
   On a second device the same link works: it says "This invite was used. Already joined?
   Sign in."

## What a member cannot reach

Enforced on the Castle Host (`castled/src/member_tests.rs` walks every call):

- anyone else's folder, the Owner's included; shared spaces they are not in;
- the Castle Host's drives, storage places, the bucket, administrative storage;
- Settings of the Castle Host, Security, the Global log, Machines, sessions;
- the Stable, docked phones, the Castle Host's terminal and screen, downloads, torrents, Network;
- Wallet and Castle Host apps (Money24) unless given; invites, people and permissions;
- Theater libraries set to Admins; other people's Comms and Contacts.

## Not built yet

- Their folder is closed by the Castle Host's rules but not encrypted: encryption needs a password
  of theirs and a way to unlock on the web.
- No per-person storage limit or upload cap: a member can fill the disk.
- Uploads through castle.dogs.red go in 100 MB pieces (works, slower than at home).
- Not yet tried on a real iPhone: checked in a headless browser at phone width only.
