# Castle on a plain Linux box

What runs on a machine that is a Castle box without being Castle OS: an existing Arch-family
install (first used on EndeavourOS) with the daemon as a service, a firewall that lets
almost nothing out, and a daily update window that undoes itself when it breaks something.

| File | Goes to | Does |
|---|---|---|
| `castle.service` | `/etc/systemd/system/` | Runs `castled` as the `castle` account on `127.0.0.1:8787`, able to write only `/var/lib/castle` and `/srv/castle/drives`. |
| `castle-egress.nft`, `castle-egress.service` | `/etc/castle/`, `/etc/systemd/system/` | Refuses every outgoing connection except those of the `castle` and `money24` accounts, Tailscale, name lookups and the clock. |
| `castle-egress-tunnel`, `tailscaled-castle-egress.conf` | `/opt/castle/bin/`, `/etc/systemd/system/tailscaled.service.d/castle-egress.conf` | Lets the Tailscale service itself connect out (sign-in, relays, its HTTPS certificate). Rewritten each time tailscaled starts, because the rule names the service's control group. |
| `castle-adb.service` | `/etc/systemd/system/` | The box's one adb server, for Android phones docked by USB. Castle reads docked phones through it (Automation Stable, Docked phones). Only root, `castle` and `castle-tether` may reach its port. |
| `castle-tether.service` | `/etc/systemd/system/` | Gives each docked phone the box's internet through its cable, so the phone needs no Wi-Fi. It runs gnirehtet (`/opt/castle/tether/gnirehtet` and `gnirehtet.apk`, from the project's release, checked against its published SHA-256) as the `castle-tether` account; what a docked phone may reach is what the outgoing rules allow that account. The phone asks once to allow the connection. |
| `castle-checksums` | `/opt/castle/bin/` | Lists every file in a folder with its SHA-256, resumes after a stop, and tells added, removed, moved and changed files apart between two lists. Read-only; lists are kept off the drive they describe. |
| `castle-update`, `castle-update.service`, `castle-update.timer` | `/opt/castle/bin/`, `/etc/systemd/system/` | The 06:20 update window: system packages, a waiting Castle build, Money24's signed release. Rolls back when sshd, Castle or Money24 stops answering. |
| `castle-update-verify.service` | `/etc/systemd/system/` | After an update restarted the box for a new kernel: checks again, rolls back and restarts once if it fails. |

## Layout on the box

```text
/opt/castle/bin/castled          the daemon (built elsewhere; it links libssl.so.3)
/opt/castle/web/                 the built app it serves
/var/lib/castle/vault            the vault used when no drive is chosen
/var/lib/castle/state            which drive holds the vault
/srv/castle/drives/<name>        one folder per mounted drive; the vault is <drive>/Castle
/etc/castle/folders.json         what may be done in each folder (below)
/var/lib/castle-update/incoming  drop castled, web.tgz and SHA256SUMS here for the next window
/var/log/castle-update/          one log per window
```

Incoming connections are firewalld's job: its `block` zone with only `ssh` allowed, and a
`tailnet` zone on `tailscale0` with only `https`. Castle listens on the box itself only, so
other devices reach it through an SSH tunnel or `tailscale serve --bg 8787`, never a port on
the home network. The daemon refuses requests that arrive under a name it was not given,
so the published name goes in `CASTLE_NAMES` in `castle.service`.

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

`folders.json` here is the box's list: everything is sealed unless named, the storage drive
is sealed, and `/srv/castle/drives/data/Open` is the one place where everything goes. The
vault (My Drive) is open unless the file names it. Install it as root:

```sh
install -d -m 755 /etc/castle
install -m 644 -o root -g root folders.json /etc/castle/folders.json
install -d -o castle -g castledata -m 2775 /srv/castle/drives/data/Open
```

Castle reads the file and has no call that changes it, and `ProtectSystem=strict` keeps the
daemon from writing to `/etc`. So a stolen Castle token cannot unseal anything: changing a
type takes root on the box. An edit is picked up within a couple of seconds, with no
restart. A file that cannot be read seals everything outside the vault.

A sealed type is Castle's own refusal. The storage drive is also mounted read-only and
write-protected by udev, which holds even if Castle is wrong.

## What is tested and what is not

- Tested on the first box: the outgoing rules (Castle and Money24 connect, root and a
  logged-in person do not), a full update run with nothing to update, and the egress window
  closing afterwards.
- Not tested: a rollback. No update has failed yet, so the path that puts packages back
  from pacman's cache has only been read, not run. The restart-and-verify path is the same.
- A kernel that does not boot is not something this can undo: it needs the fallback entry
  in the boot menu and a person at the machine.
