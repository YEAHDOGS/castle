#!/usr/bin/env bash
# problems.sh -- what is wrong right now: failed services, and errors the system logged
# since it started (when Castle may read the journal). Read-only.
set -u
printf 'WHEN\tSOURCE\tWHAT\n'
if command -v systemctl >/dev/null 2>&1; then
    systemctl list-units --state=failed --no-legend --no-pager --plain 2>/dev/null |
        awk -v OFS='\t' '{ d = ""; for (i = 5; i <= NF; i++) d = d (i > 5 ? " " : "") $i; print "now", $1, "failed: " d }'
fi
if command -v journalctl >/dev/null 2>&1; then
    out="$(journalctl -b -p err --no-pager -o short-iso -n 300 -q 2>/dev/null)"
    if [ -n "$out" ]; then
        printf '%s\n' "$out" | awk -v OFS='\t' '{
            when = $1; src = $3; sub(/\[[0-9]+\]:$/, "", src); sub(/:$/, "", src)
            msg = ""; for (i = 4; i <= NF; i++) msg = msg (i > 4 ? " " : "") $i
            print when, src, msg
        }' | sort -r
    elif ! journalctl -n 1 -q --no-pager >/dev/null 2>&1 || [ -z "$(journalctl -n 1 -q --no-pager 2>/dev/null)" ]; then
        printf 'now\tjournal\tCastle may not read the system journal on this box, so logged errors are not shown\n'
    fi
fi
exit 0
