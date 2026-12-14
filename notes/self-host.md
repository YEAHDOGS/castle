# Self-hosting Castle

Goal: someone installs the Castle apps, makes an account, and turns a spare computer into their
own castle that runs day and night and updates itself, with no Cloudflare or DNS work per box.
First customer: a friend with an old laptop.

## The flow

1. Signed out: Welcome, sign in (Clerk at castle.dogs.red, or Tailscale).
2. Signed in, no castles: **No castles yet. Create one?** Three ways (`app/src/components/NewCastle.svelte`,
   and `castle.dogs.red/new` on the web, `accounts/lib/pages.js` `newCastlePage`):
   - **I bought Castle hardware**: greyed out, "Coming soon", does nothing.
   - **Host my own on another machine**: get the Castle app there, sign in, pick *Use this as a
     Castle*. No screen? One line on a Linux server (below). A code from a server is typed at
     castle.dogs.red/new, never in the app.
   - **Use this as a Castle**: the setup wizard. Desktop app only; on the web and Android it is
     shown disabled with one line why.
3. With castles, **+ NEW CASTLE** under the list opens the same three.

## Use this as a Castle (the wizard)

`app/src/components/UseThisCastle.svelte`, choices in `app/src/lib/host-setup.js`
(`host-setup.test.js`). Storage → Access → Checks → Name → Done. Settings > Storage > Castle setup
opens the same screens without Name; Save restarts the box with them.

- **Storage**: the drives the box sees (`GET /api/v1/host/drives`). The main one is offered first:
  the most free space that is not the system drive and not a USB stick. Its castle folder is
  `<drive>\Castle`; on the system drive the vault stays where it is (`~/Castle`). Other drives
  can be added, named, and one marked "new files go here". One line each says what goes there.
  Changing the main drive starts fresh there; nothing is moved.
- **Access**: what Castle may touch, as switches. Chosen storage (always), the rest of this
  computer (off), USB drives (on = when someone opens one, off = never), from anywhere through
  castle.dogs.red (on), Automation Stable (on only with Docker; else "Get Docker"), phones over
  USB (off), updates (on), and which places Theater reads.
- **Checks**: starts with the computer, runs with the window closed, never sleeps on power with
  the lid closed (one FIX button), Docker when the Stable is on, the firewall (nothing to open:
  the box only calls out), and "stay signed in to this computer".
- **Name**: shown name → address name (`castle.dogs.red/<name>`), checked as you type.
- **Done**: the address, and a short list of what Castle can reach.

### Enforced by the box, not the app

`castled/src/setup.rs`, kept in `setup.json` beside the door secret (the state folder on a
server, the vault's `.castle` folder in the desktop app). Read once at start; a change restarts.

| Choice | What castled does |
| --- | --- |
| Rest of this computer: off | Storage's host view reaches only the vault and the chosen folders, by path and by where links lead (`host.rs` `guard`), and lists those folders as its drives. Theater's library folders (`host.stat`) and where downloads land (`host.folder_for_new`) go through the same guard. |
| USB drives: off | Not listed; nothing on one opens. |
| Phones: off | Every `/docked` call is refused. |
| Stable: off | Every `/clones` call is refused. |
| From anywhere: off | The uplink is not opened: castle.dogs.red cannot reach the box. |
| Updates: off | The server's nightly self-update does nothing. |

No `setup.json` (every box before this): everything as before. The installer writes one for
servers: own folders only, USB when opened, remote on, phones and Stable off, updates on.

**Setup changes only at the computer.** `PUT /setup` and `POST /door/pair` are refused unless
they come from the computer itself (loopback, not through a proxy, the door or the tailnet):
an admin signed in through castle.dogs.red cannot turn "Rest of this computer" back on
(`main.rs` `LOCAL_ONLY_CALLS`).

**Admins still reach the whole machine** through what is made for that: the Box section's
terminal and console, and the AI's tools. Those run as the box's own account, so "Rest of this
computer: off" does not bound them: it bounds Storage, Theater and downloads, for everyone. Only
make admins of people you would hand the computer to.

The desktop app (`app/src-tauri/src/host_here.rs`) does what only it can: start at sign-in, keep
running with the window closed, keep the computer awake (Windows: the power plan never sleeps on
power, lid closed included, via powercfg with no window, and turning it off puts back what the
power plan said before (kept in `power-before.json`); Linux: a `systemd-inhibit` child while
Castle runs; macOS: `caffeinate`), and move the vault (`box.json` `data`). A box that exits with
code 75 is started again quietly (pairing, a setup change).

## Linking a box to an account (pairing)

Device-flow style, the box's own secret never shown to anyone (`castled/src/door/pair.rs`,
`accounts/lib/door.js` `pairCastle`, `accounts/edge/worker.js` pair_codes):

1. The box makes a 256-bit secret (`door.key`, 0600) and sends it with its host name to
   `POST /api/door/pair/start`; it gets a short code and `castle.dogs.red/pair?code=…`.
2. The person approves it signed in: on that page (one name field), or the app does it straight
   away with its own account (`POST /api/door/pair`, bearer).
3. castle.dogs.red makes the castle (`reach = 'uplink'`), stores the key (`box_keys`), makes the
   person its owner, and nudges the box.
4. The box polls (`/api/door/pair/poll`), writes `door-pair.json` (castle, title, owner), and
   restarts with its door on. The owner's account is the box's Owner at the door.

The page says, under the machine's name and where it asked from (city and country, as
Cloudflare saw it): **"Only continue if you are setting up this machine right now."** A code
is a request to own a machine: someone else's code, sent to you, would make you the owner of
a box they control, and your castle's members their visitors.

`castled pair` does this on a server with no screen (the installer runs it; `sudo castle-pair`
again later). `POST /api/v1/door/pair` does it for the app.

## Reachability: the uplink (decision)

**The box dials out one WebSocket to a Durable Object. The castle origin sends requests down it.** `accounts/edge/uplink.js` (`BoxUplink`, one object per castle) and
`castled/src/door/uplink.rs` (in-house RFC 6455 client over reqwest's HTTP/1.1 upgrade).

- Nothing on the box listens to the internet, no tunnel program, no DNS record, no Cloudflare
  setting per box, no privileged API token anywhere.
- Free plan: SQLite Durable Objects are on the free plan. The WebSocket Hibernation API keeps an
  idle box free (`ping` is answered by the runtime without waking the object). Each proxied
  request is one DO request; messages from the box bill 20:1.
- Quota: the box no longer asks for join requests every 20 s when uplinked: castle.dogs.red
  sends `nudge` the moment someone asks, and the box looks every 5 min besides. That keeps a
  quiet castle to a few hundred Workers requests a day, far under the free 100k.
- Wire format: `[type][stream u32][payload]`, OPEN/BODY/END/HEAD/RESET/CREDIT, 2 MiB window per
  stream each way, 256 KiB pieces, 64 streams. A film streams without piling up in the object.
- The edge signs every request with `X-Castle-Edge` exactly as for the Workers VPC path, so the
  box's door checks it the same way; the uplink is only transport.

## Per-castle origins

`https://castle.dogs.red/home` and `/home/` sign in on Pages. An approved visitor gets a
one-use, 60-second ticket at `https://home.box.dogs.red/home/enter?t=…`. The box consumes it
and redirects to `/home/` or the requested app. The path keeps the castle name so existing
box routes, HMACs and links still work. The Worker requires the exact HTTPS host and matching
first path segment. A visit to the bare host goes to the friendly link. Invites, account pages
and `/api/door/*` stay on Pages. Old deep links redirect with their path and query intact.
Nothing from a box is forwarded by the account site: an app call to an old address there is
answered "signed out". `/account` on a castle host redirects to the account site, for older
builds of the box's web app. See [client URLs](zero-trust.md).

### Cloudflare cutover

**Do not merge or push this to master before step 4.** A push to master deploys Pages by
itself, which sends every castle to its new host, and builds new apps.

Before starting:

- **Cost:** `*.box.dogs.red` is two levels deep, so the free [Universal SSL](https://developers.cloudflare.com/ssl/edge-certificates/universal-ssl/limitations/)
  certificate does not cover it. It needs [Advanced Certificate Manager](https://developers.cloudflare.com/ssl/edge-certificates/advanced-certificate-manager/)
  (paid monthly; check the price in the dashboard). The free way is a second domain used only
  for boxes (`<castle>.<that domain>`), which needs the suffix changed in
  `accounts/lib/util.js`, `app/src/lib/cloud.js` and the route in `wrangler.jsonc`.
- Workers & Pages: note the current `castle-edge` deployment, for rollback. In the
  `dogs.red` zone → Workers Routes, check nothing already covers `*.box.dogs.red`.

Steps, in order:

1. **Certificate.** `dogs.red` zone → SSL/TLS → Edge Certificates → Order Advanced
   Certificate, hostnames `dogs.red` and `*.box.dogs.red`. Wait until it says **Active**.
2. **DNS.** DNS → Records → Add record: type **A**, name `*.box`, IPv4 `192.0.2.0`, **Proxied**
   (orange cloud), TTL Auto. This [originless placeholder](https://developers.cloudflare.com/dns/manage-dns-records/how-to/create-dns-records/#originless-setups)
   is never contacted. Leave `castle.dogs.red` as it is (Pages). Check:
   `curl -sI https://probe.box.dogs.red/` answers without a certificate error (a 522 is right
   until step 3).
3. **Worker.** From this branch at the revision that will be merged:

   ```sh
   npm --prefix app ci
   npm --prefix app run build      # app/dist: the shell uplink castles open with
   cd accounts/edge && wrangler deploy
   ```

   `accounts/edge/wrangler.jsonc` carries the [route](https://developers.cloudflare.com/workers/configuration/routing/routes/)
   and the [assets binding](https://developers.cloudflare.com/workers/static-assets/binding/):

   ```jsonc
   {
     "workers_dev": false,
     "preview_urls": false,
     "routes": [{ "pattern": "*.box.dogs.red/*", "zone_name": "dogs.red" }],
     "assets": { "directory": "../../app/dist", "binding": "ASSETS", "run_worker_first": true }
   }
   ```

   The D1, VPC, Durable Object and secret bindings are unchanged, and so is the Pages
   project's `EDGE` service binding. From this moment until Pages is deployed,
   `castle.dogs.red/<castle>` answers "not found": do step 4 straight away, at a quiet time.
4. **Pages.** Merge to master (Cloudflare Pages builds it, a few minutes).
5. **Check**, for `dogs` and, if there is one, an uplink castle:
   - `https://castle.dogs.red/dogs`, signed in, lands on `https://dogs.box.dogs.red/dogs/`;
     reload, upload and delete a file, play a film, open an app, sign out.
   - `https://dogs.box.dogs.red/_sessions/browser/check` answers 404.
   - An installed app from before the cutover goes back in by itself.
6. **Apps and the box.** Run "Build apps" for the desktop apps (Android builds on the push),
   and update the box's own web build (`box-N`). Old ones keep working in the meantime.

The uplink shell is part of the Worker now: after an app change that uplink castles should
get, repeat the build and `wrangler deploy`.

#### Rollback

The order matters. **Delete the route first:** the previous Worker dispatches its private
session calls by path on any host, so it must never be reachable from the internet.

1. Workers & Pages → `castle-edge` → Settings → Domains & Routes → remove
   `*.box.dogs.red/*`. (`wrangler rollback` does not remove routes.)
2. Deploy the previous Worker (`git checkout <previous master>`, `cd accounts/edge`,
   `wrangler deploy`), and confirm the route is still gone.
3. Revert the merge on master, so Pages serves `castle.dogs.red/<castle>/` again.
4. People sign in again once. An app that stays "offline" on a new address: sign out of the
   castle in the app and open it again. DNS and the certificate can stay.

#### What changes for people

- Every browser signs in to a castle again once (old path cookies are ignored).
- An installed app, or an open tab, with a saved `castle.dogs.red/<castle>` address is told
  "signed out" by Pages (401, nothing reaches the box) and goes straight back in with its
  Castle account. The Android watcher says it is signed out until the app is opened.
- "Sign out" in a castle's page ends the box session, then asks once more on
  `castle.dogs.red` before ending the account session: a castle's origin cannot do that.
- `castle.dogs.red`'s own cookie is now `SameSite=Strict`: a link from another site (web
  mail) can show the sign-in page for a moment before the sign-in service lets you back in.

### Untrusted boxes

- Castle sets [host-only cookies](https://developer.mozilla.org/en-US/docs/Web/HTTP/Reference/Headers/Set-Cookie#cookie_prefixes)
  (`__Host-door` on Pages, `__Host-castle` on a castle) with `Path=/`, `Secure`, `HttpOnly`,
  `SameSite=Strict` and no Domain. The Worker translates the door cookie to castled's
  private `__Secure-castle` format. VPC app cookies get host-prefixed names and are
  restored only for their own app path. Cookie writes and WebSockets require an exact
  Origin. Native clients without a browser Origin use explicit tokens, tickets, signed
  box requests or pairing codes, never browser cookies.
- Keep castled's existing `CASTLE_DOOR_URL` and `CASTLE_DOOR_CLOUD` settings. The edge
  translates a verified same-origin request to the host and Origin castled expects.
  Only the service binding's `edge.internal` host can dispatch sessions and uplink RPC.
- `uplinkGuard` still sandboxes answers, blocks active content, filters headers and
  redirects, and disables live streams. The Worker serves the trusted uplink shell and
  assets from `app/dist`. Scripted apps remain disabled for uplink castles.
- **A separate registrable domain for boxes would materially improve account isolation.**
  Sibling hosts on `dogs.red` are same-site. Strict cookies can still accompany requests
  initiated by a sibling, and a sibling could set ordinary parent-domain cookies.
  A separate site removes those risks for the account host and permits first-level
  wildcard TLS on the new zone. Castles there would still be same-site with each other.
  The owner decides whether to buy a domain. Retest ticket redirects, sign-out and
  Strict cookie behavior across sites before switching.

### Limits on the free plan

One castle must never use up what every castle shares, above all the sign-in (Workers and
Durable Objects run out together; 2026-12-14 showed what that looks like).

- **Durable Object time**: the free plan gives 13,000 GB-s a day for the whole account. An
  object is billed 128 MB (0.125 GB) for as long as it is awake: 13,000 / 0.125 = 104,000
  seconds, about **28.9 hours of awake objects a day, for everything** (SessionStore included).
  A held-open stream (live alerts, a film) keeps a `BoxUplink` awake the whole time: one admin
  window left open would be 24 hours alone.
- So each castle's `BoxUplink` has a **daily share** (`DAILY` in `uplink.js`): **2 hours
  awake** (900 GB-s, 7% of the account), **10 GiB**, **10,000 calls**; past any of them it
  answers 429 "used today's share" until 00:00 UTC. The count rides on the box's socket
  (`serializeAttachment`, kept through hibernation at no cost) and is written to storage every
  10 minutes and on each new socket.
- **Requests**: the free plan gives 100,000 Workers requests a day for the account. Each box call goes
  straight to castle-edge and then its Durable Object. Pages is only involved in sign-in and
  account operations. Static shell files use the Worker's local asset binding. Several busy self-hosted castles can
  still use up the day: watch the Cloudflare dashboard, and Workers Paid ($5 a month, with
  10M requests and 400,000 GB-s a month included) is the real answer once there are customers.
- **Stalls**: a box that sends nothing for 60 s is cut off (504 before its answer starts, the
  stream ends after). A big upload is never cut while it moves: the wait counts from the last
  progress, not from the start.
- **Memory**: a box gets 2 MiB of credit per stream; past it the stream is reset. All streams
  together may hold at most 32 MiB waiting in the object.

### Live updates

castle-edge refuses held-open streams (`text/event-stream`) to self-hosted castles:
409 with `X-Castle-Live: off`, before the box is reached when the app says it wants one
(`Accept: text/event-stream`). The app then asks instead:

- Alerts: `GET /alerts?after=<seq>` every 3 minutes, only while the window is in view
  (about 480 calls a day for a window left open all day; nothing while it is hidden).
- Downloads: the list every 20 s while Downloads is open.
- Torrent notices: off.
- The phone's watcher: tries again every 30 minutes and says nothing (no phone alerts there).

Rejected: `trycloudflare` quick tunnels (testing only, no uptime promise, random hostnames);
named tunnels created per box through the API (a privileged account token on the server side,
a DNS record and the `cloudflared` binary on every box); Tailscale Funnel (retired for doors).
The owner's own box keeps its Workers VPC tunnel (`reach = 'vpc'`).

## Install on a server (no screen)

```
curl -fsSL https://castle.dogs.red/install.sh | sudo bash
```

`scripts/install-castle.sh`, served at castle.dogs.red/install.sh by `scripts/build-site.mjs`.

- **Supported**: Ubuntu Server 24.04 LTS or newer, Debian 13 or newer, x86-64, systemd
  (castled is built on ubuntu-24.04: glibc 2.39, libssl3). Others are refused with one line.
- Installs the newest **box-N** release (`castled`, `web.tgz`, checked against `SHA256SUMS`) in
  `/opt/castle`, runs it as the `castle` system account (`castle.service`, `Restart=always`,
  the box's hardening, writes only `/var/lib/castle`), starts on boot.
- Lid closed: logind ignores the lid switch, and the sleep targets are masked.
- Updates: `castle-self-update.timer` nightly (04:00 + up to 90 min); keeps `.prev`; puts it back
  if the new one does not answer `/api/v1/hello` within two minutes.
- Pairing: prints the link and waits; when approved it restarts the service.

For an old laptop with a screen, the desktop app is simpler: install it, sign in, *Use this as a
Castle*.

### Updates

`.github/workflows/box-build.yml` publishes `box-<run>` as a **pre-release** (never latest) on
every master push touching `castled/` or `app/`. The installer and the nightly updater take only
**full** releases: a build reaches self-hosted castles once the owner promotes it (GitHub >
Releases > the box-N > Edit > untick "Set as a pre-release"). The newest promoted box-N wins.
The owner's box still takes builds by hand.

## What the owner must do (Cloudflare, nothing on Clerk)

1. D1: apply `accounts/migrations/0004_self_host.sql` to `castle-accounts` (and preview). Until
   then, castle pages still work (`castleByName` falls back when `reach` is missing).
2. Follow [Per-castle origins](#per-castle-origins) for TLS, DNS, app assets and the
   `castle-edge` deploy. The D1 ID is in the config. Keep `UPLINK` and migration `v2`.
3. Pages: no new bindings or secrets (`DB` and `EDGE` exist). Pushing to master deploys it.
4. Clerk: nothing.

## Built and checked

- accounts: pairing, uplink routing, `BoxUplink` streaming, nudges: `node --test accounts/test`
  (55 pass).
- castled: pairing, door from `door-pair.json`, the uplink client (frames, WebSocket reader,
  credit window, end to end against a pretend castle.dogs.red), setup enforcement (host view
  limited by path and links, calls refused): `cargo test` (all pass but `ai::castles_own_copy`,
  which needs the `app/ai` submodule this worktree does not have).
- App: `npm run build`, `node --test src/lib/*.test.js` (168 pass); the screens checked in a
  headless browser with a pretend desktop shell.
- Tauri: `cargo check` and `cargo test` pass.
- Installer: `bash -n` on it and on the updater it writes; the release and setup parsing tried.

## Not done yet

- Not run against Cloudflare: the uplink through real Pages + Durable Object, and the app's
  wizard on a real computer end to end. First run: a test castle on a spare machine.
- The installer has not run on a real Ubuntu/Debian machine (it creates an account and system
  units, so not in this laptop's WSL).
- The desktop app's own updates are Windows-only (windows-N); a Linux desktop castle updates the
  box only when its app is updated by hand. "Updates: off" stops only the server updater.
- "New files go here" is saved but not yet used: new files go to the vault; the extra places are
  reached through Storage's This computer view.
- USB "ask" means "listed, opened when someone opens it", not a prompt to the owner.
- Theater folders are saved in setup.json but Theater does not yet read them from there.
- Castle hardware: coming soon.
- Wildcard TLS, DNS and deployment need the owner. Apps behind the door, live updates,
  torrent notices and phone alerts remain off on self-hosted castles.
- A box-N must be promoted by hand before any self-hosted castle gets it.
- macOS desktop hosting: keep-awake only (no lid handling).
- Multi-castle: the app lists every castle the account is in and + NEW CASTLE adds more; a
  person can own several; nothing else changed.
