#!/usr/bin/env bash
# Tests `castle-update --castle` (Castle's "Update now") against a fake GitHub and fake castleds,
# so it runs anywhere with bash, coreutils, tar, flock and python3 and changes nothing outside
# its own scratch folder:
#   bash os/tools/castle/box/tests/test-castle-update.sh
set -u
export LC_ALL=C
here=$(cd "$(dirname "$0")" && pwd)
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
fails=0
check() { if eval "$2"; then echo "ok    $1"; else echo "FAIL  $1"; fails=$((fails+1)); fi; }

# The script itself, pointed at $T instead of /var, /opt and the real programs.
sed -e "s#^export LC_ALL=C PATH=.*#export LC_ALL=C PATH=\"$T/bin:\$PATH\"#" \
    -e "s#^STATE=.*#STATE=\"$T/state\"#" -e "s#^LOGS=.*#LOGS=\"$T/logs\"#" \
    -e "s#^CASTLE_BIN=.*#CASTLE_BIN=\"$T/opt/castled\"#" -e "s#^CASTLE_WEB=.*#CASTLE_WEB=\"$T/opt/web\"#" \
    -e "s#^SETUP=[^ ]*#SETUP=\"$T/setup.json\"#" -e "s#^REQUEST=.*#REQUEST=\"$T/update-now\"#" \
    -e "s#^HEALTH_WAIT_SECONDS=.*#HEALTH_WAIT_SECONDS=1#" -e "s#^LOCK_WAIT_SECONDS=[0-9]*#LOCK_WAIT_SECONDS=1#" \
    -e "s#^SETTLE_SECONDS=[0-9]*#SETTLE_SECONDS=0#" -e "s#^PROC=.*#PROC=\"$T/proc\"#" "$here/../castle-update" > "$T/castle-update"
grep -q "^PROC=\"$T/proc\"" "$T/castle-update" && grep -q "^SETTLE_SECONDS=0 " "$T/castle-update" || { echo "could not point the script at the stand-in process"; exit 1; }
grep -q "^LOCK_WAIT_SECONDS=1 " "$T/castle-update" || { echo "could not shorten the wait for the lock"; exit 1; }
for name in STATE LOGS CASTLE_BIN CASTLE_WEB SETUP REQUEST; do
  grep -q "^$name=\"$T/" "$T/castle-update" || { echo "could not point $name at the scratch folder"; exit 1; }
done

# A castled stand-in: says its build at /hello (through the fake curl) when it "answers", and
# checks a signature the way $T/verify says (0 signed, 1 not).
castled() { # $1 file, $2 build, $3 answers yes|no
  printf '#!/usr/bin/env bash\n# build %s\n# answers %s\nif [ "$1" = verify-release ]; then echo "$4" > "%s/verified-as"; exit "$(cat "%s/verify")"; fi\n' "$2" "$3" "$T" "$T" > "$1"
  chmod +x "$1"
}

mkdir -p "$T/bin" "$T/release"
cat > "$T/bin/curl" <<FAKE
#!/usr/bin/env bash
out="" url=""
while [ \$# -gt 0 ]; do
  case "\$1" in -o) out="\$2"; shift ;; -m|-H|--retry) shift ;; http*) url="\$1" ;; esac
  shift
done
case "\$url" in
  *127.0.0.1*/hello) grep -q '^# answers yes' "$T/opt/castled" || exit 7
                     [ -n "\$out" ] || printf '{"name":"castle","build":%s}\n' "\$(sed -n 's/^# build //p' "$T/opt/castled")" ;;
  *api.github.com*)  cat "$T/releases.json" ;;
  */download/box-9/*) f="$T/release/\${url##*/}"; [ -f "\$f" ] || exit 22; cp "\$f" "\$out" ;;
  *) exit 22 ;;
esac
FAKE
printf '#!/usr/bin/env bash\necho 0\n' > "$T/bin/id"
# Not root here: files go in as whoever runs the test.
printf '#!/usr/bin/env bash\nexit 0\n' > "$T/bin/chown"
cat > "$T/bin/install" <<'FAKE'
#!/usr/bin/env bash
args=(); while [ $# -gt 0 ]; do case "$1" in -o|-g) shift ;; *) args+=("$1") ;; esac; shift; done
exec /usr/bin/install "${args[@]}"
FAKE
printf '#!/usr/bin/env bash\nexit 1\n' > "$T/bin/nft"
# systemd's stand-in. Castle is process 4242; a restart makes it run the castled now installed,
# and one that fails leaves the old process running a file that is gone.
cat > "$T/bin/systemctl" <<FAKE
#!/usr/bin/env bash
echo "\$*" >> "$T/systemctl.log"
case "\$1" in
  show) echo 4242 ;;
  is-system-running) echo running ;;
  restart) if [ -e "$T/restart-fails" ]; then ln -sfn "$T/opt/castled (deleted)" "$T/proc/4242/exe"; exit 1; fi
           ln -sfn "$T/opt/castled" "$T/proc/4242/exe" ;;
esac
exit 0
FAKE
printf '#!/usr/bin/env bash\nexit 0\n' > "$T/bin/sleep"
chmod +x "$T/bin/"*
echo '[{"tag_name":"box-10","draft":false,"prerelease":true},{"tag_name":"box-9","draft":false,"prerelease":false},{"tag_name":"box-6","draft":false,"prerelease":false},{"tag_name":"windows-99","draft":false,"prerelease":false}]' > "$T/releases.json"

# The release box-9: a castled that answers ($1 yes|no), a web app, and their list.
release() {
  rm -rf "$T/release"/*; mkdir -p "$T/web-new"; echo "new app" > "$T/web-new/index.html"
  castled "$T/release/castled" 9 "$1"
  tar -czf "$T/release/web.tgz" -C "$T/web-new" .
  ( cd "$T/release" && sha256sum castled web.tgz > SHA256SUMS && echo "tag: box-9" >> SHA256SUMS && echo sig > SHA256SUMS.sig )
}
# A box running build $1, with nothing waiting and nothing remembered.
box() {
  rm -rf "$T/state" "$T/logs" "$T/opt" "$T/verified-as" "$T/systemctl.log" "$T/update-now" "$T/restart-fails"; mkdir -p "$T/opt/web"
  castled "$T/opt/castled" "$1" yes; echo "old app" > "$T/opt/web/index.html"
  rm -rf "$T/proc"; mkdir -p "$T/proc/4242"; ln -sfn "$T/opt/castled" "$T/proc/4242/exe"
  echo 0 > "$T/verify"; : > "$T/update-now"
}
run() { bash "$T/castle-update" --castle > "$T/out" 2>&1; echo $? > "$T/rc"; }
last() { cut -f2- "$T/state/last-result" 2>/dev/null; }

release yes; box 7; run
check "a newer promoted, signed build is installed"        '[ "$(cat "$T/rc")" = 0 ] && grep -q "^# build 9" "$T/opt/castled" && grep -q "new app" "$T/opt/web/index.html"'
check "the result names the build"                         '[ "$(last)" = "$(printf "ok\tCastle is box-9")" ]'
check "the installed castled checked it, for its own tag"  '[ "$(cat "$T/verified-as")" = box-9 ]'
check "Castle was restarted and the request is gone"       'grep -q "restart castle" "$T/systemctl.log" && [ ! -e "$T/update-now" ]'
check "the build from before is kept to go back to"        'grep -q "^# build 7" "$T/opt/castled.prev" && [ ! -e "$T/state/castle-fetched" ]'

run
check "asked again, there is nothing newer"                '[ "$(cat "$T/rc")" = 0 ] && [ "$(last)" = "$(printf "ok\tCastle: nothing newer to install")" ]'

release yes; box 7; echo 1 > "$T/verify"; run
check "a build that is not signed is not installed"        '[ "$(cat "$T/rc")" = 1 ] && grep -q "^# build 7" "$T/opt/castled" && grep -q "old app" "$T/opt/web/index.html"'
check "and nothing of it is left waiting"                  '[ -z "$(ls "$T/state/incoming")" ] && ! ls "$T/state" | grep -q "^fetch\."'
check "and the result says it failed"                      'last | grep -q "^failed"'

release yes; box 7; echo tampered >> "$T/release/web.tgz"; run
check "a build that does not match its list is not installed" '[ "$(cat "$T/rc")" = 1 ] && grep -q "^# build 7" "$T/opt/castled" && [ -z "$(ls "$T/state/incoming")" ]'

release no; box 7; run
check "a build that does not answer is put back"           '[ "$(cat "$T/rc")" = 1 ] && grep -q "^# build 7" "$T/opt/castled" && grep -q "old app" "$T/opt/web/index.html"'
check "and the result says so"                             'last | grep -q "^rolled-back.*box-9 did not answer"'
check "and it is never fetched again"                      'grep -qx box-9 "$T/state/castle-refused"'
: > "$T/update-now"; run
check "so the next ask installs nothing"                   '[ "$(cat "$T/rc")" = 0 ] && grep -q "^# build 7" "$T/opt/castled" && last | grep -q "nothing newer"'

release yes; box 7; castled "$T/opt/castled" 7 no; run
check "with Castle not answering, nothing is fetched"      '[ "$(cat "$T/rc")" = 1 ] && [ -z "$(ls "$T/state/incoming")" ] && last | grep -q "^failed"'

release yes; box 7; ( mkdir -p "$T/state"; exec 8>"$T/state/lock"; flock 8; run )
check "a second update at the same time steps aside"       '[ "$(cat "$T/rc")" = 75 ] && grep -q "^# build 7" "$T/opt/castled"'
check "and its request is gone, so it is not started again" '[ ! -e "$T/update-now" ]'

release yes; box 7; rm -f "$T/update-now"; mkdir "$T/update-now"; run
check "a request that is a folder is removed all the same" '[ ! -e "$T/update-now" ] && grep -q "^# build 9" "$T/opt/castled"'

release yes; box 7; echo 2 > "$T/verify"; run
check "a castled with no releases key installs nothing"    '[ "$(cat "$T/rc")" = 1 ] && grep -q "^# build 7" "$T/opt/castled" && grep -q "no releases key" "$T/out"'

release yes; box 7; rm "$T/release/SHA256SUMS.sig"; run
check "a build with no signature is not installed"         '[ "$(cat "$T/rc")" = 1 ] && grep -q "^# build 7" "$T/opt/castled" && grep -q "is not signed" "$T/out" && [ ! -e "$T/verified-as" ]'

release yes; box 7; ( cd "$T/release" && sha256sum castled > SHA256SUMS && echo "tag: box-9" >> SHA256SUMS ); run
check "a signed list that leaves a file out is refused"    '[ "$(cat "$T/rc")" = 1 ] && grep -q "^# build 7" "$T/opt/castled" && grep -q "does not match its signed list" "$T/out"'

release yes; box 7; echo "not a tar" > "$T/release/web.tgz"; ( cd "$T/release" && sha256sum castled web.tgz > SHA256SUMS && echo "tag: box-9" >> SHA256SUMS ); run
check "a web app that will not unpack changes nothing"     '[ "$(cat "$T/rc")" = 1 ] && grep -q "^# build 7" "$T/opt/castled" && grep -q "old app" "$T/opt/web/index.html" && last | grep -q "nothing changed"'
check "and does not wait there in the way of later builds" '[ -z "$(ls "$T/state/incoming")" ] && grep -qx box-9 "$T/state/castle-refused"'

release yes; box 7; : > "$T/restart-fails"; run
check "an old process still answering does not prove a new build" '[ "$(cat "$T/rc")" = 1 ] && grep -q "^# build 7" "$T/opt/castled" && grep -q "old app" "$T/opt/web/index.html"'
check "and the new build is not blamed when the old one will not start either" '[ ! -e "$T/state/castle-refused" ] && [ ! -e "$T/state/castle-changed" ]'

# An install cut short: the new build is in place and unproven, and it still waits.
release no; box 7; cp "$T/opt/castled" "$T/opt/castled.prev"; cp "$T/release/castled" "$T/opt/castled"; mkdir -p "$T/state/incoming"; : > "$T/state/castle-changed"
cp "$T/release/castled" "$T/release/web.tgz" "$T/release/SHA256SUMS" "$T/state/incoming/"; run
check "an install cut short never loses the build from before" '[ "$(cat "$T/rc")" = 1 ] && grep -q "^# build 7" "$T/opt/castled" && grep -q "^# build 7" "$T/opt/castled.prev"'

release yes; box 7; run; castled "$T/opt/castled" 0 yes; echo '[{"tag_name":"box-8","draft":false,"prerelease":false}]' > "$T/releases.json"; : > "$T/update-now"; run
check "root remembers the build it kept, whatever Castle says" '[ "$(cat "$T/state/castle-build")" = 9 ] && [ "$(cat "$T/rc")" = 0 ] && last | grep -q "nothing newer"'

[ "$fails" = 0 ] && echo "all passed" || echo "$fails failed"
exit "$fails"
