#!/usr/bin/env bash
# install-castle.test.sh: runs castle-self-update (written by install-castle.sh) against a fake
# GitHub and fake installed castleds, so re-running install.sh on a box is known to work:
#
#   bash scripts/install-castle.test.sh
#
# Needs bash, coreutils, tar, openssl 3 and python3 (or jq), like the updater itself.
set -euo pipefail
export LC_ALL=C
here=$(cd "$(dirname "$0")" && pwd)
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
fails=0 runs=0

# The updater, out of install-castle.sh, pointed at $T instead of /opt, /etc and /var/lib.
updater() { # $1: the RELEASE_KEY to write into it
  sed -n "/^  cat >\"\$UPDATER\" <<'UPDATER'\$/,/^UPDATER\$/p" "$here/install-castle.sh" | sed '1d;$d' \
    | sed -e "s#^PREFIX=/opt/castle\$#PREFIX=\"$T/opt\"#" \
          -e "s#^SETUP=.*#SETUP=\"$T/setup.json\"#" \
          -e "s#^VERSION_FILE=.*#VERSION_FILE=\"$T/version\"#" \
          -e "s#^RELEASE_KEY=\"\"\$#RELEASE_KEY=\"$1\"#" >"$T/castle-self-update"
  grep -q "^PREFIX=\"$T/opt\"" "$T/castle-self-update" && grep -q "^RELEASE_KEY=\"$1\"" "$T/castle-self-update" \
    || { echo "could not take the updater out of install-castle.sh"; exit 1; }
}

# A fake GitHub: one promoted release, box-7, served from $T/release.
mkdir -p "$T/bin" "$T/release"
cat >"$T/bin/curl" <<EOF
#!/usr/bin/env bash
out="" url=""
while [ \$# -gt 0 ]; do
  case "\$1" in -o) out="\$2"; shift ;; -m|-H|--retry) shift ;; http*) url="\$1" ;; esac
  shift
done
case "\$url" in
  *api.github.com*) echo '[{"tag_name":"box-8","draft":false,"prerelease":true},{"tag_name":"box-7","draft":false,"prerelease":false}]' ;;
  */download/box-7/*) f="$T/release/\${url##*/}"; [ -f "\$f" ] || exit 22; cp "\$f" "\$out" ;;
  *) exit 22 ;;
esac
EOF
printf '#!/usr/bin/env bash\nexit 1\n' >"$T/bin/systemctl"
chmod +x "$T/bin/curl" "$T/bin/systemctl"
command -v timeout >/dev/null || { printf '#!/usr/bin/env bash\nshift\nexec "$@"\n' >"$T/bin/timeout"; chmod +x "$T/bin/timeout"; }

release() { # $1: signed-by key file, or "" for unsigned
  rm -rf "${T:?}/release"/* "$T/webdir"
  mkdir -p "$T/webdir"
  echo "<p>box-7</p>" >"$T/webdir/index.html"
  echo "castled box-7" >"$T/release/castled"
  tar -czf "$T/release/web.tgz" -C "$T/webdir" .
  (cd "$T/release" && sha256sum castled web.tgz >SHA256SUMS)
  if [ -n "$1" ]; then
    echo "tag: box-7" >>"$T/release/SHA256SUMS"
    openssl pkeyutl -sign -inkey "$1" -rawin -in "$T/release/SHA256SUMS" -out "$T/release/SHA256SUMS.sig"
  fi
}

installed() { # $1: what the castled already here does when asked verify-release
  rm -rf "${T:?}/opt" "$T/version"
  mkdir -p "$T/opt/bin"
  case "$1" in
    none) return ;;
    no-key) printf '#!/usr/bin/env bash\necho "castled verify-release: this build has no release key" >&2\nexit 2\n' ;;
    old) printf '#!/usr/bin/env bash\necho "castled -- the Castle box daemon" >&2\necho "usage: castled [--data DIR] [--bind ADDR:PORT]" >&2\nexit 2\n' ;;
    old-1) printf '#!/usr/bin/env bash\necho "usage: castled [--data DIR] [--bind ADDR:PORT]" >&2\nexit 1\n' ;;
    yes) printf '#!/usr/bin/env bash\necho "signed by Castle releases for $4"\nexit 0\n' ;;
    refuses) printf '#!/usr/bin/env bash\necho "castled verify-release: not signed by Castle releases" >&2\nexit 1\n' ;;
  esac >"$T/opt/bin/castled"
  chmod +x "$T/opt/bin/castled"
}

# expect <name> <want: installed|kept> <updater args...>
expect() {
  local name="$1" want="$2" rc=0 got
  shift 2
  runs=$((runs + 1))
  PATH="$T/bin:$PATH" bash "$T/castle-self-update" "$@" >"$T/log" 2>&1 || rc=$?
  if [ "$rc" = 0 ] && [ "$(cat "$T/opt/bin/castled" 2>/dev/null)" = "castled box-7" ] && [ "$(cat "$T/version")" = box-7 ]; then got=installed; else got=kept; fi
  if [ "$got" = "$want" ]; then
    echo "ok   $name"
  else
    echo "FAIL $name: wanted $want, got $got (exit $rc)"; sed 's/^/     /' "$T/log"; fails=$((fails + 1))
  fi
}

# While release-key.pub is the placeholder (no key anywhere): install.sh run again repairs the box
# whatever castled is there; the nightly update installs nothing.
updater ""
release ""
for have in none no-key old old-1; do
  installed "$have"; expect "no key, castled $have: install.sh again installs" installed --install
  grep -q "WARNING: this installer has no Castle releases key" "$T/log" || { echo "FAIL     ...without its warning"; fails=$((fails + 1)); }
  installed "$have"; expect "no key, castled $have: the nightly update does not" kept
done
installed refuses; expect "no key, a castled that says not signed: refused" kept --install

# With the key written into the installer.
openssl genpkey -algorithm ed25519 -out "$T/good.pem" 2>/dev/null
openssl genpkey -algorithm ed25519 -out "$T/evil.pem" 2>/dev/null
key=$(openssl pkey -in "$T/good.pem" -pubout -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n')
[ "${#key}" = 64 ] || { echo "could not read the test key"; exit 1; }
updater "$key"
release "$T/good.pem"
for have in none no-key old old-1; do
  installed "$have"; expect "signed, castled $have: install.sh again installs" installed --install
  installed "$have"; expect "signed, castled $have: the nightly update installs" installed
done
installed yes; expect "signed, castled says signed: installed" installed
installed refuses; expect "signed, castled says not signed: refused" kept --install
release "$T/evil.pem"
for have in none no-key old; do
  installed "$have"; expect "signed by another key, castled $have: refused" kept --install
done
release ""
for have in none no-key old; do
  installed "$have"; expect "unsigned, castled $have: refused" kept --install
done

echo "$((runs - fails)) of $runs passed"
[ "$fails" = 0 ]
