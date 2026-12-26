# Castle on a plain Linux Castle Host

What runs on a machine that is a Castle Host without being Castle OS: an existing Arch-family
install (first used on EndeavourOS) with the daemon as a service, a firewall that lets
almost nothing out, and a daily update window that undoes itself when it breaks something.

| File | Goes to | Does |
|---|---|---|
| `castle.service` | `/etc/systemd/system/` | Runs `castled` as the `castle` account on `127.0.0.1:8787`, able to write only `/var/lib/castle` and `/srv/castle/drives`. |
| `castle-egress.nft`, `castle-egress.service` | `/etc/castle/`, `/etc/systemd/system/` | Refuses every outgoing connection except those of the `castle` and `money24` accounts, Tailscale, name lookups and the clock. |
| `castle-egress-tunnel`, `tailscaled-castle-egress.conf` | `/opt/castle/bin/`, `/etc/systemd/system/tailscaled.service.d/castle-egress.conf` | Lets the Tailscale service itself connect out (sign-in, relays, its HTTPS certificate). Rewritten each time tailscaled starts, because the rule names the service's control group. |
| `castle-stable.conf`, `docker-castle-egress.conf` | `/etc/systemd/system/castle.service.d/stable.conf`, `/etc/systemd/system/docker.service.d/castle-egress.conf` | The Automation Stable: Docker (`pacman -S docker docker-buildx`: the image builds use BuildKit), PowerShell 7 at `/usr/bin/pwsh` (Microsoft's release tarball, checked against its published SHA-256), the repo's `app/clonewars` copied read-only to `/opt/castle/clonewars`, data in `/var/lib/castle/clonewars-data`. The `castle` account joins the `docker` group (root-equivalent: the owner's choice, 2026-12-13). Docker's engine may fetch images (`docker_out`, filled by `castle-egress-tunnel docker`); the machines' own traffic is forwarded and not this table's. Run reports come in on Docker's bridge (`CASTLE_REPORT_BIND=172.17.0.1:8787`), that one route only. |
| `castle-phoenix.conf` | `/etc/systemd/system/castle.service.d/phoenix.conf` | Phoenix: the repo's `app/phoenix` submodule copied read-only to `/opt/castle/phoenix` (`git -C app/phoenix archive HEAD`), run on demand through its Linux engine (`python3`, standard library) and the system `adb`. Cleans phones on USB and makes the set-up script for a fresh Windows PC; cleaning "this PC" and the answer file stay on Windows. The saved app list is `/var/lib/castle/state/phoenix/phoenix.config.json`. |
| `castle-phones.service`, `castle-phones` | `/etc/systemd/system/`, `/opt/castle/bin/` | Everything for Android phones docked by USB, as one service. The script runs two programs and restarts both when either stops: the Castle Host's one adb server (root, because it opens USB devices; told not to look for phones over the network), which Castle reads docked phones through (Automation Stable, Docked phones) and which only root, `castle` and `castle-tether` may reach; and gnirehtet (`/opt/castle/tether/gnirehtet` and `gnirehtet.apk`, from the project's release, checked against its published SHA-256), which gives each docked phone the Castle Host's internet through its cable, so the phone needs no Wi-Fi. gnirehtet runs as the `castle-tether` account with no powers; what a docked phone may reach is what the outgoing rules allow that account. The phone asks once to allow the connection. Tested without a phone by `tests/test-castle-phones.sh`. |
| `castle-audit.rules` | `/etc/audit/rules.d/castle.rules` | The kernel records every change to Castle's drives (BIGSHIP, the data drive, the SSD, the spare disk) and to Castle's setup (folder types, fstab, udev rules, units, `/opt/castle`, the audit setup, drive mounts), whoever makes it, root included; and everything a signed-in person does on the Castle Host: every program they run with its command line, every file they write. `auditd.conf`: `log_group = castle`, `num_logs = 20`. castled reads them into Security > Global log and alerts the apps when anything but Castle changes its drives. |
| `70-castle-fastboot.rules` | `/etc/udev/rules.d/` | Lets the `castle` account open a docked phone in bootloader mode (any phone with a fastboot interface), for the unlock check in Deployments. adb needs no rule: its server runs as root. |
| `castle-checksums` | `/opt/castle/bin/` | Lists every file in a folder with its SHA-256, resumes after a stop, and tells added, removed, moved and changed files apart between two lists. Read-only; lists are kept off the drive they describe. |
| `castle-update`, `castle-update.service`, `castle-update.timer`, `castle-update-install` | `/opt/castle/bin/`, `/etc/systemd/system/`, run once as root | The 06:20 update window: system packages, Castle, Money24's signed release. Castle is the newest build the owner promoted on GitHub (a full release, not a pre-release), fetched by the window and installed only when the `castled` already on the Castle Host says its `SHA256SUMS` is signed by Castle releases for that very release; or a build dropped by hand into `incoming`. Castle setup's "Updates" off stops the fetch. Rolls back when sshd, Castle or Money24 stops answering. With no internet it downloads nothing and records the window as `offline`. `sudo bash castle-update-install` puts the script and every update unit in place and switches them on; run it again after changing any of them. |
| `castle-update-now.path`, `castle-update-now.service` | `/etc/systemd/system/` | Settings > Box > Update now. An admin asks in Castle; `castled` leaves the empty file `/var/lib/castle/state/update-now`, the path unit sees it and runs `castle-update --castle` as root: only Castle, fetched and checked as in the window, no packages and no restart of the Castle Host. The build goes in by renames alone, and counts as working only when the process systemd runs is the new file, answers, and serves its web app. If it does not within two minutes the old one is put back; when the old one then answers, that build is written to `/var/lib/castle-update/castle-refused`, never to be fetched again. A build left unproven by a restart of the Castle Host is proven at boot (`castle-update-verify.service`). The file says nothing, so neither the app nor `castled` chooses what is installed. Tested by `tests/test-castle-update.sh`. |
| `castle-net.service`, `castle-tunnel` | `/etc/systemd/system/`, `/opt/castle/bin/` | castle-net (tunnel/, GPL-3): the owner's own Mullvad account for downloads that ask for it (Links and Downloads). Quantum-resistant WireGuard on a network stack of its own, run as the `castle` account: no root, no adapter, nothing else on the box goes through it. Castle signs in to it, connects and moves it through `/run/castle-net/control.sock`, and downloads through `/run/castle-net/fetch.sock`. With nobody signed in it does nothing. |
| `castle-torrent.service`, `castle-torrent-install`, `torrent-desktop/` | `/etc/systemd/system/`, `/etc/castle/torrent-desktop/`, run once as root | Torrents, sealed into castle-net's Mullvad tunnel. qBittorrent, with its window on a desktop with no monitor (labwc drawing to memory, wayvnc on `/run/castle-torrent-screen/vnc.sock` for castled: the apps' Links and Downloads > Torrents > qBittorrent window), runs as the `castle-torrent` account with no network but loopback (`IPAddressDeny=any`), writes only `/srv/castle/drives/data/Open/Torrents` and can run nothing there; `castle-egress.nft` rejects that account outright, name lookups included. Its one way out is castle-net's SOCKS5 door on `127.0.0.1:9050` (`-socks`, tunnel/socks.go): a password in `/etc/castle/torrent/socks.key`, every connection and name lookup through the Mullvad stack, refused while the tunnel is down. Defaults (the owner's, changed later in Castle's Torrents settings, castled/src/torrents.rs): upload 100 KiB/s, download unlimited, 10,000 connections in all and per torrent, sharing stops at ratio 0.10, no UPnP or local discovery, anonymous mode. Castle checks every torrent's trackers and web seeds (the tracker guard) and puts back the settings that keep it sealed. Web UI on `127.0.0.1:8090`, user `castle`, password in `/etc/castle/torrent/webui.key`. |
| `castle-wired.conf` | `/etc/NetworkManager/conf.d/` | The wired network asks for an address until it gets one, instead of NetworkManager's 45 seconds. The profile itself is also set to retry forever (see the file). |
| `castle-link-watch`, `castle-link-watch.service`, `castle-link-watch.timer` | `/opt/castle/bin/`, `/etc/systemd/system/` | Once a minute: reconnects a cable that has signal but no address after 3 minutes, takes the port down and up every 15 minutes while there is no signal (a stuck card), and restarts Tailscale if it is not running 5 minutes after the network is back. One journal line per change: `journalctl -t castle-link-watch`. |
| `castle-update-verify.service` | `/etc/systemd/system/` | After an update restarted the Castle Host for a new kernel: checks again, rolls back and restarts once if it fails, and only then asks Money24 for its release (a restart would cut its update short). |
| `castle-console.socket`, `castle-console@.service` | `/etc/systemd/system/` | Box > Terminal in the app: the Castle Host's own sign-in prompt. Each connection runs `castled console` as root, which makes a pseudo-terminal and runs `login` in it, so an account and its password are needed, checked by the system. Only `castle` may open `/run/castle/console.sock`. |
| `castle-activity.socket`, `castle-activity@.service` | `/etc/systemd/system/` | Box > Activity and the monitor: which programs are reading and writing the disks. Each connection runs `castled activity` as root (only the powers to read other accounts' `/proc/<pid>/io`, no network), which samples every process twice a second apart, answers one JSON report and exits. It reads nothing from the connection. Only `castle` may open `/run/castle/activity.sock`. |
| `castle-owner-password` | `/opt/castle/bin/` | Sets the Owner's first password at the Castle Host: `sudo castle-owner-password`. Asks for it twice without showing it, runs `castled owner-password` as the `castle` account with the unit's own settings, and prints the recovery key once. Never replaces a password that is set. See First sign-in below. |
| `castle-signin-hook`, `castle-signin-install` | `/opt/castle/bin/`, a line in `/etc/pam.d/system-auth`, run once as root | One journal line (`journalctl -t castle-signin`) each time the Castle Host accepts a password: Box > Screen's lock screen, the console and Box > Terminal, sudo, polkit, a desktop. pam_exec runs it after `pam_faillock.so authsucc`, which a wrong password never reaches; `optional`, two-second limit, never sees the password. castled reads it into Security > Access and the global log (`signin.unlock`, `signin.polkit`, ...) and the phone rings. Wrong passwords at the lock screen come from pam_unix's own `swaylock` line. `--status`, `--remove`. |
| `castle-screen@.socket`, `castle-screen@.service`, `castle-desktop@.service`, `desktop/` | `/etc/systemd/system/`, `/etc/castle/desktop/` | Box > Screen in the app: a desktop for one account (`castle-screen@<account>.socket`), started when someone connects and stopped a minute after the last viewer leaves. labwc draws it to memory (no monitor needed), wayvnc shows it on a socket only root reaches, and it opens locked (swaylock, the account's password). Needs the packages `labwc wayvnc swaylock`. Only `castle` may open `/run/castle/screen.sock`. |
| `arcade/`: `castle-arcade.socket`, `castle-arcade@.service`, `70-castle-arcade.rules`, `castle-arcade-install` | `/etc/systemd/system/`, `/etc/udev/rules.d/`, run once as root | Arcade > Play on the castle: one game, run here and shown in the app. Each connection runs `castled arcade` as the `castle-arcade` account: no network, only the games folder in sight, only the saves' folders writable. RetroArch draws on the graphics card on a desktop with no monitor (labwc), ffmpeg encodes it. The install script adds the packages (`retroarch`, the `libretro-*` cores) and a rule that keeps the graphics card from going to sleep. Only `castle` may open `/run/castle/arcade.sock`. PlayStation 2 needs a file put in place by hand: notes/arcade-on-the-castle.md. |

## Layout on the Castle Host

```text
/opt/castle/bin/castled          the daemon (built elsewhere; it links libssl.so.3)
/opt/castle/web/                 the built app it serves
/var/lib/castle/vault            the vault used when no drive is chosen
/var/lib/castle/state            which drive holds the vault
/srv/castle/drives/<name>        one folder per mounted drive; the vault is <drive>/Castle
/etc/castle/folders.json         what may be done in each folder (below)
/var/lib/castle-update/incoming  a fetched build waits here; or drop castled, web.tgz and SHA256SUMS in by hand
/var/lib/castle-update/last-result  what the last window or "Update now" did (Castle shows it)
/var/log/castle-update/          one log per window
```

### Storage layout

The layout the Castle Host is moving to (`castled/src/layout.rs`; `castled/README.md`, Storage layout):

```text
/mount/<drive>                                             the drives: data (bind-mounted at /castle), bigship
/castle/<person>/{files,mail,backups,wallet}               each person's own; names in RESERVED are never a person's
/castle/{shared,sites,inboxes}                             shared; public sites; public drop folders
/var/lib/castle/{config,identity,db,mail,sync,secrets,notify,clones,apps,cache}
/opt/castle/{bin,web}                                      as above
```

Root makes the tops once and hands the two data ones to the daemon's account; the rest is
made by `castled layout`, run as that account. It only makes folders: nothing that exists is
moved, deleted or given other permissions, so it is safe on a Castle Host with data, and to run again.

```sh
# /castle must be the mounted data drive first: check with findmnt /castle
install -d -o castle -g castle -m 0711 /castle
install -d -o castle -g castle /var/lib/castle          # there already on a running box
runuser -u castle -- /opt/castle/bin/castled layout --check --data /var/lib/castle/vault   # says what is missing
runuser -u castle -- /opt/castle/bin/castled layout --data /var/lib/castle/vault           # makes it
```

`--data` is the vault in use (the chosen drive's `Castle` folder when one is chosen): its
people are read so each gets a vault. Then uncomment the two `CASTLE_LAYOUT_*` lines in
`castle.service` and restart the daemon: new people get their vault when they are added,
folder sites live in `/castle/sites`, and This computer keeps every person's folder in `/castle` and the Castle Host's
secrets closed. People's Drives are still read from the vault (`People/<id>`); moving them
into `/castle/<name>/files` is not built, and nothing does it by itself.

Incoming connections are firewalld's job: its `block` zone with only `ssh` allowed, and a
`tailnet` zone on `tailscale0` with only `https`. Castle listens on the Castle Host itself only, so
other devices reach it through an SSH tunnel or `tailscale serve --bg 8787`, never a port on
the home network. The daemon refuses requests that arrive under a name it was not given,
so the published name goes in `CASTLE_NAMES` in `castle.service`.

## The public door

Members reach the Castle Host at `https://castle.dogs.red/<castle>/` over a Cloudflare Tunnel
(`castle-cloudflared.service`) + Workers VPC binding (castled/README.md, The public door;
accounts/README.md). `castle-egress.nft` lets the `cloudflared` user connect out to Cloudflare
while keeping `castle-torrent` and adb port 5037 blocked. The door listens on `127.0.0.1:8788`
only and refuses any request without a valid `X-Castle-Edge` signature. Tailscale Funnel is not
used. As root:

```sh
umask 077; openssl rand -hex 32 > /var/lib/castle/state/door.key    # the same hex goes into DOOR_BOX_KEYS at Cloudflare
chown castle:castle /var/lib/castle/state/door.key
install -d /etc/systemd/system/castle.service.d
printf '[Service]\nEnvironment=CASTLE_DOOR_NAME=<castle>\n' > /etc/systemd/system/castle.service.d/door.conf
install -m 644 -o root -g root castle-cloudflared.service /etc/systemd/system/castle-cloudflared.service
systemctl daemon-reload && systemctl restart castle && systemctl enable --now castle-cloudflared
```

To shut the door: `systemctl stop castle-cloudflared`.

## First sign-in

The Owner starts with no password, so at first only the Castle Host token signs them in, and the
token is a file in the vault on this Castle Host. A Castle Host that goes headless that way can only be
reached by a device that already holds the token. So before the Castle Host leaves your sight, give
the Owner a password at the Castle Host (or over ssh):

```sh
install -m 755 -o root -g root castle-owner-password /opt/castle/bin/castle-owner-password
sudo castle-owner-password
```

Then any device that reaches the Castle Host (the tailnet address included) signs in with the name
`Owner` and that password, no token needed. Write the recovery key down off the Castle Host: it is
the only way back in when the password is forgotten. `castled` says at every start, in its
log, while the Owner still has no password.

## Folder types

Every folder Castle shows has a type that says what may be done inside it:

| Type | New files | Rename, move, delete |
|---|---|---|
| `sealed` | no | no |
| `add` | yes | no |
| `open` | yes | yes |

A folder takes the type of the nearest folder above it that has one, so naming one folder
covers everything in it, and a folder deeper down can be given its own. Viewing, playing,
downloading, starring and copying out work everywhere: a star is Castle's own note, kept in
the vault, and nothing is written beside the file.

`folders.json` here is the Castle Host's list: everything is sealed unless named, the storage drive
is sealed, and `/srv/castle/drives/data/Open` is the one place where everything goes. The
vault (My Drive) is open unless the file names it. Install it as root:

```sh
install -d -m 755 /etc/castle
install -m 644 -o root -g root folders.json /etc/castle/folders.json
install -d -o castle -g castledata -m 2775 /srv/castle/drives/data/Open
```

Castle reads the file and has no call that changes it, and `ProtectSystem=strict` keeps the
daemon from writing to `/etc`. So a stolen Castle token cannot unseal anything: changing a
type takes root on the Castle Host. An edit is picked up within a couple of seconds, with no
restart. A file that cannot be read seals everything outside the vault.

A sealed type is Castle's own refusal. The storage drive is also mounted read-only and
write-protected by udev, which holds even if Castle is wrong.

## When the cable is pulled

Everything that matters runs on the Castle Host itself and keeps running with no network: Castle on
`127.0.0.1:8787`, Money24 on 8024/8025, adb and the tether. What stops is everything that
reaches the Castle Host from outside: the ssh tunnel from a PC, the tailnet address, the phone. The Castle Host
has no screen session (it is headless), so while the cable is out the only way in is a
keyboard on the Castle Host's own console. Money24 has no market data while offline.

When the cable comes back, NetworkManager reconnects by itself and Tailscale follows;
`castle-link-watch` covers the cases where that does not happen. The address comes from the
router's DHCP, so a long outage can come back on a different address: the tailnet name does not
change, but an ssh tunnel to `192.168.1.x` would need the new one (`ip -4 addr` at the Castle Host, or
`tailscale status` from any device).

To install, as root:

```sh
install -m 755 castle-link-watch /opt/castle/bin/
install -m 644 castle-link-watch.service castle-link-watch.timer /etc/systemd/system/
install -m 644 castle-wired.conf /etc/NetworkManager/conf.d/
nmcli connection modify "Wired connection 1" connection.autoconnect-retries 0
systemctl daemon-reload && systemctl reload NetworkManager
systemctl enable --now castle-link-watch.timer
castle-link-watch --status
```

## When the Castle Host freezes

The first Castle Host (Ryzen 5 1400, MSI B350M Bazooka on BIOS 1.51 from 2017) froze hard twice while
idle and headless: 2026-12-03 01:56 and 2026-12-04 01:25. Fans on, network port lit, no address
on the network, and the journal just stops: no panic, no shutdown. The boot after the first one
carried a fatal machine-check (`[Hardware Error]: System Fatal error`, MC5, CPUs 3 and 6). That
is the known first-generation Ryzen idle freeze (the cores or package in C6). Three pieces:

| File | Goes to | Does |
| --- | --- | --- |
| `castle-no-c6`, `castle-no-c6.service` | `/opt/castle/bin/`, `/etc/systemd/system/` | At every boot, clears the C6 enable bits on every CPU (what `zenstates --c6-disable` does). `castle-no-c6 --status` shows them. Does nothing on other CPUs. |
| `castle-watchdog.conf` | `/etc/systemd/system.conf.d/` | The chipset watchdog (`sp5100_tco`) resets the Castle Host if it stops answering for 30 seconds, so a freeze becomes a reboot. |
| `90-castle-crash.conf` | `/etc/sysctl.d/` | A kernel panic or oops reboots after 10 seconds. |

The real fix is in the BIOS, at the Castle Host: update it, then set **Power Supply Idle Control** to
**Typical Current Idle** (the old 1.51 may not have the setting). After a freeze, read
`journalctl --list-boots` (a boot that ends without a shutdown) and
`journalctl -b -1 -p err` for `Hardware Error`.

```sh
install -m 755 castle-no-c6 /opt/castle/bin/
install -m 644 castle-no-c6.service /etc/systemd/system/
install -D -m 644 castle-watchdog.conf /etc/systemd/system.conf.d/castle-watchdog.conf
install -m 644 90-castle-crash.conf /etc/sysctl.d/
systemctl daemon-reload && systemctl daemon-reexec && sysctl --system
systemctl enable --now castle-no-c6.service
castle-no-c6 --status
```

## Checking the Castle Host

`castle-box-check` (installed as `/opt/castle/bin/castle-box-check`, run as root) asks the Castle Host
to do each of its jobs and says `ok` or `FAIL` for each: Castle answering and signing a device
in and out, both doors on the tailnet, who may connect out and who may not, the Mullvad tunnel
and the torrent door into it, docked phones, the helpers the app opens, the drives. It then
prints facts that must not change across a change to the Castle Host (its tailnet name and address,
the phones, what is listening). It looks at what the Castle Host does, not at which unit does it:
run it before a change and after, and compare.

```sh
sudo castle-box-check > before.txt     # then make the change
sudo castle-box-check > after.txt; diff before.txt after.txt
```

## What is tested and what is not

- Tested on the first Castle Host: the outgoing rules (Castle and Money24 connect, root and a
  logged-in person do not), a full update run with nothing to update, and the egress window
  closing afterwards.
- Not tested: a rollback. No update has failed yet, so the path that puts packages back
  from pacman's cache has only been read, not run. The restart-and-verify path is the same.
- A kernel that does not boot is not something this can undo: it needs the fallback entry
  in the boot menu and a person at the machine.

## The terminal, the screen and the activity helper

Installed as root, with `<account>` the Castle Host's admin account:

```sh
pacman -S --needed labwc wayvnc swaylock
install -m 644 castle-console.socket castle-console@.service castle-screen@.socket castle-screen@.service castle-desktop@.service castle-activity.socket castle-activity@.service /etc/systemd/system/
install -d -m 755 /etc/castle/desktop
install -m 644 desktop/autostart desktop/menu.xml desktop/rc.xml /etc/castle/desktop/
systemctl daemon-reload
systemctl enable --now castle-console.socket castle-screen@<account>.socket castle-activity.socket
usermod -aG systemd-journal castle   # lets Security's sign-ins and Box > Problems read the journal
```

The fastboot rule, for Deployments' unlock check (as root):

```sh
install -m 644 70-castle-fastboot.rules /etc/udev/rules.d/
udevadm control --reload && udevadm trigger -s usb
```

With the phone in bootloader mode, `sudo -u castle fastboot devices` then lists it as `fastboot`, not `no permissions`.

Nothing runs until someone opens one in the app: systemd holds the sockets. The activity
helper runs for about a second each time Box > Activity or the monitor asks who is writing
(at most every few seconds, however many devices watch), and exits. A terminal
lasts as long as the app keeps it open; closing it hangs up the line. The desktop stops a
minute after its last viewer leaves, closing whatever was open on it.
