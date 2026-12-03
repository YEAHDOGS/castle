#!/usr/bin/env bash
# Tests castle-phones (the script behind castle-phones.service) with stand-ins for adb and
# gnirehtet, so it runs anywhere with bash and python3 and touches no phone:
#   bash os/tools/castle/box/tests/test-castle-phones.sh
set -u
here=$(cd "$(dirname "$0")" && pwd)
script=$here/../castle-phones
work=$(mktemp -d); trap 'pkill -P $$ 2>/dev/null; rm -rf "$work"' EXIT
fails=0
check() { if eval "$2"; then echo "ok    $1"; else echo "FAIL  $1"; fails=$((fails+1)); fi; }
port() { python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])'; }
listening() { (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null; }

# A stand-in adb: listens on the port it is given (-L tcp:PORT) until it is killed.
cat > "$work/adb" <<'FAKE'
#!/usr/bin/env bash
p=${2#tcp:}; echo "$$" > "$FAKE_DIR/adb.pid"
exec python3 -c 'import socket,sys,time
s=socket.socket(); s.setsockopt(socket.SOL_SOCKET,socket.SO_REUSEADDR,1); s.bind(("127.0.0.1",int(sys.argv[1]))); s.listen(8)
while True: time.sleep(1)' "$p"
FAKE
# A stand-in adb that never listens.
printf '#!/usr/bin/env bash\nsleep 60\n' > "$work/adb-deaf"
# A stand-in relay: notes that it started (and that adb was already answering), then waits.
mkdir -p "$work/tether"
cat > "$work/tether/gnirehtet" <<'FAKE'
#!/usr/bin/env bash
echo "$$" > "$FAKE_DIR/tether.pid"
(exec 3<>"/dev/tcp/127.0.0.1/$CASTLE_PHONES_ADB_PORT") 2>/dev/null && echo yes > "$FAKE_DIR/adb-was-up" || echo no > "$FAKE_DIR/adb-was-up"
echo "$1" > "$FAKE_DIR/tether.arg"
exec sleep 60
FAKE
chmod +x "$work/adb" "$work/adb-deaf" "$work/tether/gnirehtet"

run() { # run <adb> <tether dir>: starts castle-phones in the background, sets $pid and $p
  p=$(port); rm -f "$work"/*.pid "$work"/adb-was-up "$work"/tether.arg
  FAKE_DIR=$work CASTLE_PHONES_ADB=$1 CASTLE_PHONES_ADB_PORT=$p CASTLE_PHONES_TETHER=$2 CASTLE_PHONES_TETHER_USER=$(id -un) \
    CASTLE_PHONES_ADB_HOME=$work CASTLE_PHONES_TETHER_HOME=$work CASTLE_PHONES_ADB_TRIES=${CASTLE_PHONES_ADB_TRIES:-100} bash "$script" >"$work/out" 2>&1 &
  pid=$!
}
wait_for() { for _ in $(seq 1 60); do eval "$1" && return 0; sleep 0.1; done; return 1; }

# 1. Both run, the relay only after adb answers, and it is started with "autorun".
run "$work/adb" "$work/tether"
check "adb is started and answers" 'wait_for "listening $p"'
check "the relay is started" 'wait_for "[ -f $work/tether.pid ]"'
check "the relay starts only once adb answers" '[ "$(cat "$work/adb-was-up" 2>/dev/null)" = yes ]'
check "the relay is told to keep running for every phone (autorun)" '[ "$(cat "$work/tether.arg" 2>/dev/null)" = autorun ]'
check "the service keeps running while both run" 'sleep 0.5; kill -0 $pid 2>/dev/null'

# 2. The relay stops: the service stops (so systemd restarts both) and takes adb with it.
kill "$(cat "$work/tether.pid")"
check "when the relay stops, the service stops with an error" 'wait_for "! kill -0 $pid 2>/dev/null"; wait $pid; [ $? = 1 ]'
check "and adb is stopped too" 'wait_for "! listening $p"'

# 3. adb stops: the same, the other way round.
run "$work/adb" "$work/tether"; wait_for "[ -f $work/tether.pid ]"
kill "$(cat "$work/adb.pid")"
check "when adb stops, the service stops with an error" 'wait_for "! kill -0 $pid 2>/dev/null"; wait $pid; [ $? = 1 ]'
check "and the relay is stopped too" 'wait_for "! kill -0 $(cat "$work/tether.pid") 2>/dev/null"'

# 4. A stop from systemd (TERM) stops both and is not an error.
run "$work/adb" "$work/tether"; wait_for "[ -f $work/tether.pid ]"
kill -TERM $pid
check "a stop request ends the service cleanly" 'wait_for "! kill -0 $pid 2>/dev/null"; wait $pid; [ $? = 0 ]'
check "and leaves nothing running" 'wait_for "! listening $p" && ! kill -0 "$(cat "$work/tether.pid")" 2>/dev/null'

# 5. No relay installed: adb alone, and the service stays up.
run "$work/adb" "$work/no-such-folder"
check "with no relay installed, adb still runs" 'wait_for "listening $p" && sleep 0.5 && kill -0 $pid 2>/dev/null'
check "and it says docked phones get no internet" 'grep -q "no phone relay here" "$work/out"'
kill -TERM $pid; wait $pid 2>/dev/null

# 6. adb never answers: the relay is not started and the service gives up.
CASTLE_PHONES_ADB_TRIES=10 run "$work/adb-deaf" "$work/tether"
check "an adb that never answers stops the service with an error" 'wait_for "! kill -0 $pid 2>/dev/null" && { wait $pid; [ $? = 1 ]; }' 
check "and the relay was never started" '[ ! -f "$work/tether.pid" ]'

echo; [ "$fails" = 0 ] && echo "all passed" || echo "$fails failed"
[ "$fails" = 0 ]
