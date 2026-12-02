#!/usr/bin/env bash
# linux.sh -- what was installed, updated or removed on this Linux machine, who ran
# commands as root, and what is set to start or run on its own, as the machine recorded it.
#
# Read-only: it reads package logs, the journal and system lists and changes nothing.
# castled feeds it to bash on its standard input (castled/src/watch.rs) with
# CASTLE_WATCH_SINCE (ms since 1970; 0 for the first look, which reads 30 days back).
#
# Prints one row per line, cells separated by tabs (watch.rs reads them; times may be a
# timestamp in the log's own words, which watch.rs reads):
#   M  name  system  account
#   E  at  kind  source  what  from  to  how  why  who  where  detail
#   I  type  key  label  value  detail
#   N  note
set -u
export LC_ALL=C
since_ms="${CASTLE_WATCH_SINCE:-0}"
case "$since_ms" in ''|*[!0-9]*) since_ms=0 ;; esac
now_s="$(date +%s)"
if [ "$since_ms" -gt 0 ]; then
    since_s=$(( since_ms / 1000 - 6 * 3600 ))
else
    since_s=$(( now_s - 30 * 86400 ))
fi
since_day="$(date -d "@$since_s" +%Y-%m-%d 2>/dev/null || echo 1970-01-01)"
flat() { tr '\t\r\n' '   '; }

name="$(cat /etc/hostname 2>/dev/null || uname -n)"
system="$( (. /etc/os-release 2>/dev/null && printf '%s' "${PRETTY_NAME:-Linux}") || printf Linux) $(uname -r)"
printf 'M\t%s\t%s\t%s\n' "$(printf '%s' "$name" | flat)" "$(printf '%s' "$system" | flat)" "$(id -un)"
[ "$(id -u)" = 0 ] || printf 'N\tRunning without root: other accounts'"'"' crontabs and sudo rules were not read.\n'

# ---- pacman (Arch, EndeavourOS): every install, upgrade and removal, with the command --
if [ -r /var/log/pacman.log ]; then
    tail -n 50000 /var/log/pacman.log | awk -v day="$since_day" '
        { stamp = substr($1, 2, length($1) - 2) }
        substr(stamp, 1, 10) < day { next }
        $2 == "[PACMAN]" && $3 == "Running" {
            cmd = $0; sub(/^.*\[PACMAN\] Running /, "", cmd); gsub(/\047/, "", cmd); gsub(/\t/, " ", cmd); next
        }
        $2 == "[ALPM]" && ($3 == "installed" || $3 == "upgraded" || $3 == "downgraded" || $3 == "removed" || $3 == "reinstalled") {
            pkg = $4; ver = $0; sub(/^[^(]*\(/, "", ver); sub(/\)[^)]*$/, "", ver)
            from = ""; to = ""
            if ($3 == "upgraded" || $3 == "downgraded") { split(ver, v, " -> "); from = v[1]; to = v[2]; kind = "update" }
            else if ($3 == "removed") { from = ver; kind = "remove" }
            else { to = ver; kind = "install" }
            how = (cmd != "") ? "pacman ran: " cmd : "pacman"
            why = (cmd ~ /-S[a-z]*u/) ? "Part of a whole-system update" : (cmd ~ /-U/ ? "A package file was installed by hand" : (kind == "remove" ? "Removed by name, or it depended on what was" : "Asked for by name, or needed by what was"))
            printf "E\t%s\t%s\tpacman\t%s\t%s\t%s\t%s\t%s\troot\t/var/log/pacman.log\t%s\n", stamp, kind, pkg, from, to, how, why, $3
        }'
fi

# ---- dpkg (Debian, Ubuntu, the Castle container) ----------------------------------------
for log in /var/log/dpkg.log.1 /var/log/dpkg.log; do
    [ -r "$log" ] || continue
    awk -v day="$since_day" '
        $1 < day { next }
        $3 == "install" || $3 == "upgrade" || $3 == "remove" || $3 == "purge" {
            pkg = $4; sub(/:.*/, "", pkg)
            kind = ($3 == "install") ? "install" : (($3 == "upgrade") ? "update" : "remove")
            from = ($5 == "<none>") ? "" : $5; to = ($6 == "<none>") ? "" : $6
            if (kind == "install" && from != "") kind = "update"
            printf "E\t%s %s\t%s\tdpkg\t%s\t%s\t%s\tdpkg (apt or a .deb file) %s\tAsked for by apt or by hand\troot\t%s\t\n", $1, $2, kind, pkg, from, to, $3, FILENAME
        }' "$log"
done

# ---- Commands run as root through sudo -----------------------------------------------------
if command -v journalctl >/dev/null 2>&1; then
    journalctl --no-pager -q -o short-iso _COMM=sudo --since "@$since_s" 2>/dev/null | awk '
        / COMMAND=/ {
            stamp = $1
            line = $0; sub(/^[^:]*sudo\[[0-9]+\]: */, "", line)
            who = line; sub(/ *:.*$/, "", who)
            cmd = line; sub(/^.*COMMAND=/, "", cmd)
            as = "root"; if (match(line, /USER=[^ ;]+/)) as = substr(line, RSTART + 5, RLENGTH - 5)
            where = ""; if (match(line, /PWD=[^;]+/)) where = substr(line, RSTART + 4, RLENGTH - 4)
            gsub(/\t/, " ", cmd); gsub(/ +$/, "", where)
            refused = (line ~ /incorrect password|NOT in sudoers|command not allowed/)
            printf "E\t%s\t%s\tsudo\t%s\t\t\tRan as %s with sudo\t%s\t%s\t%s\t%s\n", stamp, (refused ? "failed" : "admin"), cmd, as, (refused ? "Refused: " line : "Typed by " who " or run by their script"), who, where, line
        }'
else
    printf 'N\tjournalctl is not here, so commands run with sudo were not read.\n'
fi

# ---- What is there now, for castled to compare with the previous look ------------------
if command -v systemctl >/dev/null 2>&1; then
    systemctl list-unit-files --no-legend --no-pager --type=service,timer,socket,path 2>/dev/null |
        awk '$2 == "enabled" || $2 == "enabled-runtime" || $2 == "static" && $1 ~ /\.timer$/ {
            type = ($1 ~ /\.timer$/) ? "task" : "service"
            printf "I\t%s\t%s\t%s\tstarts by itself (%s)\t\n", type, $1, $1, $2 }'
fi
for dir in /etc/systemd/system /etc/systemd/user; do
    [ -d "$dir" ] || continue
    find "$dir" -maxdepth 2 -type f \( -name '*.service' -o -name '*.timer' -o -name '*.socket' -o -name '*.conf' \) -printf 'I\tunitfile\t%p\t%p\t%s bytes, changed %TY-%Tm-%Td %TH:%TM\t\n' 2>/dev/null
done
for file in /etc/crontab /etc/cron.d/* /etc/anacrontab /var/spool/cron/* /var/spool/cron/crontabs/*; do
    [ -f "$file" ] && [ -r "$file" ] || continue
    printf 'I\ttask\t%s\t%s (cron)\t%s\t\n' "$file" "$file" "$(cksum < "$file" | awk '{print "checksum " $1 ", " $2 " bytes"}')"
done
for file in /etc/xdg/autostart/*.desktop; do
    [ -f "$file" ] || continue
    printf 'I\tstartup\t%s\t%s\t%s\t\n' "$file" "$(basename "$file")" "$(grep -m1 '^Exec=' "$file" | cut -d= -f2- | flat)"
done
getent passwd 2>/dev/null | awk -F: '$7 !~ /(nologin|false|sync|shutdown|halt)$/ {
    printf "I\taccount\t%s\t%s\tuid %s, shell %s, home %s\t\n", $1, $1, $3, $7, $6 }'
for file in /etc/sudoers /etc/sudoers.d/*; do
    [ -f "$file" ] && [ -r "$file" ] || continue
    printf 'I\tadmin\t%s\t%s (who may use sudo)\t%s\t\n' "$file" "$file" "$(cksum < "$file" | awk '{print "checksum " $1}')"
done
for home in /root /home/*; do
    keys="$home/.ssh/authorized_keys"
    [ -f "$keys" ] && [ -r "$keys" ] || continue
    printf 'I\tadmin\t%s\t%s (who may sign in with a key)\t%s\t\n' "$keys" "$keys" "$(grep -c . "$keys") keys, $(cksum < "$keys" | awk '{print "checksum " $1}')"
done
