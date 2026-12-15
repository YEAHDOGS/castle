#!/usr/bin/env bash
# install-castle.sh: turns a computer into a castle (notes/self-host.md).
#
#   curl -fsSL https://castle.dogs.red/install.sh | sudo bash
#
# For a computer with no screen, or one you would rather not keep signed in. On a computer you
# use, the Castle app's "Use this as a Castle" does the same with a few clicks.
#
# Supported: Ubuntu Server 24.04 LTS or newer, Debian 13 or newer, on x86-64, with systemd.
#
# What it does, and nothing else:
#   - installs the newest box-N release the owner promoted, castled and the web app from GitHub
#     (YEAHDOGS/castle), checked against its SHA256SUMS and that file's Ed25519 signature
#     (SHA256SUMS.sig, the Castle releases key built into castled), in /opt/castle
#   - runs it as the `castle` system account, a systemd service that starts on boot and
#     starts again whenever it stops; it keeps everything in /var/lib/castle
#   - keeps the computer awake with its lid closed (logind, and sleep switched off)
#   - updates it every night from the same releases, only signed ones, putting the old one back
#     if the new one does not answer (castle-self-update; off when Castle setup says so)
#   - makes it a castle: prints a link to approve at castle.dogs.red, signed in
#   - when Tailscale is installed: the backup way in (named castle, `tailscale serve` to Castle),
#     printing Tailscale's sign-in link if it is not signed in yet
#
# It opens nothing in the firewall: the box only calls out (to castle.dogs.red and GitHub).
# Run it again to repair or update; it keeps what is in /var/lib/castle.

set -euo pipefail
export LC_ALL=C

REPO="YEAHDOGS/castle"
PREFIX=/opt/castle
HOME_DIR=/var/lib/castle
STATE="$HOME_DIR/state"
VAULT="$HOME_DIR/vault"
PLACES="$HOME_DIR/places"
UNIT=/etc/systemd/system/castle.service
UPDATER=/usr/local/sbin/castle-self-update
PAIR=/usr/local/sbin/castle-pair

say() { printf '\033[38;5;208m>\033[0m %s\n' "$*"; }
die() { printf '\033[38;5;208mCastle:\033[0m %s\n' "$*" >&2; exit 1; }

check_computer() {
  [ "$(id -u)" -eq 0 ] || die "run it with sudo:  curl -fsSL https://castle.dogs.red/install.sh | sudo bash"
  [ "$(uname -m)" = "x86_64" ] || die "this computer is $(uname -m); Castle runs on x86-64 for now."
  [ -d /run/systemd/system ] || die "Castle needs systemd."
  [ -r /etc/os-release ] || die "unknown Linux: Castle supports Ubuntu 24.04+ and Debian 13+."
  # shellcheck disable=SC1091
  . /etc/os-release
  local major="${VERSION_ID%%.*}" minor
  minor="${VERSION_ID#*.}"; [ "$minor" = "$VERSION_ID" ] && minor=0
  case "${ID:-}" in
    ubuntu) { [ "$major" -gt 24 ] || { [ "$major" -eq 24 ] && [ "${minor:-0}" -ge 4 ]; }; } || die "Ubuntu $VERSION_ID is too old: 24.04 or newer." ;;
    debian) [ "${major:-0}" -ge 13 ] || die "Debian $VERSION_ID is too old: 13 or newer." ;;
    *) die "${PRETTY_NAME:-this Linux} is not supported yet: Ubuntu 24.04+ or Debian 13+." ;;
  esac
  local glibc
  glibc=$(getconf GNU_LIBC_VERSION 2>/dev/null | awk '{print $2}')
  [ -n "$glibc" ] && [ "$(printf '%s\n2.39\n' "$glibc" | sort -V | head -n1)" = "2.39" ] || die "glibc ${glibc:-unknown} is too old: 2.39 or newer."
}

packages() {
  local missing=()
  command -v curl >/dev/null || missing+=(curl)
  command -v sha256sum >/dev/null || missing+=(coreutils)
  # The first install checks the release's signature itself; the updater reads GitHub's list
  # with a real JSON parser (python3, or jq where there is one).
  command -v openssl >/dev/null || missing+=(openssl)
  command -v python3 >/dev/null || command -v jq >/dev/null || missing+=(python3)
  [ -e /etc/ssl/certs/ca-certificates.crt ] || missing+=(ca-certificates)
  # castled links libssl.so.3.
  ldconfig -p 2>/dev/null | grep -q 'libssl\.so\.3 ' || missing+=(openssl)
  if [ "${#missing[@]}" -gt 0 ]; then
    say "Installing ${missing[*]}"
    DEBIAN_FRONTEND=noninteractive apt-get update -qq
    DEBIAN_FRONTEND=noninteractive apt-get install -y -qq "${missing[@]}" >/dev/null
  fi
}

account() {
  if ! id castle >/dev/null 2>&1; then
    say "Making the castle account"
    useradd --system --home-dir "$HOME_DIR" --shell /usr/sbin/nologin castle
  fi
  install -d -o castle -g castle -m 0750 "$HOME_DIR" "$VAULT" "$PLACES"
  install -d -o castle -g castle -m 0700 "$STATE"
  install -d -m 0755 "$PREFIX/bin" /etc/castle
}

# Writes the self-updater first: the install and every nightly update are the same code.
write_updater() {
  cat >"$UPDATER" <<'UPDATER'
#!/usr/bin/env bash
# castle-self-update: puts the newest box-N release of Castle in place (install-castle.sh).
#   castle-self-update            update when there is a newer one (the nightly timer)
#   castle-self-update --install  install the newest whatever is there now
# The old castled and web app stay as .prev; if the new one does not answer within two
# minutes they are put back. Castle setup can turn updates off (setup.json "updates": false).
# Nothing is installed unless its SHA256SUMS is signed by the Castle releases key: the castled
# already here checks it (castled verify-release); a first install, or a castled too old to tell,
# leaves it to the key written below. With no key anywhere yet, only --install puts it in place.
set -euo pipefail
export LC_ALL=C
REPO="YEAHDOGS/castle"
PREFIX=/opt/castle
SETUP=/var/lib/castle/state/setup.json
VERSION_FILE=/etc/castle/version
say() { printf '%s  %s\n' "$(date '+%F %T')" "$*"; }

if [ "${1:-}" != "--install" ] && [ -r "$SETUP" ] && grep -Eq '"updates"[[:space:]]*:[[:space:]]*false' "$SETUP"; then
  say "updates are off in Castle setup"; exit 0
fi

# box-N are the box's (never marked latest). Each is published as a pre-release; only one the
# owner has promoted to a full release (not a draft, not a pre-release) is installed. GitHub's
# list is read as JSON, never by the order of its fields.
newest() {
  if command -v python3 >/dev/null; then
    python3 -I -c '
import json, re, sys
best = None
for r in json.load(sys.stdin):
    m = re.fullmatch(r"box-([0-9]{1,9})", str(r.get("tag_name") or ""))
    if m and r.get("draft") is False and r.get("prerelease") is False and (best is None or int(m.group(1)) > best[0]):
        best = (int(m.group(1)), m.group(0))
print(best[1] if best else "")'
  elif command -v jq >/dev/null; then
    jq -r '[.[] | select(.draft == false and .prerelease == false and ((.tag_name // "") | test("^box-[0-9]{1,9}$"))) | .tag_name]
           | max_by(ltrimstr("box-") | tonumber) // empty'
  else
    say "neither python3 nor jq is here to read GitHub's list"; return 1
  fi
}
tag=$(curl -fsSL -m 30 -H 'Accept: application/vnd.github+json' "https://api.github.com/repos/$REPO/releases?per_page=50" | newest) || true
[ -n "${tag:-}" ] || { say "no box release found"; exit 1; }
have=$(cat "$VERSION_FILE" 2>/dev/null || true)
if [ "${1:-}" != "--install" ] && [ "$tag" = "$have" ]; then
  say "up to date ($tag)"; exit 0
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
for file in castled web.tgz SHA256SUMS; do
  curl -fsSL -m 600 --retry 3 -o "$work/$file" "https://github.com/$REPO/releases/download/$tag/$file" \
    || { say "$tag has no $file: not installed"; exit 1; }
done
signed=1
curl -fsSL -m 60 --retry 3 -o "$work/SHA256SUMS.sig" "https://github.com/$REPO/releases/download/$tag/SHA256SUMS.sig" || signed=0
(cd "$work" && sha256sum --quiet -c SHA256SUMS 2>/dev/null) || { say "$tag does not match its SHA256SUMS: not installed"; exit 1; }
# Signed by Castle releases, for this very release? The signed list must name its own tag, once
# (an old build published again under a newer tag is refused). Asked of the castled that is
# already trusted here; never the downloaded one (it would vouch for itself). When there is none,
# or it cannot tell (a build with no key in it says 2; one from before verify-release prints its
# usage), the releases key written here checks it instead, as on a first install
# (castled/src/release-key.pub; castled's tests keep the two the same).
RELEASE_KEY=""
names_itself() { [ "$(grep -c '^tag:' "$work/SHA256SUMS" || true)" = 1 ] && grep -qx "tag: $tag" "$work/SHA256SUMS"; }
refuse() { say "$tag is not signed by Castle releases for $tag: not installed"; exit 1; }
# 0 signed for $tag, 1 not, 2 this castled cannot tell.
installed_says() {
  local verifier="$PREFIX/bin/castled" rc=0 err
  [ -x "$verifier" ] || return 2
  err=$(timeout 60 "$verifier" verify-release "$work/SHA256SUMS" "$work/SHA256SUMS.sig" "$tag" 2>&1 >/dev/null) || rc=$?
  case "$rc" in
    0) return 0 ;;
    1) case "$err" in *"castled verify-release:"*) return 1 ;; *) return 2 ;; esac ;;
    *) return 2 ;;
  esac
}
[ "$signed" = 1 ] || : >"$work/SHA256SUMS.sig"
said=0; installed_says || said=$?
if [ "$said" = 0 ]; then
  [ "$signed" = 1 ] && names_itself || refuse
elif [ "$said" = 1 ]; then
  refuse
elif [ -n "$RELEASE_KEY" ]; then
  # An Ed25519 public key in PEM: the fixed DER head for Ed25519, then the 32 bytes.
  # shellcheck disable=SC2059
  { echo '-----BEGIN PUBLIC KEY-----'; printf "$(printf '302a300506032b6570032100%s' "$RELEASE_KEY" | sed 's/../\\x&/g')" | base64; echo '-----END PUBLIC KEY-----'; } >"$work/release-key.pem"
  [ "$signed" = 1 ] && names_itself \
    && openssl pkeyutl -verify -pubin -inkey "$work/release-key.pem" -rawin -in "$work/SHA256SUMS" -sigfile "$work/SHA256SUMS.sig" >/dev/null 2>&1 \
    || refuse
elif [ "${1:-}" = "--install" ]; then
  # Only while castled/src/release-key.pub is still the placeholder: there is no key to check with.
  say "WARNING: this installer has no Castle releases key yet, so $tag is installed without its signature checked."
else
  say "no Castle releases key here to check $tag with: not installed"; exit 1
fi
mkdir -p "$work/web"
tar -xzf "$work/web.tgz" -C "$work/web"

answers() { curl -fsS -m 5 -o /dev/null http://127.0.0.1:8787/api/v1/hello 2>/dev/null; }
put_in() {
  install -m 0755 "$work/castled" "$PREFIX/bin/castled.new"
  if [ -x "$PREFIX/bin/castled" ]; then cp -f "$PREFIX/bin/castled" "$PREFIX/bin/castled.prev"; fi
  mv -f "$PREFIX/bin/castled.new" "$PREFIX/bin/castled"
  rm -rf "$PREFIX/web.prev"
  if [ -d "$PREFIX/web" ]; then mv "$PREFIX/web" "$PREFIX/web.prev"; fi
  mv "$work/web" "$PREFIX/web"
  chmod -R a+rX "$PREFIX/web"
}
put_back() {
  if [ -x "$PREFIX/bin/castled.prev" ]; then mv -f "$PREFIX/bin/castled.prev" "$PREFIX/bin/castled"; fi
  if [ -d "$PREFIX/web.prev" ]; then rm -rf "$PREFIX/web"; mv "$PREFIX/web.prev" "$PREFIX/web"; fi
}

say "installing $tag (was ${have:-none})"
put_in
if systemctl is-enabled --quiet castle 2>/dev/null; then
  systemctl restart castle
  for _ in $(seq 1 60); do answers && break; sleep 2; done
  if ! answers; then
    say "$tag does not answer: putting ${have:-the old one} back"
    put_back
    systemctl restart castle
    exit 1
  fi
fi
echo "$tag" >"$VERSION_FILE"
say "Castle is $tag"
UPDATER
  chmod 0755 "$UPDATER"

  cat >/etc/systemd/system/castle-self-update.service <<'UNIT'
[Unit]
Description=Castle: install the newest release
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
ExecStart=/usr/local/sbin/castle-self-update
UNIT

  cat >/etc/systemd/system/castle-self-update.timer <<'UNIT'
[Unit]
Description=Castle: look for a new release every night

[Timer]
OnCalendar=*-*-* 04:00
RandomizedDelaySec=90min
Persistent=true

[Install]
WantedBy=timers.target
UNIT
}

write_service() {
  cat >"$UNIT" <<UNIT
[Unit]
Description=Castle
After=network-online.target
Wants=network-online.target

[Service]
User=castle
Group=castle
Environment=CASTLE_DATA_DIR=$VAULT
Environment=CASTLE_STATE_DIR=$STATE
Environment=CASTLE_PLACES=$PLACES
Environment=CASTLE_BIND=127.0.0.1:8787
Environment=CASTLE_WEB_DIR=$PREFIX/web
ExecStart=$PREFIX/bin/castled
# Always: castled exits 75 to be started again (a pairing, a Castle setup change).
Restart=always
RestartSec=3
NoNewPrivileges=yes
ProtectSystem=strict
ProtectHome=yes
PrivateTmp=yes
PrivateDevices=yes
ProtectKernelTunables=yes
ProtectKernelModules=yes
ProtectControlGroups=yes
RestrictSUIDSGID=yes
LockPersonality=yes
ReadWritePaths=$HOME_DIR

[Install]
WantedBy=multi-user.target
UNIT

  cat >"$PAIR" <<PAIR
#!/usr/bin/env bash
# castle-pair: makes this computer a castle at castle.dogs.red (install-castle.sh).
set -euo pipefail
[ "\$(id -u)" -eq 0 ] || { echo "run it with sudo" >&2; exit 1; }
runuser -u castle -- $PREFIX/bin/castled pair --state $STATE
systemctl restart castle
PAIR
  chmod 0755 "$PAIR"
}

# What Castle may touch here (castled setup.rs): its own folders only, USB drives when opened,
# reachable from anywhere. Kept as it is when it exists.
write_setup() {
  [ -e "$STATE/setup.json" ] && return 0
  cat >"$STATE/setup.json" <<'JSON'
{
  "places": [],
  "computer": false,
  "usb": "ask",
  "remote": true,
  "phones": false,
  "stable": false,
  "updates": true,
  "theater": []
}
JSON
  chown castle:castle "$STATE/setup.json"
  chmod 0600 "$STATE/setup.json"
}

# The backup way in (notes/self-host.md): when castle.dogs.red is down, the owner still gets in
# over Tailscale, as castle.<tailnet>.ts.net. Only when Tailscale is installed; never fatal.
backup_way_in() {
  if ! command -v tailscale >/dev/null; then
    say "Backup way in: install Tailscale (tailscale.com/download), then run this again."
    return 0
  fi
  say "Backup way in (Tailscale)"
  if ! tailscale status >/dev/null 2>&1; then
    say "Sign in to Tailscale with the link below: the same Google or Apple account as Castle."
    timeout 900 tailscale up --hostname=castle || { say "Tailscale is not signed in yet: run this again later."; return 0; }
  fi
  # The first time, Tailscale may print a link to allow HTTPS on your tailnet: open it.
  timeout 900 tailscale serve --bg http://127.0.0.1:8787 >/dev/null || { say "tailscale serve did not finish: run this again later."; return 0; }
  local name
  name=$(tailscale status --json --peers=false 2>/dev/null | sed -n 's/.*"DNSName": *"\([^"]*\)\.".*/\1/p' | head -n 1)
  say "Backup way in on: https://${name:-castle} (Tailscale signed in on your phone or laptop, same account)"
}

stay_awake() {
  install -d -m 0755 /etc/systemd/logind.conf.d
  cat >/etc/systemd/logind.conf.d/castle.conf <<'CONF'
# Castle: this computer is a castle; closing its lid does not put it to sleep.
[Login]
HandleLidSwitch=ignore
HandleLidSwitchExternalPower=ignore
HandleLidSwitchDocked=ignore
IdleAction=ignore
CONF
  systemctl mask --quiet sleep.target suspend.target hibernate.target hybrid-sleep.target suspend-then-hibernate.target 2>/dev/null || true
}

main() {
  check_computer
  packages
  account
  write_updater
  write_service
  write_setup
  stay_awake
  say "Downloading Castle"
  "$UPDATER" --install
  systemctl daemon-reload
  systemctl enable --quiet --now castle castle-self-update.timer
  for _ in $(seq 1 30); do curl -fsS -m 3 -o /dev/null http://127.0.0.1:8787/api/v1/hello 2>/dev/null && break; sleep 1; done

  if [ -e "$STATE/door-pair.json" ]; then
    say "Already a castle. Up to date: $(cat /etc/castle/version)"
  else
    say "Make it yours"
    "$PAIR"
  fi
  backup_way_in
  say "Done. Open it from any device, signed in to Castle."
}

main "$@"
