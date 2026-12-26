# castled -- the Castle Host daemon

The program that runs on the Castle Host. It serves one directory (the vault) over a small
HTTP API, and every Castle client talks to that API: web, Windows, Linux, Android, iOS.
No client needs Samba. Samba can still share the same directory for anyone who wants a
mapped network drive, but the apps do not depend on it.

## Run it

```powershell
cd castled
cargo run -- --data ..\app\data\castle --web ..\app\dist
```

It prints a link ending in `#connect=<token>`. Open it and the app is connected.
`--web` is optional: without it the daemon prints the token, and you paste that into the
app's Connect screen (the server icon in the top bar).

Both are printed only to a terminal. Run as a service (systemd, the desktop app) the
output may be kept in a log, so it says where the token file is instead
(`<vault>/.castle/token`). `CASTLE_SHOW_LINK=1` prints it anyway; the Docker image sets
that, because `docker compose logs` is how a Docker Castle Host is joined.

| Flag | Default | Environment |
|---|---|---|
| `--data` vault directory | `../app/data/castle` (app/data/castle, git-ignored) | `CASTLE_DATA_DIR` |
| `--bind` address and port | `127.0.0.1:8787` | `CASTLE_BIND` |
| `--web` built Castle Client App to serve at `/` | none | `CASTLE_WEB_DIR` |
| `--clonewars` Castle's `clonewars` folder, to run automations | none | `CASTLE_CLONEWARS_DIR` |
| `--arcade` a games folder (`Consoles/` + `Roms/`) to show in Arcade | none | `CASTLE_ARCADE_DIR` |
| `--places` a folder whose subfolders the vault may be moved to from the app | none | `CASTLE_PLACES` |
| `--state` a folder outside the vault where that choice is kept (goes with `--places`) | none | `CASTLE_STATE_DIR` |
| `--names` other names the Castle Host answers to while it listens on this computer only, comma separated: the address a tunnel such as `tailscale serve` publishes it at | none | `CASTLE_NAMES` |
| `--folder-types` a file saying which folders are sealed (view only), add only, or open. Without it every folder is open. Castle only reads it: see `src/rules.rs` | none | `CASTLE_FOLDER_TYPES` |
| `--layout` the top of the storage layout (`/castle`): its folders are made at start and for each new person, and folder sites live in its `sites` folder. See Storage layout below | none | `CASTLE_LAYOUT_ROOT` |
| `--var` what the Castle Host keeps for itself in that layout (goes with `--layout`) | `/var/lib/castle` | `CASTLE_VAR_DIR` |
| `--homes` where each person's home of links is kept (`/home`): see Homes below | none | `CASTLE_HOMES` |

## Run it in Docker

The Castle Host as one container, serving the app at its own address. From the top of the repo:

```sh
cp docker-box.env.example .env      # then say where the drives are
docker compose up -d --build
docker compose logs castle          # prints  open: http://0.0.0.0:8787/#connect=<token>
```

Open that link from any device at home, with the computer's own address in place of
`0.0.0.0`. `.env` names the folder the Castle Host starts on (`CASTLE_VAULT`), up to two more drives
(`CASTLE_DRIVE_1=F:/:/drives/big`), a media folder for Theater and the port. Each drive under
`/drives` is a place the vault can be moved to from Settings > Storage (see Storage places
below). The container restarts with the computer.

What the container does not have: Clones and Arcade (they start programs on the computer
itself), DOGS AI, and the rest of the computer in Storage. It is plain HTTP, like any Castle Host
that listens beyond `127.0.0.1`: for the home network or a Tailscale link, never a port
forwarded from the router.

## What it guarantees

- **This machine only by default.** It listens on `127.0.0.1`. Binding to another address
  makes it reachable from the network over plain HTTP, and it says so at startup.
- **Token on every call.** Everything except `GET /api/v1/hello` needs
  `Authorization: Bearer <token>`. The token is created on first start and kept in
  `<vault>/.castle/token`.
- **Answers only to this computer's names.** While it listens on `127.0.0.1`, a request
  whose `Host` is anything but `127.0.0.1`, `localhost` or `[::1]` is refused, so a web page
  elsewhere cannot aim a name of its own at the Castle Host (DNS rebinding).
- **A strict content policy on everything it serves.** Code loads only from the Castle Host, Castle
  cannot be shown inside another site's frame, and no address is sent as a referrer.
- **Storage paths stay within their roots.** Names are validated and `..`, hidden names
  and links are refused for vault and core folder requests.
- **No overwrites.** An upload, new folder or restore whose name is taken becomes
  `name (2)`.
- **Whole files only.** Uploads stream to a temp file and are renamed into place.
- **Trash is reversible.** Trashed items move to `<vault>/.castle/trash` until restored or
  deleted for good.

## What it does not do yet

- **No TLS.** Use it on this machine, or through a tunnel such as Tailscale that encrypts
  the link. Do not expose it to the internet as is.
- **No pairing by code or QR.** People, their own spaces and per-device sessions are
  built (`src/people.rs`, `src/sessions.rs`); see also Who sees what below.
- **No resumable uploads.** A dropped upload starts again from the beginning.
- **Delete is an ordinary delete.** It is not a secure erase.
- **No file sync.** It is a drive you browse, not a folder that mirrors itself.

## API (v1)

All under `/api/v1`. Ids are vault paths with `/` separators; the top folder is `""`.

| Call | Does |
|---|---|
| `GET /hello` | Name and version. No token needed. |
| `GET /list?path=` | Children of a folder. |
| `GET /tree` | Every item, plus the trash. |
| `GET /stat?path=` | One item. |
| `GET /stats` | Bytes used, and used plus free disk space as `quota`. |
| `GET /file?path=` | File contents. |
| `PUT /upload?parent=&name=` | Upload; the request body is the file. |
| `POST /mkdir` `{parent, name}` | New folder. |
| `POST /rename` `{id, name}` | Rename. `409` if the name is taken. |
| `POST /move` `{id, target}` | Move into another folder. |
| `POST /star` `{id}` | Toggle the star. |
| `POST /trash` `{id}` | Move to trash. |
| `POST /restore` `{id}` | Restore a `trash:<key>` item. |
| `POST /delete` `{id}` | Delete for good (a live item or a trash item). |
| `POST /mcp` | The MCP door for an AI assistant (below). |

### MCP: an AI assistant reads Castle

`POST /api/v1/mcp` speaks MCP (JSON-RPC over HTTP, answered as plain JSON, no event
stream). Point an MCP client at `http://<box>:<port>/api/v1/mcp` with a header
`Authorization: Bearer <session>`, a session made for that AI like any device's. Its tools
only read: `list_folder` (the vault), `list_drives`, `list_drive_folder`, `search_names`
(names on a drive), `calendar_upcoming` and `box_health`. Each one is answered by the
Castle Host's own GET call with the same session, checked again, so the AI holds exactly the
rights of the person who signed it in: a member is offered and allowed only
`list_folder` and `calendar_upcoming` on what is theirs. A request with an `Origin` that
is not one of Castle's apps is refused, so no web page can use the door from a browser.
Nothing that changes anything is offered yet.

## Who sees what: Master

Everyone signed in, **the Owner included**, sees only their own files and what was shared
with them: `People/<their id>/`, `Shared/`, and the shared spaces they are in. Everything
else is the Castle Host's **administrative storage** and stays closed until Master is on:

- the rest of the vault (any top folder that is not `People`, `Shared` or `Spaces`),
- the computer's drives and folders (every `/host/...` file call),
- the cloud bucket (`/bucket...`),
- where the vault lives (`/storage/places`, `/storage/place`, `/storage/layout`),
- naming a folder for another section: a Theater library, a folder site.

Master needs two things, both checked on the Castle Host on every request (`src/master.rs`):

1. **The person may.** The Owner always may, and that cannot be taken away. Another admin may
   only while the Owner's grant stands. Members cannot have Master, including through
   a grant saved by an older version. Only the Owner grants and takes back; a grant cannot be passed on and
   nobody gives it to themselves.
2. **This device turned it on**, with the person's own password. It lasts 12 hours at most,
   is kept in memory only (a restart of the Castle Host turns it off everywhere), and ends when the
   device signs out, when the person changes their password, and when the grant is taken
   back, on every device of that person at once. Play and download links a device asked for
   with Master on end with it; a share link into administrative storage works only while its
   maker may still have Master.

A session belongs to one person, so another account on the same device starts with Master
off. Master never opens someone else's `People/<id>/` or a shared space the asker is not in.

| Call | Does |
|---|---|
| `GET /session` | Now also `master: {may, on, until, needsPassword}` for the asking device. |
| `POST /master` `{on, password}` | Turns Master on (their own password; `403` unless they may) or off for the asking device. An Owner with no password yet can turn it on only at a Castle Host that listens on its own computer alone. |
| `POST /people/master` `{id, on}` | The Owner grants or takes back. `403` for anyone else; `409` for the Owner's own. |
| `GET /people` | Each person now carries `master` (may they). Other people's is shown only to the Owner. |

Whoever holds the Castle Host token is the Owner with no device to switch: such a call asks for
Master by name, with the header `X-Castle-Master: on`. The header does nothing for a session.

Refusals say which it is: `Master is off: ...` for administrative storage, `that is someone
else's private space` for a person's own.

## The public door (needs CASTLE_DOOR_NAME)

How a member reaches the Castle Host from a phone's browser with nothing installed, or from the Castle
app away from home (`src/door.rs`, `src/door/apps.rs`, `src/grants.rs`; the cloud side is in
`accounts/README.md`). A second listener on `127.0.0.1:8788`, reached from
`https://castle.dogs.red/<castle>/` over a Cloudflare Tunnel (`castle-cloudflared.service`)
with no public hostname of its own. Every request must carry a valid, fresh (±90 s)
`X-Castle-Edge` HMAC signature (401 without it). It is a router of its own serving everything
under `/<castle>/` (404 outside it): the app, `/<castle>/enter`, `/<castle>/me`,
`/<castle>/signout`, the apps proxy `/<castle>/apps/<app>/...`, and under `/<castle>/api/v1/`
the very calls the Castle Host serves at home, with the same check (`run_checked`): an admin is an
admin on the web, and everyone else is bound by their grants.

### An invited member

Approving a join request makes them a person with **no password on the Castle Host** (they sign in
with their Castle account, by ticket), a folder of their own with Documents, Music, Pictures,
... in it, and the invite's grants. With nothing chosen those are Shared and their own folder
to write, and Storage, Comms, Contacts and Calendar: the sections that hold only their own
things. Theater shows the castle's libraries, so it is the Owner's to add.

What a member may call is one list (`grants.rs`, `CALLS`); a call not on it is an admin's.
`src/member_tests.rs` walks every call of both routers as a member and pins that list. Of note:

- **Theater** (when given): the Castle Host decides the role from who is signed in, never from the
  call. A member sees libraries for everyone, family and adults, never **Admins** ones, and
  no file paths. Libraries, scans, edits and subtitles stay an admin's.
- **Comms and Contacts**: a member's calls reach their own, whoever the call names.
- **People, Spaces and the vault's top are never taken whole**: `/download` and `/copy`
  refuse them for everyone (a zip of `People` would be every person's folder).
- **A name does not hand over a folder**: a newcomer whose name matches a folder that
  already holds something becomes Guest. Removing a person also forgets their Castle account
  at the door, so it never comes in as the next person of that name.
- Their folder is closed to everyone else by these rules, not encrypted: a door session
  carries no key (so a first password cannot be set through the door either).

| Environment | What |
| --- | --- |
| `CASTLE_DOOR_NAME` | The castle's address name at castle.dogs.red (4–30 chars, `[a-z0-9-]`, not reserved). Turns the door on. |
| `CASTLE_DOOR_URL` | Optional; defaults to `https://castle.dogs.red/<castle>`. Tailscale Funnel (`*.ts.net`) is refused. |
| `CASTLE_DOOR_BIND` | Where it listens, `127.0.0.1:8788` by default; this computer only. |
| `CASTLE_DOOR_KEY` | The file holding the Castle Host's secret (64 hex characters a line, newest first). Default `<CASTLE_STATE_DIR>/door.key`. The same secret is in castle.dogs.red's `DOOR_BOX_KEYS`. |
| `CASTLE_DOOR_CLOUD` | `https://castle.dogs.red` by default. |
| `CASTLE_APPS` | Optional JSON registry of loopback apps behind `/<castle>/apps/<app>/`. Default `<CASTLE_STATE_DIR>/apps.json`. |

A wrong setting leaves the door shut and the Castle Host running, and says why in the log.

- **Edge authentication.** Every request to the door router must carry a fresh (±90 s)
  `X-Castle-Edge: <secs>.<b64url_hmac_sha256>` over `"castle-edge\n" + secs + "\n" + METHOD + "\n" + path_and_query`.
  `X-Forwarded-For` is trusted only after that signature passes.
- **Sign-in by one-use ticket only.** `/<castle>/enter?t=` (browser) and `POST /<castle>/api/v1/enter`
  (app, `a: "app"`) check the HMAC-SHA256, 60-second expiry, one-use nonce (kept until `exp`),
  castle name, and that the person was approved by this Castle Host (`<vault>/.castle/door.json`).
  Browser sessions use `__Secure-castle` with `Path=/<castle>/; HttpOnly; Secure; SameSite=Lax`.
  Door sessions expire after 2 hours idle or 24 hours absolute; sensitive apps (`money24`) also
  require a session younger than 12 hours and an admin's device approval.
- **Grants and CSRF.** Non-admins and all door sessions are bound by `<vault>/.castle/grants.json`
  (narrowing grants ends affected door sessions at once). Cookie-authenticated mutations require
  `X-Castle-Door` and `Origin: https://castle.dogs.red` (apps proxy requires matching `Origin`).
- **Limits.** 600 calls a minute per address (20 for enter), 6,000 for everyone; 64 KB bodies
  except uploads and app requests (100 MB cap with 413); one minute timeout for non-streamed calls.

The Owner's calls, on the full API (admins only):

| Call | Does |
| --- | --- |
| `GET /door` | `{on, name, address, door, requests, invites, members}`: join requests, invites (with uses, who used them, bound person, state, grants, label, note), and members with grants. |
| `POST /door/invites` | `{label?, expires\|expiresIn (max 90d), maxUses? (1-50), onePerson?, grants?, note?}`: makes an invite and sends its plain-word grant summary to castle.dogs.red. |
| `POST /door/invites/edit` | `{id, label?, expires?, maxUses?, onePerson?, grants?, note?}`: edits an existing invite. |
| `POST /door/invites/revoke` `{id}` | Ends an invite link. |
| `POST /door/decide` `{person, approve, grants?}` | Approves (applying optional `grants` override or invite preset) or denies/revokes (ending sessions; files stay). |
| `GET/PUT /door/page` | Reads or sets the castle's customizable base page. |
| `POST /door/link` | Creates a one-use claim code to link the Owner's Castle account. |
| `GET /door/apps`, `POST /door/apps/decide` | Lists apps behind the door and approves or refuses devices for sensitive apps. |
| `GET/PUT /people/{id}/grants` | Reads or sets a person's grants (narrowing ends their door sessions immediately). |

The Castle Host asks castle.dogs.red for join requests every 20 seconds (every 5 minutes with its uplink
open, which says `nudge` the moment someone asks); each new one is a `door.join-request`
entry in the Global log, which the Owner's app turns into an Approve / Deny prompt.

### A self-hosted Castle Host: pairing and the uplink

A Castle Host with no tunnel of its own (`notes/self-host.md`). `castled pair --state DIR` (or
`POST /api/v1/door/pair` from the app) makes `door.key`, gets a code from castle.dogs.red and
waits until a signed-in person approves it; then `door-pair.json` beside the key names the
castle and its owner, and from the next start the door is on without `CASTLE_DOOR_NAME`. The
Castle Host dials out one WebSocket (`src/door/uplink.rs`) that carries castle.dogs.red/<castle>/...
to the door on `127.0.0.1:8788`; nothing listens to the internet. castled exits 75 to be
started again after pairing or a setup change (systemd `Restart=always`; the desktop app
restarts it quietly).

### Castle setup (`setup.json`)

What the Castle Host may touch (`src/setup.rs`, `GET/PUT /api/v1/setup`, Owner only): with the rest of
the computer off, the host view reaches only the vault and the chosen folders (by path and by
where links lead) and lists them as its drives; USB drives off hides and refuses them; phones
and Stable off refuse `/docked` and `/clones`; remote off keeps the uplink shut. Read at start;
no file means everything as before.

## Storage folders

Storage opens on Documents, Games, Music and Pictures. More opens the existing browser.
The web app (serve its build with `--web`) and installed apps use the same calls. For
example, `GET /list?path=core:Documents` returns separate items even when names match.
Each returned id includes a source tag. Use the whole id for file operations. The Castle Host
derives the person from the session and checks grants, folder rules and links on disk.
Moves between categories keep the source and sharing status. Deletion from this
view is permanent and the app asks first.

For a Castle Host with `--places /srv/castle/drives` and `--state`, each category gathers

- `bigship/Castle/user/<id>/<category>` and `bigship/Castle/shared/<category>`
- `ssd/People/<id>/<category>` and equivalent People folders on configured personal drives
- the vault's `People/<id>/<category>` when unlocked and `Shared/<category>`

Use the stable Castle account id, independent of display names and home pins. For an
existing owner folder named differently, set `CASTLE_OWNER_FOLDER` to that single
directory name **before inviting members**. It defaults to `owner`. Reserve this name
for the owner. Never reuse another person's id for a new account while their files remain.

Uploads at the category root use the first personal drive (`storage.peopleDrive`,
normally `ssd`, then `data`), or BIGSHIP if it is the only drive, or the private vault
without drives. Select `bigship` to put new files under `Castle/user/<id>`. Drive folders
are ordinary files, outside vault encryption. Inside an existing subfolder, uploads
stay in that subfolder. Missing category directories are made on the first write.
No migration or copy is required.

BIGSHIP is sealed in the example Castle Host configuration. To enable edits there, provision
`Castle/user` and `Castle/shared` as real directories writable by the daemon and add
`open` entries for just those two absolute paths in `/etc/castle/folders.json` (or
narrower category paths). Leave the drive and all other directories sealed. The
new invitation preset gives Storage access with home and Shared write. Existing
grants stay unchanged. For a Shared-only member enable write access to their own
files in People to allow personal uploads. Members cannot turn on Master.

## Storage layout (needs `--layout`)

```text
/mount/<drive>                                             where the drives really are (--places): data, bigship
/castle/<person>/files/{Documents,Music,Pictures,Videos,Games,Projects,Devices}
/castle/<person>/{mail,backups/gmail,backups/devices}      each person's own, closed to all others
/castle/<person>/wallet/{ledger,receipts,insights,exports}
/castle/shared                                             what people share
/castle/sites                                              folder sites: public, nothing private in it
/castle/inboxes                                            where files sent in from outside land
/opt/castle/{bin,web}                                      the programs
/var/lib/castle/{config,identity,db,mail,sync,secrets,notify,clones,apps,cache}
```

`castled layout [--castle DIR] [--var DIR] [--opt DIR] [--data VAULT] [--person ID]... [--check]`
makes the folders (`src/layout.rs`). People are the ones in the vault named by `--data`
(read, never written) plus each `--person`. `--check` changes nothing and lists what is
missing. A Castle Host started with `--layout` does the same at start, and makes a person's vault
when they are added. On Linux the folders are made `0700` (people's, `secrets`, `identity`,
`mail`), `2770` (`shared`), `0755` (`sites`, `inboxes`, `/opt/castle`), `0750` (the rest of
`/var/lib/castle`) and `0711` (`/castle` itself).

- **Only makes.** Nothing that exists is moved, renamed, deleted or given other permissions.
  A file or a link where a folder belongs is reported and left alone, with everything under it.
- **The vault is where it was.** `People/<id>/`, `Shared/` and `.castle/` (the encrypted
  spaces' keys, sessions, settings) stay in `--data`, and the apps keep reading them there.
  `Layout::new_home` says where each belongs in the layout (`People/<id>/x` is
  `<name>/files/x`, `Shared/x` is `shared/x`); moving them, and reading people's Drives
  from `/castle/<name>`, is not built.
- **Private stays closed from the computer's view.** With `--layout`, Storage's This computer
  refuses every folder at the top of `/castle` but `shared`, `sites` and `inboxes` (so a
  person added a minute ago is closed too) and `/var/lib/castle/{identity,mail,secrets}`, by their paths and
  by any link that leads there, Master or not.
- **Sites are public and apart.** With `--layout`, a folder site is a folder inside
  `/castle/sites` and nowhere else (`place: "sites"`): a vault folder, a hidden name, `..` or
  a link out of the sites folder is refused when the site is saved and again on every
  request. Sites saved from the vault before stay as they were. `GET /storage/layout`
  (Master) says what is there and what is missing.

## Homes (needs `--homes`)

Each person's one place: `/home/<name>` gathers what is theirs wherever it physically lives,
as links (`src/home.rs`). Nothing is copied; the files stay on their drives.

```text
/home/sam/
  Documents/ Music/ Pictures/ Videos/ Games/ Projects/
      private -> that folder in their private Drive (People/<id>/Videos, ...)
      movies  -> /mount/bigship/Videos/Movies      a pin (POST /home/pin)
  Devices/<drive>  -> their folder on each drive; the whole drive for someone who may have Master
  Downloads        -> their Downloads on the fast drive
  Shared           -> the vault's Shared
  Spaces/<space>   -> each shared space they are in
  Public, Inboxes  -> /castle/sites and /castle/inboxes (with --layout, Master allowed only)
```

- **Only links.** Castle adds its links, repoints its own when they should lead elsewhere, and
  takes its own away when they stop being the person's (a space left, a pin removed, a Master
  grant taken back, the person removed). A file, a folder or someone else's link in a home is
  never touched; it is reported.
- **A home Castle made, or none.** `.castle-home` says whose home it is and which links are
  Castle's. A folder without it is taken only while empty, so a Linux account's own home
  (`/home/alex`) is never touched.
- **Root makes the homes.** `/home` is root's: `castled layout homes` (run as root, by
  `ExecStartPre=+` in `castle.service`) makes each missing home and gives it to the `castle`
  account. People are read from the vault the daemon would use. A person added while the Castle Host
  runs gets their home at the next start.
- **Names.** A home is called by the person's id. Admins may choose another with
  `POST /home/pin {"home": "sam"}` (lower-case; not someone else's). The Owner's id is
  `owner`, so that is how `/home/sam` comes about.
- **Pins** (admins, `POST /home/pin {"name": "Videos/movies", "path": "/mount/bigship/Videos/Movies"}`,
  no `path` to take one away; kept in `.castle/homes.json`): only somewhere the person could
  open themselves. In the vault: their own Drive, Shared, their spaces. On the drives: their own
  folder on each, or anything for someone who may have Master. Never another person's space or
  the Castle Host's own folders. A pin may not take a name Castle uses. `GET /home` lists the links.
- **A link opens nothing by itself.** The `private` links lead into an encrypted space: on the
  Castle Host's own desktop they show sealed files, and only Castle opens them, for their person.
- Every private Drive gets `Documents`, `Music`, `Pictures`, `Videos`, `Games` and `Projects`
  where they are missing, with or without `--homes`.
- **Drives in `/mount`.** Homes link the drives under `--places`. A Castle Host whose drives are mounted
  at `/mount/<drive>` sets `CASTLE_PLACES=/mount` (and `ReadWritePaths`, the arcade folder and the
  folder rules to match).

## Phoenix

The cleaner and the set-up of a fresh Windows PC (`src/phoenix.rs`). Phoenix is its own
project, the git submodule `app/phoenix/`. The Castle Host runs its PowerShell engine
(`scripts/engine/phoenix.ps1`) and hands the result on; it builds no PowerShell itself.
Which copy runs: `CASTLE_PHOENIX_DIR`, else `app/phoenix/`, else a `phoenix` checkout
beside Castle. The app list is the one the standalone Phoenix app keeps
(`%APPDATA%\Phoenix\phoenix.config.json`, or `PHOENIX_CONFIG`).

| Route | What it does |
| --- | --- |
| `GET /phoenix` | Whether Phoenix can run here: `{ available, reason, engine, isAdmin, android, canChange }`. A Castle Host on Linux answers `available: false` with the reason. |
| `GET /phoenix/clean?platform=&serial=` | Scans. Deletes nothing. Per rule: bytes, files, the biggest files, the folders looked in, programs to close first, `blocked: "needs-admin"`. `platform` is `windows` (default) or `android`. About 20 seconds on a full PC. |
| `POST /phoenix/clean` `{platform, serial, ids}` | Deletes what the named rules cover, and only those. An empty `ids` is refused. |
| `GET /phoenix/devices` | Android phones on USB. |
| `GET /phoenix/setup` | The app list, Phoenix's catalog, the account names and the hardening choices. |
| `PUT /phoenix/setup` `{apps, computerName, adminName, userName, harden}` | Saves any of them into the shared config. |
| `GET /phoenix/choco?q=` | Searches Chocolatey's public feed (Phoenix's catalog when the feed cannot be reached). |
| `POST /phoenix/script` | The set-up script for the saved list: Chocolatey, the apps, the hardening if chosen. |
| `POST /phoenix/answerfile` `{adminPassword, userPassword}` | A Windows answer file for the saved set-up, which runs that script at the first logon. The passwords go to the engine in a file it deletes as it reads, and into the answer file; the answer file is handed back and not kept. |

Looking is allowed from any device. Deleting, saving and making an answer file work only
from the computer the Castle Host runs on, like turning Clones on.

What a cleaning rule may touch is decided by Phoenix, not by the caller: the routes take
rule ids, never paths. See `app/phoenix/docs/CLEANER.md`.

## Links

Pages a person saved from the internet. The Castle Host fetches the page once and keeps what it
says, so the link can be searched and read from the Castle Host whether or not the page still
exists. As with Contacts and Comms, `person` defaults to `owner`.

| Call | Does |
|---|---|
| `GET /links?person=&q=` | A person's links, newest first, without their text. With `q`, only those holding every word of it (title, site, note, tags, description, ingredients, steps, the page's text), with the words around the match as `snippet`. |
| `GET /links/item?person=&id=` | One link with everything kept: its text, its recipe, the addresses a video's description named. |
| `GET /links/picture?person=&id=` | The link's picture, copied to the Castle Host when it was saved. |
| `POST /links/add` `{person, url, note}` | Saves an address. `url` may be the words a phone's Share sends, with the address in them. The page is read before the call answers. The same address twice is one link. |
| `POST /links/refresh` `{person, id}` | Reads the page again. If it has gone, the saved copy stays and the reason is added. |
| `POST /links/update` `{person, id, title, note, tags}` | Changes what the person wrote on it. Any of the three. |
| `POST /links/delete` `{person, id}` | Deletes the link and its picture. |

**What is read.** The title, publisher, author, description and picture a page declares
(Open Graph and the ordinary `<meta>` tags), its text without menus, scripts and forms, and
its recipe when it carries one as schema.org `Recipe` data (what recipe sites publish for
search engines): servings, times, ingredients and steps. A YouTube address is kept with its
full description; up to four addresses in that description are fetched once, and the first
that holds a recipe gives the video its recipe, marked with where it came from.

**On disk.** `<vault>/.castle/links/<person>/<id>.json`, one file per link holding all of
the above, and `<id>.jpg` (or `.png`, `.webp`, `.gif`) beside it. No index and no database:
search reads the files into memory once per start.

**Limits.** A page is fetched as `Castle/<version>`, with no cookies and no script run. A
site that refuses that (some answer 403 to anything that is not a browser) is not worked
around: the link is saved with the reason. Pages built entirely by script have little text
to keep. Pages over 4 MB and pictures over 5 MB are not kept.

**It does not read the home network.** Every name is looked up before it is fetched, and an
address on this computer, a private network, a Tailscale range or a link-local range is
refused, at the first address and at every redirect. The connection goes to the addresses
that were checked.

## A cloud bucket

Storage can show one bucket beside the vault: storage rented from a provider that speaks
the S3 API (Cloudflare R2, Backblaze B2, MinIO, Amazon S3). The Castle Host is given the bucket's
address and a pair of keys once, in Storage > Bucket, and keeps them in
`<vault>/.castle/bucket.json`. From then on the Castle Host makes every call to the provider
(`src/bucket.rs`); the app talks only to the Castle Host, and no call returns the secret.

An item's id is its whole name in the bucket. A folder's id ends with a slash
(`music/2026/`), and the top of the bucket is `""`.

| Call | Does |
|---|---|
| `GET /bucket` | `{connected, endpoint, bucket, publicUrl, keyId, quota}`. `keyId` is the last four characters of the key id. |
| `POST /bucket/connect` `{endpoint, bucket, accessKeyId, secretAccessKey, region, publicUrl, quotaGb}` | Tries the keys with one listing and keeps them only if the provider accepts them. `endpoint` must be `https://` with nothing after the name (plain `http://` only for a provider on this computer). `region` defaults to `auto`. `publicUrl` is where the bucket's files are public, if they are; `quotaGb` is how much it may hold, for the meter. |
| `POST /bucket/disconnect` | Forgets the keys. Nothing in the bucket changes. |
| `GET /bucket/usage` | `{used, objects, quota, complete}`, added up from a full listing and remembered for ten minutes, or until the Castle Host next changes the bucket. |
| `GET /bucket/list?path=` | What is directly in a folder. Each item: `{id, name, kind, parentId, mime, size, modified, url}`; `url` is the file's public address when the bucket has one. |
| `GET /bucket/stat?path=` | One item. |
| `GET /bucket/file?path=` | A file's bytes, passed through from the provider. Honours `Range`. |
| `PUT /bucket/upload?parent=&name=` | Upload; the request body is the file, passed on as it arrives. Needs `Content-Length`. A taken name becomes `name (2)`. |
| `POST /bucket/mkdir` `{parent, name}` | New folder: an empty object whose name ends in a slash, so it shows while empty. |
| `POST /bucket/rename` `{path, name}` | Rename. `409` if the name is taken. |
| `POST /bucket/move` `{path, target}` | Move into another folder. |
| `POST /bucket/delete` `{path}` | Delete a file, or a folder and everything in it. |
| `PUT /bucket/write?path=` | Replaces a small text file (up to 1 MB), or makes it. The one call that overwrites: it is for a file the app edits in place, such as a catalog. |

- **A bucket cannot rename.** A rename or move copies each file to its new name and removes
  the old ones only once every copy is there. A folder holding more than 1,000 files is
  refused, to be done in smaller pieces.
- **There is no trash.** A delete is for good, and the app always asks first.
- **Anyone with the Castle Host token can use the bucket**, like everything else on the Castle Host. The
  keys are as safe as the vault's private folder.

### A catalog in the bucket

A website can read which songs it has from one small file in the bucket instead of from
its own code, so a new song goes live by uploading it. Castle shows a Catalog button in
Storage > Bucket when the bucket holds `music/catalog.json` with `"kind": "dogs-music"`
(`app/src/lib/catalog.js` has the format). Adding a song there uploads its files into the
folders the catalog names and saves the catalog with `PUT /bucket/write`. The bucket needs
a public address for this, since the catalog lists each file by its link.

## Storage places (needs `--places` and `--state`)

| Call | Does |
|---|---|
| `GET /storage/places` | `{current, canChoose, missing, places: [{id, name, path, free, total, current, hasVault}]}`. The first place is the vault the Castle Host was started with (`id` `""`); the rest are the folders under `--places`, each holding its vault in a folder named `Castle`. `missing` names a chosen place that was not there at start. |
| `POST /storage/place` `{id}` | Makes that place the vault. A new vault gets a copy of the token and the settings, so devices stay connected. The choice is written to `<state>/vault`, and the Castle Host stops so that what runs it starts it again there. |

Files are not moved. The vault that was in use stays where it is, whole, and choosing its
place again opens it. A place can only be named by a folder directly under `--places`, so
this cannot point the Castle Host at any other folder. It stops the Castle Host on purpose: use it only
where something restarts the Castle Host (the Docker image does). When the chosen drive is not
there at start, the Castle Host says so and opens the vault it was started with, rather than
making an empty vault where the drive should have been.

## Clones (needs `--clonewars`)

One-click automations that run in Clonewars VMs. The daemon runs only
`start.ps1 -Profile <name>` for automations compiled into it (today: `penguin`), so this
is not a way to run arbitrary commands. It works only while the daemon listens on this
machine alone.

| Call | Does |
|---|---|
| `GET /clones` | Each automation: state (`stopped`, `launching`, `running`, `failed`), saved account name, whether a password is saved, and the tail of the launch log. The password is never sent back. |
| `POST /clones/enable` | Turns Clones on in a running Castle Host. Takes no folder: the Castle Host looks for `clonewars` in `CASTLE_CLONEWARS_DIR`, then beside or above its own program and working folder. Loopback only. |
| `GET /clones/host` | What this Castle Host has for running machines: `{on, loopback, folder, os, docker, qemu, pwsh}` (`folder`: a clonewars folder is near, so it can be turned on). Answers with or without `--clonewars`; the app picks where machines run from it (`app/src/lib/clones-modes.js`). |
| `GET /clones/screen?path=<id>` | One PNG of a running machine's screen: QMP `screendump` for a VM (QEMU 7.1 or newer), `castle-screen` in a container, `screencap` for an emulator. It only looks; nothing is sent into the machine. Its size is kept for `/clones/input`. |
| `POST /clones/input` `{key, action, ...}` | A tap, `mouseDown` (desktop left button at x,y) and `mouseUp` (release, automatic after 30 seconds), `longPress` (the right button on a desktop), `swipe`, `scroll` (`dy` wheel steps), `key` or `text` on a running machine, in the pixels of its last picture. A Linux container gets it through `xdotool`, a VM through QMP `input-send-event` / `send-key`, an Android machine through `adb shell input`. Works from any device the Castle Host lets in; what is typed is never recorded. |
| `POST /clones/login` `{id, username, password}` | Saves the login to the project's `.env`. An empty password keeps the saved one. |
| `POST /clones/start` `{id}` | Launches the VM. If the project is not checked out next to Castle, it is cloned first from the address in `CASTLE_PENGUIN_REPO`. Refused while one is running. |
| `POST /clones/stop` `{id}` | Sends the VM a power-button shutdown over its QMP port. |
| `POST /clones/automation/save` `{..., script, schedule}` | `script` is a Castle script (`app/clonewars/automation/README.md`); it is compiled on save and refused with its first problem and line. `schedule` is `HH:MM`: the first bot starts every day at that time on the Castle Host's clock. |
| `POST /clones/script/check` `{script}` | Compiles a script without running it: `{ok, problems: [{line, message}], python, web, datasets, tracked, fields}`. |
| `GET /clones/results?path=<id>` | An automation's runs (status, the line it is on or failed at, its pictures), the rows each dataset holds after its newest post, its tracked values over 180 days, the newest run's log, and the update in words. |
| `GET /clones/results/shot?path=<run>/<n>` | One picture a run took, as PNG. |
| `GET /clones/results/page?path=<run>/<n>` | One page a run kept (`save page as`, `open each ... and save`), sent as a file (`Content-Disposition: attachment`, sandboxed): it is another site's HTML, never shown as a page of the Castle Host. |
| `POST /clones/results/clear` | `{ id }`: clears what an automation's runs found (runs, rows, values, logs, pictures, kept pages) and keeps the automation and the day it last ran on its schedule. Only from the Castle Host's own computer (loopback), not while a bot runs; written to the access log. |
| `POST /clones/report` | **No Castle Host token.** A script reporting from inside its machine, with `Authorization: Run <secret>`: the secret Castle wrote into that run's `castle-run.json`, kept only as a hash. It opens that one run's results until the run ends, and nothing else. The machine reaches the Castle Host as `host.docker.internal` (container) or `10.0.2.2` (QEMU), so this one route skips the check that the request names this computer. |

A script run's results are in `<vault>/.castle/clones/results.db` (SQLite: runs, rows,
tracked values, log lines, the daily schedule) and its pictures in `shots/` and its kept pages in `pages/` beside it. A run that waits for a
person writes `stable.waiting` in the global log, which rings the owner's phone.

On a Linux Castle Host with a Docker engine, a container cannot reach the Castle Host's `127.0.0.1`. Set
`CASTLE_REPORT_BIND` to Docker's bridge address and the Castle Host's port (`172.17.0.1:8787`): castled
then also listens there, for `POST /api/v1/clones/report` only, retrying until the bridge is up.

"Running" means a QEMU process is using that automation's disk in this clonewars folder,
whoever started it.

## Arcade (needs `--arcade`)

A read-only view of a games folder laid out like this:

```text
<arcade>/Consoles/RetroArch-Win64/   retroarch.exe, cores/, playlists/*.lpl, thumbnails/
<arcade>/Consoles/PCSX2/             pcsx2-qt.exe
<arcade>/Consoles/PPSSPP/            PPSSPPWindows64.exe
<arcade>/Roms/<maker>/<system>/      the games
```

RetroArch's playlists are the library and its thumbnails folder is the Castle Host art, read
where they are. PlayStation 2 and PSP have no playlist, so their `Roms` folders are
listed directly and open in PCSX2 and PPSSPP. Nothing is written to the folder. The
emulators may also be in `Apps/` (`Apps/RetroArch`, `Apps/PCSX2`, `Apps/PPSSPP`).

| Call | Does |
|---|---|
| `GET /arcade` | Systems found, with game counts, art counts and sizes. |
| `GET /arcade/games?system=` | The games of one system. |
| `GET /arcade/art?system=&game=&kind=` | A game's `boxart` or `snap` PNG. |
| `POST /arcade/enable` | Turns Arcade on in a running Castle Host. Takes no folder: the Castle Host looks in `CASTLE_ARCADE_DIR`, then for `Games` at the top of each drive or mounted disk. Loopback only. |
| `POST /arcade/play` `{system, game}` | Opens the game in its emulator on this machine. Loopback only. |

### Save data

| Call | Does |
|---|---|
| `GET /arcade/saves` | Every save file on the games drive, newest first: its core, kind (`battery` for the game's own save, `state` for a save state), the game it belongs to, and how many versions are recorded. |
| `POST /arcade/saves/record` | Records every save that changed since it was last recorded. Reads the drive; writes only to the vault. |
| `GET /arcade/saves/history?path=<save id>` | Every recorded version of one save, newest first. |
| `POST /arcade/saves/restore` `{id, hash}` | Puts a recorded version back in place of the save file. Loopback only. |

Saves are read from RetroArch's `saves/<core>/` and `states/<core>/` folders and from
`Saves/RetroArch/` on the drive. A save belongs to a game when its name, without the
extension, is the game file's name. GameCube memory-card files are named by game code, so
they are matched by the code read from each GameCube game file. Versions live in `<vault>/.castle/saves`: each
distinct file once under `objects/<sha256>`, and `journal.jsonl` listing every version in
order. Restoring, and a save sent back from another computer (below), are the only calls that
write to the games drive. Each replaces that one save file, and records the file as it was
first, so it can be undone. Recording is not automatic yet: it happens when the Saves view is
opened or Record now is pressed, and for a game's saves when it is played on another computer.

### Play on this computer

The desktop app on a Windows computer fetches a game, its emulator and its newest saves, plays
it there, and sends the saves back (`src/arcade_here.rs`; the app's half is
`app/src-tauri/src/arcade_here.rs` and `app/src/lib/arcade-here.js`). For an admin, as the rest
of the Arcade. The castle names what is needed and never a program to run.

| Call | Does |
|---|---|
| `GET /arcade/here` | This castle's id, and the systems that can be played elsewhere, with which emulator. |
| `GET /arcade/here/plan?system=&game=&disc=` | What one game needs: its sets of files (emulator, core, BIOS, game), each with a stamp and size, and the game's newest saves by SHA-256. |
| `GET /arcade/here/files?set=&stamp=` | A set's files in the order its bytes come. 412 when they changed since the plan. |
| `GET /arcade/here/piece?set=&stamp=&at=&size=` | Up to 16 MB of a set from `at`, with its SHA-256 in `x-castle-sha256`. |
| `GET /arcade/here/save?hash=` | One version of a save. |
| `PUT /arcade/here/save?emulator=&place=&hash=&base=&replace=` | Takes a save back. `base` is the version it was played from: when the castle's save changed meanwhile, the sent one is kept as a version only (`aside`) unless `replace=true`. |

### Play on the castle

A Linux castle runs the game itself and the app shows it
(`src/arcade_stream.rs`; setting it up: notes/arcade-on-the-castle.md). For an admin. The game
belongs to the device that started it.

| Call | Does |
|---|---|
| `GET /arcade/stream` | Why nothing can be played here (`reason`, empty when something can), what each console still needs, and what is being played. |
| `POST /arcade/stream/start` `{system, game, disc, away}` | Starts a game. 409 with words when it cannot, or another is being played. |
| `GET /arcade/stream/out?id=` | The picture, the sound and what happens, as one long answer (`src/arcade_stream/wire.rs`). |
| `POST /arcade/stream/in?id=` | What the player holds: pad states of a fixed size. Not recorded. |
| `POST /arcade/stream/do` `{id, act}` | `save`, `load`, `pause` or `resume`. |
| `POST /arcade/stream/stop` | Ends the game. For its player on any device, or an admin. |

## Network

What the Castle Host can see of its own connection. It is not the router yet, so this is the
traffic of the machine it runs on, not of every device in the house.

| Call | Does |
|---|---|
| `GET /network` | Byte counters for each network adapter, plus this machine's address, gateway and DNS servers. The app turns two readings into a rate. |
| `POST /network/speedtest` | Times a 50 MB download and a 10 MB upload against Cloudflare's speed-test service, and a response time. Takes 10 to 30 seconds. |
| `GET /network/provider` | Asks ipinfo.io who the internet provider is. That service sees the public address. |
| `GET /network/tests?limit=` | The network tests every client took, of all three kinds (`client`: a client to the host; `internet`: only the network a client is on; `host`: the host to the internet), newest first (`netlog.rs`): `{ tests: [{ savedAt, person, path, test }] }`. 200 unless asked for fewer or more, 5000 at most. |
| `POST /network/tests` | Keeps one test a client sent (a JSON object of at most 32 KB, the app's `lib/network-test.js`). The host adds its own time, who sent it and, for a client on Tailscale, whether it came direct or through a relay. |

The speed test and the provider lookup here reach the internet, and they run only when
asked for. (So do saving a link, and looking up a game, film or album.)

## Settings and Castle Host facts

| Call | Does |
|---|---|
| `GET /settings` | The settings the app has saved on the Castle Host. |
| `PUT /settings` `{name: value, ...}` | Merges settings in. Names are dotted (`storage.trashDays`); values are a switch, a number or short text. |
| `GET /system` | Vital signs of the machine the Castle Host runs on: processor use since the last call, memory, the vault disk's free and total space, uptime, host name and OS. |
| `GET /box` | Version, listen address, whether Clones and Arcade are on, and whether Tailscale or WireGuard is installed (with Tailscale's state). |
| `POST /box/stop` | Stops the Castle Host and everything it started: Clones' machines (VMs get 20 s to shut down, then are switched off), containers and emulators, then DOGS AI and its ComfyUI. Only a Castle Host that listens on this computer alone. The desktop app sends it when it closes; Ctrl+C does the same. |

The Castle Host stores settings; it does not act on them yet. The games folder and the
Clonewars folder are deliberately not settings: they are chosen when the Castle Host starts, or found by the Castle Host itself when a section is turned on later, so a
web page cannot point the Castle Host at a new folder of programs to run.

Reading Tailscale's state uses `tailscale status --json`, whose layout Tailscale does not
document as stable. It has not been tried against an installed Tailscale.

## Security

| Call | Does |
|---|---|
| `GET /security` | The posture checks, the state of the activity record, refused calls in the last 24 hours, and when the token was made. |
| `GET /security/log?limit=N` | The newest entries of the activity record, newest first. |
| `POST /security/verify` | Re-reads the whole record and checks every entry follows from the one before. |
| `POST /security/token/rotate` | Replaces the Castle Host token and returns the new one. Every device holding the old one is refused from then on. |
| `GET /security/audits` | The audits this Castle Host can run, and whether it can run them at all. |
| `POST /security/audits/run` `{id}` | Runs one audit and returns its table. |

**The activity record.** Every call that changes something is written to
`.castle/security/activity.log` after it finishes: what it was, its status, and the file
or item it named. Bodies are never stored whole, so a saved login's password does not land
there. Each entry carries the SHA-256 of the entry before it, so an edited or removed
entry breaks the chain from that point and `verify` says where. Limits: someone with
access to the disk can rewrite the whole file or cut entries off the end, and nothing
notices until the newest hash is also held somewhere else. That is not built. The file
grows without limit. Reads are not recorded. Calls with a wrong token are counted every
time and written at most once a minute.

**The checks** say what the Castle Host can tell about itself: whether it listens beyond this
machine, whether a Tailscale link is up, whether the record is intact, refused calls,
the token file's permissions (Unix only), and whether the vault's disk is encrypted
(BitLocker on Windows, a `crypt` layer under the mount on Linux). Three more are listed
as not built: accounts, Castle's own file encryption, and a copy of the record elsewhere.

**Audits** are the bash scripts in [`audits/`](audits), compiled
into the binary and fed to `bash` on standard input, so there is no script on disk to
swap. They only read. They need a Linux Castle Host; elsewhere the list is returned with
`available: false`. Without root some columns are blank (process names behind open
ports, other accounts' crontabs). `bash castled/audits/test.sh` runs them all and checks
the shape of their output.

## Machines

What was installed, updated, removed or set to run on the Castle Host itself and on every computer
that reports to it, and when, where, how, by whom and (as far as the machine recorded it)
why. Shown in Security > Machines. See [`src/watch.rs`](src/watch.rs).

| Call | Does |
|---|---|
| `GET /watch` | The machines, a month of changes per day, whether a look is running. |
| `GET /watch/events?machine=&kind=&q=&from=&to=&flagged=&routine=&before=&limit=` | Events across machines, newest first; `next` pages on. `kind` takes several, comma-separated. Routine events are left out unless `routine=true`. |
| `GET /watch/export?…&format=csv\|jsonl` | The newest 1000 matching events as a file. |
| `POST /watch/check` | The Castle Host looks at itself now. |
| `POST /watch/verify` `{id}` | Re-reads a machine's events and checks their chain. |
| `POST /watch/machine/add` `{name}` | A computer to watch; answers its key, once. |
| `POST /watch/machine/rekey` `{id}`, `POST /watch/machine/remove` `{id}` | A new key (the old one stops at once); stop watching and delete what was kept. |
| `POST /watch/report` | A watched computer's look, as text, with `Authorization: Machine <key>`. No Castle Host token; the key can do nothing else. At most one a minute. |

**A look** is [`watch/windows.ps1`](watch/windows.ps1) (Windows PowerShell, no window) or
[`watch/linux.sh`](watch/linux.sh) (bash), compiled in and fed on standard input. They only
read: Windows Installer, Windows Update, app packages, new services, restarts and crashes,
Defender and Google's updater log on Windows; pacman's and dpkg's logs and sudo on Linux.
Then the lists (programs, apps, services, scheduled tasks, startup entries; on Linux
services, timers, unit files, crontabs, accounts, sudo rules, SSH keys) are compared with
the last look, and what changed is written with "between the last look and this one" as its
time. The Castle Host looks at itself a minute after it starts and every 15 minutes. Another
computer runs `castled watch-report --box <address> [--since <ms>]` with its key in
`CASTLE_WATCH_KEY`; the desktop app does this every 15 minutes while it is open, once set up
from the Machines screen. Events are kept per machine in
`.castle/watch/events/<id>.jsonl`, chained by SHA-256 like the activity record, the newest
20,000 per machine. Not seen: Windows sign-ins and process starts (the Security log needs an
administrator), and anything that logs nothing and shows in no list. Phones are not watched.

## Tests

```powershell
cargo test
```

Working in several git worktrees at once: give each its own build folder (the default
`castled/target` inside each worktree, or its own `CARGO_TARGET_DIR`). One folder shared
between worktrees lets cargo treat them as the same build and run another worktree's test
binary, which reports the wrong tests passing. The same goes for `app/src-tauri`.

### YouTube downloads

Open **Downloads → Services**, paste a single public YouTube link and choose MP3 or MP4.
Keep the page open for automatic delivery. If you leave, the host keeps working and the
finished file is available in **My Drive → Downloads**. Use **Downloads → On the Castle Host**
to stop a running job.

Native hosts need a current yt-dlp with its YouTube JavaScript components, Node.js 22
or newer, FFmpeg and ffprobe on the Castle service account's PATH. The Docker image
includes these tools. The host needs outbound access to YouTube and a configured storage
root. The service uses no browser cookies. Playlists and live streams are excluded.
Jobs time out after 30 minutes and yt-dlp limits each source download to 2 GB.

Run the optional network test with `cargo test youtube:: -- --include-ignored` from
`castled`. It downloads a short public video in both formats into a temporary test drive
and reads the resulting files through Castle's download links.
