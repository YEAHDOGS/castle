# Self-hosting Castle

Goal: someone installs the Castle Client Apps, makes an account, and turns a spare computer into their
own castle that runs day and night and updates itself, with no Cloudflare or DNS work per Castle Host.
First customer: a friend with an old laptop.

## The flow

1. Signed out: Welcome, sign in (Clerk at castle.dogs.red, or Tailscale).
2. Signed in, no castles: **No castles yet. Create one?** Three ways (`app/src/components/NewCastle.svelte`,
   and `castle.dogs.red/new` on the web, `accounts/lib/pages.js` `newCastlePage`):
   - **I bought Castle hardware**: greyed out, "Coming soon", does nothing.
   - **Host my own on another machine**: get the Castle Client App there, sign in, pick *Use this as a
     Castle*. No screen? One line on a Linux server (below). A code from a server is typed at
     castle.dogs.red/new, never in the app.
   - **Use this as a Castle**: the setup wizard. Desktop app only; on the web and Android it is
     shown disabled with one line why.
3. With castles, **+ NEW CASTLE** under the list opens the same three.

## Use this as a Castle (the wizard)

`app/src/components/UseThisCastle.svelte`, choices in `app/src/lib/host-setup.js`
(`host-setup.test.js`). Storage → Access → Checks → Backup way in → Name → Done. Settings > Storage > Castle setup
opens the same screens without Name; Save restarts the Castle Host with them.

- **Storage**: the drives the Castle Host sees (`GET /api/v1/host/drives`). The main one is offered first:
  the most free space that is not the system drive and not a USB stick. Its castle folder is
  `<drive>\Castle`; on the system drive the vault stays where it is (`~/Castle`). Other drives
  can be added, named, and one marked "new files go here". One line each says what goes there.
  Changing the main drive starts fresh there; nothing is moved.
- **Access**: what Castle may touch, as switches. Chosen storage (always), the rest of this
  computer (off), USB drives (on = when someone opens one, off = never), from anywhere through
  castle.dogs.red (on), Automation Stable (on only with Docker; else "Get Docker"), phones over
  USB (off), updates (on), and which places Theater reads.
- **Checks**: Windows: runs with nobody signed in, after restarts too (the Castle service, below),
  and never sleeps on power with the lid closed; one FIX button does both, with one Windows
  permission prompt. Linux and macOS: starts at sign-in, runs with the window closed, never
  sleeps, and "stay signed in". Then Docker when the Stable is on, and the firewall (nothing to
  open: the Castle Host only calls out).
- **Backup way in**: Tailscale (below). Skippable, recommended.
- **Name**: shown name → address name (`castle.dogs.red/<name>`), checked as you type.
- **Done**: the address, a short list of what Castle can reach, and the **Health** line.

Settings > Storage shows the same Health line, **BACKUP WAY IN** and **STOP HOSTING** (removes the
service, the sign-in start and keep-awake; the files stay).

### Health

One line on the host (`app/src/components/HostHealth.svelte`, `healthParts` in host-setup.js):
`Runs 24/7 · Never sleeps · Online · Backup way in`, green when fine, orange when not, with a FIX
where a button can fix it. From the app (`host_health`: the service's state from `sc query`, the
power plan read back now, Tailscale), castled `/door/pair` (`online`: the uplink is open right now)
and `/updates` (an update ready, signed; "Updates by hand" when this build has no release key).

**Stopped, and its FIX** (Windows): the service being there is not the service running. FIX turns
hosting on again (`host_here.rs` `set_service`, `host_service.rs` `change`), and what that does
depends on the service as it is now: running or on its way there, nothing; stopped, started with
`sc start` and no permission prompt (signed-in people may start it; "already running", 1056, is
fine too); missing, installed through the prompt. If Windows will not start it (set up before
signed-in people were allowed to, or disabled), it is set up again through the prompt, which
starts it.

## Windows host: the Castle service

A Windows computer that hosts a castle runs it as a real Windows service, so a Windows Update
restart, a power cut or a signed-out computer does not take the castle down
(`castled/src/winservice.rs`, `app/src-tauri/src/host_service.rs`).

- **Install**: Checks' FIX runs the app's own castled elevated (`castled service install --data
  <vault> --port 8787 --profile <home> ...`), through Windows' permission prompt, once, with no
  window (ShellExecuteEx "runas", hidden). It copies itself to `%ProgramFiles%\Castle Box\castled.exe`
  (only administrators can change a program that runs as LocalSystem), writes `service.json` beside
  it, and with sc.exe: creates `CastleBox` (start: automatic, before anyone signs in), restart on
  failure after 5 s, 30 s, then every minute (failure flag on), lets signed-in people **start** it
  (never stop it), and starts it. `--dry-run` (or `CASTLE_SERVICE_DRY_RUN=1`) prints the steps.
- **Which build it runs** (`service.json` `build`, `stamped`; `winservice.rs` `stamp`): a castled
  built by GitHub carries its windows-N (`GITHUB_RUN_NUMBER`, `release.rs` `built`); one made by
  hand is 0. `build` is always the number of the `castled.exe` beside it. An install copies the
  app's castled and writes that one's number, unless the one there is known to be newer (the
  service updated itself overnight, and moving the vault reinstalls from an older app): then the
  newer program stays, with its number. `stamped: true` says the number was written that way; a
  `service.json` from before has no such mark, so nothing is kept on its word. A build made by
  hand is installed as asked, as 0, so the nightly updater takes the newest promoted one over it.
- **The app in a browser, from the Castle Host itself**: the desktop app ships the built web app beside its
  castled (`tauri.windows.conf.json` `resources`: `../dist/` as `web/`, so **`npm run build` comes
  before any Tauri build or `cargo test` in `app/src-tauri`**). Install copies it to `Castle Box\web`
  and the service runs the Castle Host with `--web` on it when it holds an `index.html`. The Castle Host still
  listens on 127.0.0.1 only: what reaches it is `tailscale serve` (below), so
  `https://castle.<tailnet>.ts.net` opens Castle in any browser on the tailnet, with
  castle.dogs.red out of the way. The folder is always the service's own, never one named in
  `service.json`. A copy that fails leaves the one that was there. The nightly updater replaces
  `castled.exe` alone: the web app is brought by the next install.
- **The service** (`castled service run`, started by Windows): a supervisor. It runs the Castle Host as a
  child (`castled --data ... --bind 127.0.0.1:8787`), starts it again at once on exit 75 (pairing,
  setup change), after a crash with a growing wait (5 s doubling to 5 min, never giving up, back to
  5 s after 10 healthy minutes), holds the computer awake (`SetThreadExecutionState`), and writes
  the Castle Host's output to `%ProgramData%\Castle\box.log` (kept under 10 MB, one old copy).
- **The app** never starts a Castle Host of its own when the service is there: it starts the service if it
  is stopped (`sc start`, no prompt) and connects to it as before. At sign-in it is only the tray
  icon and the window. Quit leaves the castle running ("Quit Castle (the castle keeps running)").
- **Moving the vault** reinstalls with the new folder (one more prompt). **Stop hosting** runs
  `castled service remove` (one prompt): stops and deletes the service, removes `Castle Box` and
  the log; the vault is untouched and the app runs its own Castle Host again. A folder of the service's
  that holds a vault (or is inside one) loses only the service's own files.
- **Uninstalling Castle** (`app/src-tauri/nsis/hooks.nsh`, `NSIS_HOOK_PREUNINSTALL`): the service
  is its own copy of castled, outside the app's folder, and would go on running a castle whose
  settings nobody can reach. So the uninstaller, when the `CastleBox` registry key is there, asks
  whether to remove the service too, and runs `castled service remove` elevated (one prompt). Never
  in an update (`/UPDATE`) or a passive reinstall (`/P`): the castle keeps running across those. A
  silent uninstall (`/S`) takes Yes. The vault is never touched, and a refused prompt is said once
  and does not stop the uninstall.
- **LocalSystem, not an account of its own**: the Castle Host must read and write the vault wherever the
  owner put it (their profile, another drive), see every drive, reach Docker's and Tailscale's
  local APIs, and keep files the owner can open: what it writes takes the folder's permissions, so
  the owner keeps full control of their vault. The cost: an admin's Box terminal on a Windows
  host is LocalSystem (see "Admins still reach the whole machine").
- **Nothing a person can change runs as SYSTEM** (`castled/src/service_paths.rs`). The Castle Host keeps
  the service's own profile (SYSTEM's); the owner's folder reaches it only as
  `CASTLE_OWNER_PROFILE` (Theater's suggested folders), never as `USERPROFILE`, `APPDATA` or
  `LOCALAPPDATA`. The supervisor gives the Castle Host a PATH of System32 and only the folders that
  administrators alone can change; Health lists the rest ("Not on the service's PATH"). Every
  program the Castle Host starts (git, docker, pwsh, powershell, ffmpeg/ffprobe, tailscale, node,
  smartctl, ...) goes through one place, `service_paths::command`: by a whole path only, where
  it installs itself (`%ProgramFiles%\Git\cmd\git.exe`, `Docker\Docker\resources\bin`,
  `PowerShell\7`, `Tailscale`, `smartmontools\bin`, System32) or where `service.json` `tools`
  names it (`"tools": { "ffmpeg": "C:\\Program Files\\ffmpeg\\bin\\ffmpeg.exe", "ffprobe":
  ... }`), and only when the file, its own folder (new files included: Windows
  loads a program's DLLs from there) and the folders above can be changed by administrators
  alone. Never by name on the PATH. It starts with none of the Castle Host's settings but Windows' own
  and Castle's (env cleared, a short list kept); git with no config and no hooks
  (`GIT_CONFIG_GLOBAL=NUL`, `GIT_CONFIG_NOSYSTEM=1`, `core.hooksPath=NUL`, `core.fsmonitor=false`),
  docker with `DOCKER_CONFIG` in `%ProgramFiles%\Castle Box\docker`. A program that fails the
  check is not started (the Castle Host's log says why, once). Off the service none of this applies.
- **Off under the service: Phoenix, the Automation Stable, docked phones, a deployment's adb
  and fastboot, the Arcade.** Each kept turning up another way for a person to plant a script or
  program that SYSTEM then runs (the Arcade's emulators come from a games folder, often a USB
  drive, and in session 0 would show nobody a window anyway), so a hosted Windows castle does
  not run them at all: their calls answer "Not on a hosted Windows castle yet."
  (`service_paths::off_as_service`), the app shows that line in their place, the service never
  starts adb, fastboot or an emulator, and neither the Stable nor the Arcade is started from
  `--clonewars` or `--arcade`. The plan, a later change: run them as the signed-in person, not
  SYSTEM. The desktop app and a Linux Castle Host are unchanged.
- **Docker under the service** runs only while `%ProgramData%\Docker` (where docker looks for
  plugins; any signed-in person may make folders in ProgramData) is the administrators' alone:
  the Castle Host makes it with only SYSTEM and Administrators allowed, nothing inherited, or finds it
  there already; either way it must pass the same check, or docker is refused (the Castle Host's log says
  why). A pass of any check is kept for the life of the service process.
- **DOGS AI under the service** uses the service's own profile, never the owner's:
  `%LOCALAPPDATA%\DOGS AI` (its ComfyUI runtime and custom nodes are programs) is SYSTEM's own
  (`C:\Windows\System32\config\systemprofile\...`), which only administrators can change. A
  hosted castle's DOGS AI downloads its own runtime and models once; the owner's desktop copy is
  left as it is. It always gets an API key, as off this computer: anything on this computer could
  reach its port.
- **Sleep, lid, network**: the power plan never sleeps on power, lid closed too (powercfg, as
  before; Health reads it back, since switching power plans undoes it), and the service holds the
  system awake besides. A network change or a castle.dogs.red outage only closes the uplink: it
  reconnects by itself (2 s doubling to a minute), and Tailscale keeps working meanwhile.

## Backup way in (Tailscale)

When castle.dogs.red or Cloudflare is down, the owner still reaches their castle exactly as on the
owner's own Castle Host: the host is `castle` on their tailnet and `tailscale serve` hands
`https://castle.<tailnet>.ts.net` to the Castle Host on 127.0.0.1. The app's tailnet search finds it from
the phone or laptop (`app/src-tauri/src/tailnet.rs`), and castled signs the owner in with nothing
typed when Tailscale says the device is on the same Tailscale account (`castled/src/tailnet.rs`).

`app/src-tauri/src/way_in.rs`, `app/src/components/BackupWayIn.svelte`:

1. **Get Tailscale** (Windows): downloads `tailscale-setup-latest-amd64.msi` (arm64 on ARM) from
   pkgs.tailscale.com, checks Windows says it is signed by Tailscale Inc. (`Get-AuthenticodeSignature`),
   runs it with msiexec `/passive` through one permission prompt. Elsewhere: opens the download page.
2. **Sign in to Tailscale**: `tailscale login --hostname=castle --unattended` with no window; the
   sign-in page opens in the browser ("the same Google or Apple account as Castle").
   `--unattended` keeps Tailscale on with nobody signed in to Windows.
3. **Turn it on**: `tailscale serve --bg http://127.0.0.1:8787`. A new tailnet first asks to allow
   HTTPS: that page opens too.
4. Status: signed in as who, reachable as `castle.<tailnet>.ts.net`. One line: the phone and laptop
   need Tailscale signed in to the same account, with IPHONE, ANDROID and COMPUTER links.

castled on Windows tells a call that came through `tailscale serve` from one another local program
made by the connection's owning process (iphlpapi's TCP table, then the process's path must be
`%ProgramFiles%\Tailscale\tailscaled.exe`), as Linux does with root's sockets in /proc.

The Linux installer does the same at its end when `tailscale` is installed (`tailscale up
--hostname=castle` prints the sign-in link, then `tailscale serve --bg`).

### Enforced by the Castle Host, not the app

`castled/src/setup.rs`, kept in `setup.json` beside the door secret (the state folder on a
server, the vault's `.castle` folder in the desktop app). Read once at start; a change restarts.

| Choice | What castled does |
| --- | --- |
| Rest of this computer: off | Storage's host view reaches only the vault and the chosen folders, by path and by where links lead (`host.rs` `guard`), and lists those folders as its drives. Theater's library folders (`host.stat`) and where downloads land (`host.folder_for_new`) go through the same guard. |
| USB drives: off | Not listed; nothing on one opens. |
| Phones: off | Every `/docked` call is refused. |
| Stable: off | Every `/clones` call is refused. |
| From anywhere: off | The uplink is not opened: castle.dogs.red cannot reach the Castle Host. |
| Updates: off | The Linux nightly updater and the Windows service's updater install nothing. |

No `setup.json` (every Castle Host before this): everything as before. The installer writes one for
servers: own folders only, USB when opened, remote on, phones and Stable off, updates on.

**Setup changes only at the computer.** `PUT /setup` and `POST /door/pair` are refused unless
they come from the computer itself (loopback, not through a proxy, the door or the tailnet):
an admin signed in through castle.dogs.red cannot turn "Rest of this computer" back on
(`main.rs` `LOCAL_ONLY_CALLS`).

**Admins still reach the whole machine** through what is made for that: the Box section's
terminal and console, and the AI's tools. Those run as the Castle Host's own account, so "Rest of this
computer: off" does not bound them: it bounds Storage, Theater and downloads, for everyone. Only
make admins of people you would hand the computer to.

The desktop app (`app/src-tauri/src/host_here.rs`) does what only it can: start at sign-in, keep
running with the window closed, keep the computer awake (Windows: the power plan never sleeps on
power, lid closed included, via powercfg with no window, and turning it off puts back what the
power plan said before (kept in `power-before.json`); Linux: a `systemd-inhibit` child while
Castle runs; macOS: `caffeinate`), and move the vault (`box.json` `data`). A Castle Host that exits with
code 75 is started again quietly (pairing, a setup change).

## Linking a Castle Host to an account (pairing)

Device-flow style, the Castle Host's own secret never shown to anyone (`castled/src/door/pair.rs`,
`accounts/lib/door.js` `pairCastle`, `accounts/edge/worker.js` pair_codes):

1. The Castle Host makes a 256-bit secret (`door.key`, 0600) and sends it with its host name to
   `POST /api/door/pair/start`; it gets a short code and `castle.dogs.red/pair?code=…`.
2. The person approves it signed in: on that page (one name field), or the app does it straight
   away with its own account (`POST /api/door/pair`, bearer).
3. castle.dogs.red makes the castle (`reach = 'uplink'`), stores the key (`box_keys`), makes the
   person its owner, and nudges the Castle Host.
4. The Castle Host polls (`/api/door/pair/poll`), writes `door-pair.json` (castle, title, owner), and
   restarts with its door on. The owner's account is the Castle Host's Owner at the door.
5. The app that ran the wizard, on the computer itself, is the Owner's first allowed device:
   it sends its own key with `POST /door/pair`, a call the Castle Host takes from that computer only.
   Every other device asks, and the Owner allows it there (`notes/zero-trust.md`, "Devices").
   castle.dogs.red's part in pairing gives it no way in.

The page says, under the machine's name and where it asked from (city and country, as
Cloudflare saw it): **"Only continue if you are setting up this machine right now."** A code
is a request to own a machine: someone else's code, sent to you, would make you the owner of
a Castle Host they control, and your castle's members their visitors.

`castled pair` does this on a server with no screen (the installer runs it; `sudo castle-pair`
again later). `POST /api/v1/door/pair` does it for the app.

## Reachability: the uplink (decision)

**Chosen: the Castle Host dials out one WebSocket to a Durable Object, and castle.dogs.red/<castle>
travels down it.** `accounts/edge/uplink.js` (`BoxUplink`, one object per castle) and
`castled/src/door/uplink.rs` (in-house RFC 6455 client over reqwest's HTTP/1.1 upgrade).

- Nothing on the Castle Host listens to the internet, no tunnel program, no DNS record, no Cloudflare
  setting per Castle Host, no privileged API token anywhere.
- Free plan: SQLite Durable Objects are on the free plan. The WebSocket Hibernation API keeps an
  idle Castle Host free (`ping` is answered by the runtime without waking the object). Each proxied
  request is one DO request; messages from the Castle Host bill 20:1.
- Quota: the Castle Host no longer asks for join requests every 20 s when uplinked: castle.dogs.red
  sends `nudge` the moment someone asks, and the Castle Host looks every 5 min besides. That keeps a
  quiet castle to a few hundred Workers requests a day, far under the free 100k.
- Wire format: `[type][stream u32][payload]`, OPEN/BODY/END/HEAD/RESET/CREDIT, 2 MiB window per
  stream each way, 256 KiB pieces, 64 streams. A film streams without piling up in the object.
- The edge signs every request with `X-Castle-Edge` exactly as for the Workers VPC path, so the
  Castle Host's door checks it the same way; the uplink is only transport.
- The apps talk to the Castle Host through the sealed channel inside it (`notes/zero-trust.md`): the
  Durable Object relays ciphertext, never paths, files or sessions.

### Untrusted Castle Hosts

Anyone can pair a Castle Host, so a self-hosted Castle Host is not trusted with castle.dogs.red. Its answers
come back under castle.dogs.red's own origin, where the account session (`__Host-door`) and
every other castle's door cookie live. So, for `reach = 'uplink'` only
(`accounts/edge/worker.js` `uplinkGuard`, `accounts/lib/shell.js`):

- **Cookies in**: the Castle Host sees only `__Secure-castle`, its own door cookie (the browser only
  sends the one scoped to `/<castle>/`). Never `__Host-door`, never another castle's.
- **Cookies out**: only `__Secure-castle` with `Path=/<castle>/` and no `Domain` gets through.
- **Nothing it sends runs**: every answer gets `Content-Security-Policy: sandbox` and
  `X-Content-Type-Options: nosniff`; anything a browser would render as a page (HTML, SVG, XML,
  PDF, or no type) is `Content-Disposition: attachment`, but for its own short error pages
  (status 400+, still sandboxed); a script type is relabelled `text/plain`, so no page on
  castle.dogs.red can load it as a script. `Clear-Site-Data`, `Refresh`, `Link`, its own CSP
  and similar are dropped; a redirect may only stay inside `/<castle>/`.
- **The app page is ours**: `/<castle>/` is castle.dogs.red's own build of the app
  (`static/shell/`, built by `scripts/build-site.mjs`), with the castle's name put in; its
  scripts may only come from `/static/shell/assets/`. `/<castle>/assets/*` and root files come
  from that build too. The Castle Host only ever answers the app's calls.
- **Apps behind the door** (`/<castle>/apps/...`) are refused on self-hosted castles: an app's
  pages would need to run scripts.

**Decided 2026-12-14: no origin per castle.** Castles stay at `castle.dogs.red/<castle>` (no
new domain, no paid certificate). The rules above are the isolation and stay for good, with the
sealed channel and box-approved devices (notes/zero-trust.md, "One origin"). Also, for every
castle: no Castle Host is sent castle.dogs.red's own cookies, a Castle Host's `Set-Cookie` passes only inside
`/<castle>/`, and a browser's write with cookies must come from castle.dogs.red's own page
(`accounts/edge/worker.js` `allowedRequest`). `accounts/test/one-origin.test.js` checks that no
Castle Host answer under any `/<castle>/` path is served as a page, a script or an SVG.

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
  answers 429 "used today's share" until 00:00 UTC. The count rides on the Castle Host's socket
  (`serializeAttachment`, kept through hibernation at no cost) and is written to storage every
  10 minutes and on each new socket.
- **Requests**: the free plan gives 100,000 Workers requests a day for the account. Each call to
  a self-hosted castle is about 3 (the Pages Function, castle-edge, the Durable Object), so a
  castle's 10,000 calls are about 30,000 requests at most. Several busy self-hosted castles can
  still use up the day: watch the Cloudflare dashboard, and Workers Paid ($5 a month, with
  10M requests and 400,000 GB-s a month included) is the real answer once there are customers.
- **Stalls**: a Castle Host that sends nothing for 60 s is cut off (504 before its answer starts, the
  stream ends after). A big upload is never cut while it moves: the wait counts from the last
  progress, not from the start.
- **Memory**: a Castle Host gets 2 MiB of credit per stream; past it the stream is reset. All streams
  together may hold at most 32 MiB waiting in the object.

### Live updates

castle.dogs.red refuses held-open streams (`text/event-stream`) to self-hosted castles:
409 with `X-Castle-Live: off`, before the Castle Host is reached when the app says it wants one
(`Accept: text/event-stream`). The app then asks instead:

- Alerts: `GET /alerts?after=<seq>` every 3 minutes, only while the window is in view
  (about 480 calls a day for a window left open all day; nothing while it is hidden).
- Downloads: the list every 20 s while Downloads is open.
- Torrent notices: off.
- The phone's watcher: tries again every 30 minutes and says nothing (no phone alerts there).

Rejected: `trycloudflare` quick tunnels (testing only, no uptime promise, random hostnames);
named tunnels created per Castle Host through the API (a privileged account token on the server side,
a DNS record and the `cloudflared` binary on every Castle Host); Tailscale Funnel (retired for doors).
The owner's own Castle Host keeps its Workers VPC tunnel (`reach = 'vpc'`).

## Install on a server (no screen)

```
curl -fsSL https://castle.dogs.red/install.sh | sudo bash
```

`scripts/install-castle.sh`, served at castle.dogs.red/install.sh by `scripts/build-site.mjs`.

- **Supported**: Ubuntu Server 24.04 LTS or newer, Debian 13 or newer, x86-64, systemd
  (castled is built on ubuntu-24.04: glibc 2.39, libssl3). Others are refused with one line.
- Installs the newest **box-N** release (`castled`, `web.tgz`, checked against `SHA256SUMS`) in
  `/opt/castle`, runs it as the `castle` system account (`castle.service`, `Restart=always`,
  the Castle Host's hardening, writes only `/var/lib/castle`), starts on boot.
- Lid closed: logind ignores the lid switch, and the sleep targets are masked.
- Updates: `castle-self-update.timer` nightly (04:00 + up to 90 min); keeps `.prev`; puts it back
  if the new one does not answer `/api/v1/hello` within two minutes.
- Pairing: prints the link and waits; when approved it restarts the service.

For an old laptop with a screen, the desktop app is simpler: install it, sign in, *Use this as a
Castle*.

### Updates

One rule on every system: **every build starts as a pre-release; a computer that hosts a castle
installs only builds the owner promoted, and only signed.** Computers that only use Castle keep
taking every build.

| Release | Built by | Who installs it |
| --- | --- | --- |
| `box-N`: castled (Linux), web.tgz, SHA256SUMS, SHA256SUMS.sig | `box-build.yml` | Linux servers (install.sh's nightly updater), once promoted and signed |
| `windows-N`: castle-windows-latest.exe, castled-windows.exe, SHA256SUMS, SHA256SUMS.sig | `windows-app.yml` | the Castle service on Windows hosts (04:00-06:00, once promoted and signed); the app on a host (promoted and signed); the app on every other Windows computer (every build) |
| Linux and macOS desktop hosts | | by hand: the app is installed by hand there |

**How the owner promotes a build**: GitHub > Releases > the box-N or windows-N > Edit > untick
**Set as a pre-release** > Update release. Leave "Set as the latest release" unticked (latest
stays the newest Android build, which the README's button uses). Promote the box-N and the
windows-N built from the same commit together. The newest promoted one wins; nothing older is
ever installed.

Castle setup's **Updates** switch is real on Linux servers (the nightly updater) and Windows hosts
(the service's updater). A Castle Host shows "Update ready: box-N, signed by Castle releases" with the
release's "What changed" list (castled `GET /api/v1/updates`, looked up every 6 hours, never
installing anything itself). A Windows service build that does not answer `/api/v1/hello` within
two minutes is put back and never tried again (`service.json` `refused`).

### Signed releases

castle.dogs.red only relays: whoever runs it must never be able to get into a customer's castle,
so it must not be able to hand a castle a server build. Every hosting machine checks, on the
machine, before anything is put in place, that the release's SHA256SUMS carries a valid **Ed25519**
signature from the **Castle releases** key and lists the file with its hash:

- Linux: the nightly updater asks the castled already installed: `castled verify-release
  SHA256SUMS SHA256SUMS.sig TAG` (0 signed for TAG, 1 not, 2 no key). It never asks the castled
  it just downloaded (it would vouch for itself). With no castled yet (a first install), or one
  that cannot tell (2, or a castled from before verify-release, which prints its usage), it
  checks with `openssl pkeyutl -verify` against the key written into install-castle.sh
  (`RELEASE_KEY`, kept equal to release-key.pub by castled's tests); with no key there either,
  only install.sh (`--install`) puts a release in place, with a warning, and the nightly update
  installs nothing. So running install.sh again always repairs a Castle Host
  (`scripts/install-castle.test.sh` runs the updater against a fake GitHub and fake castleds).
  Which release is newest is read from GitHub's list as JSON (python3 or jq), only a full
  release: not a draft, not a pre-release.
- Windows service: castled itself (`release.rs`, `winservice.rs`).
- The Windows app on a host: `update.rs` refuses an update without a valid signature.

Each signed SHA256SUMS ends with the line `tag: <kind>-<N>` (sign-release.sh adds it) and is good
only for that release: an old signed build published again under a newer tag (to roll castles
back to a build with known holes) is refused everywhere.

The public key is `castled/src/release-key.pub` (64 hex characters), built into castled and the
app (ring, the one crypto crate the security work shares). The private key exists only as the
GitHub Actions secret `CASTLE_RELEASE_KEY`; `scripts/sign-release.sh` signs with it and refuses
to sign with a key that is not the one in release-key.pub. **Until the owner makes the key, no
castle updates itself** (builds are published unsigned and Health says "Updates by hand").

How the owner makes it, once, in Git Bash on their own computer:

```
openssl genpkey -algorithm ed25519 -out castle-release.pem
openssl pkey -in castle-release.pem -pubout -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n'
```

1. Put the 64 hex characters the second line prints on a line of their own in
   `castled/src/release-key.pub`, and the same 64 characters in `RELEASE_KEY="..."` in
   `scripts/install-castle.sh`, and commit both.
2. GitHub > the repo > Settings > Environments > `release` (or New environment `release`), with Deployment
   branches limited to `master` (so no other branch, pull request or workflow can read the key);
   in it, Add environment secret: name `CASTLE_RELEASE_KEY`, value: the whole of
   `castle-release.pem` (the BEGIN and END lines too). The Castle Host build's `publish` job already
   runs in `release` (`.github/workflows/box-build.yml`; GitHub made the environment, empty, on
   its first run), and so does `windows-app.yml`'s, on `master` only: its build job has no write
   access and never sees the key. Not a
   repository secret: every workflow on every branch could read that one.
3. Keep `castle-release.pem` offline (a password manager or a USB stick in a drawer), then delete
   it from the computer. Anyone with it can sign builds every castle will install.

Builds made before step 1 have no key in them: such a castle installs no updates by itself until
it is updated once by hand (the app reinstalled, or install.sh run again).

## Customer setups

Every customer uses the Castle Client App with buttons; nobody types a command. Accounts needed: a
**Castle account** (by invite from the owner: Clerk sign-up is restricted), and for the backup way
in a free **Tailscale account** (sign in with the same Google or Apple account). Nothing else.

| Setup | Who | What the customer does | Runs with nobody signed in | Updates |
| --- | --- | --- | --- | --- |
| **Windows host** (primary) | anyone with a spare PC or laptop | Install Castle > sign in > **Use this as a Castle** > pick the drive > Next > Next > **FIX** (Windows asks once: Yes) > **Get Tailscale** (Windows asks once: Yes) > **Sign in to Tailscale** in the browser > **Turn it on** > name it > **Make it** | yes (the Castle service) | promoted, signed, nightly |
| macOS host | Mac owners | Install Castle > sign in > Use this as a Castle > same steps; Tailscale from the Mac App Store, signed in | no: stays signed in | by hand (app reinstall) |
| Linux desktop host | Linux desktop users | Install Castle > sign in > Use this as a Castle > same steps; Tailscale from tailscale.com | no: stays signed in | by hand (app reinstall) |
| Linux server via install.sh | power users only | one pasted line on Ubuntu 24.04+/Debian 13+, approve the link it prints; Tailscale's link too if installed | yes (systemd) | promoted, signed, nightly |
| Official Castle hardware | coming soon | plug it in, approve | yes | promoted, signed |

On every device that opens the castle: the Castle Client App (or castle.dogs.red in a browser), signed in;
for the backup way in, Tailscale signed in to the same Tailscale account.

## What the owner must do (Cloudflare, nothing on Clerk)

1. D1: apply `accounts/migrations/0004_self_host.sql` to `castle-accounts` (and preview). Until
   then, castle pages still work (`castleByName` falls back when `reach` is missing).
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
- Windows host, backup way in, signed releases (2026-12-14, Windows laptop, nothing installed):
  castled `cargo test` (571 pass; `ai::castles_own_copy` needs the app/ai submodule): the service
  plans, sc.exe parsing, the permission string, backoff, the nightly window, promoted-release
  picking, Ed25519 checks against a signature `scripts/sign-release.sh` made with openssl, and
  the Windows TCP-table owner lookup. `castled service install|remove --dry-run` printed the
  steps and changed nothing; `service run` by hand refuses; `verify-release` with no key says 2.
  Tauri `cargo test` (26 pass): sc state, command-line quoting, SHELLEXECUTEINFOW's size,
  Tailscale status/serve/link parsing, the installer signature check, signed update checks.
  App: `npm run build`; `node --test` (179 of 180: `redos.test.js` times out on this busy laptop
  on regexes this work did not touch). `bash -n` on install.sh, its updater and sign-release.sh.

## Not done yet

- **Not run on a real Windows machine**: the service install/remove (UAC prompt, sc.exe, the
  service starting before sign-in and after a reboot, the update swap and its restart), the
  uninstaller's question and its prompt, the Stopped FIX, `--web` over the tailnet, Tailscale's
  install, `login --unattended`, `serve`, LocalSystem reading Tailscale's local API, and the owner
  sign-in over the tailnet on Windows. Unit tests cover the plans, parsing and checks; the first
  run needs a Windows VM (a throwaway one: it installs a service and Tailscale).
- The release key: until the owner makes it (above), nothing updates itself.
- The Linux installer has not run with signed releases on a real server.

- Not run against Cloudflare: the uplink through real Pages + Durable Object, and the app's
  wizard on a real computer end to end. First run: a test castle on a spare machine.
- The installer has not run on a real Ubuntu/Debian machine (it creates an account and system
  units, so not in this laptop's WSL).
- The desktop app's own updates are Windows-only (windows-N); a Linux or macOS desktop castle
  updates only when its app is updated by hand.
- "New files go here" is saved but not yet used: new files go to the vault; the extra places are
  reached through Storage's This computer view.
- USB "ask" means "listed, opened when someone opens it", not a prompt to the owner.
- Theater folders are saved in setup.json but Theater does not yet read them from there.
- Castle hardware: coming soon.
- No apps behind the door on self-hosted castles (their pages would run on castle.dogs.red, and
  castles share that one origin by decision, see "Untrusted Castle Hosts"); no live updates, torrent
  notices or phone alerts on them either.
- A box-N or windows-N must be promoted by hand before any castle gets it.
- macOS desktop hosting: keep-awake only (no lid handling).
- Multi-castle: the app lists every castle the account is in and + NEW CASTLE adds more; a
  person can own several; nothing else changed.
