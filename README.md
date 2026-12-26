# Castle 🏰

A way to make data yours again


[ THE OUTSIDE WORLD ]
                                                │
         ┌──────────────────────────────────────┼──────────────────────────────────────┐
         ▼                                      ▼                                      ▼
   ( Web Browser )                       ( Native Client App )                  ( Off-Grid Radio )
   [ Desktop/Laptop ]                    [ Android / iOS / Desktop ]            [ Portable LoRa Node ]
         │                                      │                                      │
         │ (Public HTTPS)                       │ (Encrypted WireGuard/Tailscale)      │ (915MHz Radio Waves)
         ▼                                      ▼                                      ▼
   [ CASTLE PORTAL ]                    [ CASTLE DRAWBRIDGE ]                  [ DISTRIBUTED NODES ]
   (Cloudflare Tunnel / Reverse Proxy)  (VPN Gateway Ingress)                  (Remote P2P Mesh)
         │                                      │                                      │
         └──────────────────────┬───────────────┘                                      │
                                │                                                      │
                                ▼                                                      ▼
                  [ CASTLE GATEHOUSE (Router) ] ◄──────────────────────────────[ BASE STATION NODE ]
                  (Edge Hardware / Packet Management)                           (USB Serial / API Bridge)
                                │
                                ▼
                  ===========================================
                  [               THE ARMOURY               ]
                  [     (Perimeter Firewall & Security)     ]
                  ===========================================
                                │
                                ├──► [ PI-HOLE DNS ] ──► (Drops Ads, Tracker Logs, & Malicious Domains)
                                ├──► [ REVERSE PROXY ] ──► (SSL Termination & Fine-Grained Port Mapping)
                                └──► [ BLOCKCHAIN IMMUTABLE LEDGER ] ──► (Cryptographic Access Signing)
                                │
                                ▼
                    =========================
                    [ THE INNER COURTYARD ]
                    [  (Core Network Grid)  ]
                    =========================
                                │
         ┌──────────────────────┼──────────────────────┐
         ▼                      ▼                      ▼
  [ THE COMPUTE CORE ]   [ THE DATA VAULT ]     [ THE STABLES ]
  (The Armory Room)      (The Keep / Storage)   (Compute Node Parking)
  ┌──────────────────┐   ┌──────────────────┐   ┌──────────────────────┐
  │ • Distributed    │   │ • Samba Shares   │   │ • Repurposed Towers  │
  │   GPU Hardware   │   │ • Nextcloud /    │   │ • Android Mobile Labs│
  │ • Local LLMs     │   │   Owncloud Core  │   │ • Isolated Sanboxes  │
  │ • Autonomous AI  │   │ • Sync Daemons   │   │ • 24/7 Scraping &    │
  │   Agent Engines  │   │   (Photos/Cams)  │   │   Compilation Hubs   │
  └──────────────────┘   └──────────────────┘   └──────────────────────┘
                                ▲
                                │
                  ===============================
                  [ IDENTITY & ACCESS CONTROL ]
                  [ (User Profiles & Identity)  ]
                  ===============================
                                │
         ┌──────────────────────┴──────────────────────┐
         ▼                                             ▼
  [ ADMIN PROFILE ]                             [ USER PROFILES ]
  (Full Root Access to Nodes)                  (Restricted Read/Write Context)
  • Storage Array Shell Administration          • Access to Personal Storage Buckets
  • Firewall Ruleset Modification               • Basic Compute Allocation Access
  • Global Ledger Overwatch                      • No Root System File Permissions
---

## Terms

Castle has two sides. These two names mean the same thing in every document:

- **Castle Host**: the computer that keeps the data and runs `castled`. One per castle, usually
  at home.
- **Castle Client App**: the Castle app on a device that reaches a Castle Host: a phone, a
  laptop, a browser. Many per castle.

A Castle Client App reaches its Castle Host across the home network, through Tailscale, or
through castle.dogs.red. Network > Network test measures each line by name: **Client → Host**
(this Castle Client App's connection to the Castle Host, all the way home), **Client →
Internet** (only the network the Castle Client App is on) and **Host → Internet** (the Castle
Host's own line).

The code and the app's own screens have not been renamed yet. There the Castle Host is still
"the box" (`box.js`, `os/tools/castle/box`, Settings > Box, the `box-N` releases), and the
Castle Client App is "the app".

## Finding the running Castle Host

For this workstation's verified machine addresses and SSH procedure, read
`.castle-local/connection.md` (private, git-ignored). Check that inventory before asking
where the Castle Host is. The deployment service and firewall model are documented in
`os/tools/castle/box/README.md`. A failed LAN web scan does not establish that a Castle Host is offline:
a tunnel-only Castle Host can answer SSH and Tailscale while refusing the local web port.

## Layout

Five folders at the top. The Castle Host daemon is its own program, a server the app talks to, so it has its own
folder; everything that is part of the app lives in `app/`.

| Folder | What it is |
|---|---|
| `app/` | **The Castle Client App**: the interface (Svelte, `app/src`), its desktop and phone shell (Tauri, `app/src-tauri`), and everything the app runs on. |
| `app/ai/` | DOGS AI, which the AI section shows. It is its own project and standalone app, [YEAHDOGS/dogs-ai](https://github.com/YEAHDOGS/dogs-ai), imported here as a git submodule: clone with `--recurse-submodules`, or `start.sh` fetches it. Castle and the standalone app share one engine and one data folder, so models, history and chats are the same in both. |
| `app/phoenix/` | Phoenix, which the Phoenix section shows: a cleaner that frees disk space on this PC or on an Android phone on USB, and the set-up of a fresh Windows PC (a searchable Chocolatey app list, a set-up script, a Windows answer file). It is its own project and standalone app, [YEAHDOGS/phoenix](https://github.com/YEAHDOGS/phoenix), imported here as a git submodule. Its engine is Windows PowerShell, so a Castle Host on Linux has no Phoenix. Both share one app list. |
| `app/clonewars/` | The Clones engine: QEMU virtual machines, Docker containers and the Android emulator, with the automations that drive them. |
| `app/gatehouse/` | Firmware for the Presence radar nodes (ESP32 + LD2450). |
| `app/data/` | Everything live or generated, never committed: Clones' disks, ISOs and Android SDK (`app/data/clonewars`), and the vault a plain `cargo run` of the daemon uses (`app/data/castle`). |
| `Dockerfile`, `compose.yml` | The Castle Host in Docker: the daemon serving the app, with the vault on whatever drive `.env` names (`docker-box.env.example`). See `castled/README.md`. |
| `castled/` | **The Castle Host daemon** (Rust), the server every Castle Client App talks to. Storage (the vault, the rest of the computer, and a cloud bucket), Arcade, Theater, Comms, Contacts, Links, Clones, Phoenix, Security and Presence all answer from here. The audit scripts behind Security > Audits are in `castled/audits` and built in; the desktop app carries the daemon inside. |
| `os/` | Castle OS: the Arch-based install image and its tools. |
| `landing/` | castle.dogs.red, the landing page. |
| `scripts/` | Repo scripts, such as building the website, and `demo-media.mjs`, which builds the demo's images (all public domain or freely licensed) into `media/`, never committed: its contents are hosted at data.wearedogs.net/castle, with their credits in `CREDITS.md` there. |

`start.sh` (or `start.cmd` on Windows) runs the whole thing for development: the daemon, the app and DOGS AI, rebuilding each as you edit it.

## The website and its demo

castle.dogs.red is the landing page (`landing/`) with a read-only demo of the whole app at
`/demo/`: every section with sample data, and every button that would run or change something
says so instead. It is the app built with `npm run build:showcase` (see
`app/src/lib/showcase.js`).

The site is the Cloudflare Pages project `castle`, connected to this repo: **every push to
`master` builds and publishes it**, and other branches get preview addresses. The build is
`node scripts/build-site.mjs`, which puts the landing page and the demo together in `site-dist/`.
Run it yourself to see the site before you push.
