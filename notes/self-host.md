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
| Rest of this computer: off | Storage's host view reaches only the vault and the chosen folders, by path and by where links lead (`host.rs` `guard`), and lists those folders as its drives. |
| USB drives: off | Not listed; nothing on one opens. |
| Phones: off | Every `/docked` call is refused. |
| Stable: off | Every `/clones` call is refused. |
| From anywhere: off | The uplink is not opened: castle.dogs.red cannot reach the box. |
| Updates: off | The server's nightly self-update does nothing. |

No `setup.json` (every box before this): everything as before. The installer writes one for
servers: own folders only, USB when opened, remote on, phones and Stable off, updates on.

The desktop app (`app/src-tauri/src/host_here.rs`) does what only it can: start at sign-in, keep
running with the window closed, keep the computer awake (Windows: the power plan never sleeps on
power, lid closed included, via powercfg with no window; Linux: a `systemd-inhibit` child while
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

`castled pair` does this on a server with no screen (the installer runs it; `sudo castle-pair`
again later). `POST /api/v1/door/pair` does it for the app.

## Reachability: the uplink (decision)

**Chosen: the box dials out one WebSocket to a Durable Object, and castle.dogs.red/<castle>
travels down it.** `accounts/edge/uplink.js` (`BoxUplink`, one object per castle) and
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

Releases: `.github/workflows/box-build.yml` now publishes `box-<run>` (latest=false) on every
master push touching `castled/` or `app/`. The owner's box still takes builds by hand.

## What the owner must do (Cloudflare, nothing on Clerk)

1. D1: apply `accounts/migrations/0004_self_host.sql` to `castle-accounts` (and preview).
2. `castle-edge` (`accounts/edge/wrangler.jsonc`): set the D1 binding `DB`'s `database_id` (it says
   `REPLACE_WITH_CASTLE_ACCOUNTS_ID`), then deploy: it adds the `UPLINK` Durable Object
   (`BoxUplink`, migration tag `v2`, `new_sqlite_classes`).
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
- macOS desktop hosting: keep-awake only (no lid handling).
- Multi-castle: the app lists every castle the account is in and + NEW CASTLE adds more; a
  person can own several; nothing else changed.
