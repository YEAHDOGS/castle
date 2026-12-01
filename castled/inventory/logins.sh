#!/usr/bin/env bash
# logins.sh -- who is signed in to the box now, and the last 200 sign-ins and restarts
# the system recorded (wtmp). Read-only.
set -u
printf 'ACCOUNT\tTERMINAL\tFROM\tSIGNED IN\tUNTIL\n'
if command -v who >/dev/null 2>&1; then
    who --ips 2>/dev/null | awk -v OFS='\t' '{ from = ($5 != "") ? $5 : "this machine"; gsub(/[()]/, "", from); print $1, $2, from, $3 " " $4, "signed in now" }'
fi
if command -v last >/dev/null 2>&1; then
    last -i -w --time-format iso -n 200 2>/dev/null | awk -v OFS='\t' '
        NF < 4 || $1 == "wtmp" { next }
        {
            # A restart reads "reboot system boot <kernel or 0.0.0.0> <when> ...": one more word.
            first = ($1 == "reboot") ? 6 : 5
            rest = ""; for (i = first; i <= NF; i++) rest = rest (i > first ? " " : "") $i
            sub(/^- /, "", rest)
            if ($1 == "reboot") { print "(restart)", "-", "-", $5, rest; next }
            from = ($3 == "0.0.0.0") ? "this machine" : $3
            print $1, $2, from, $4, rest
        }'
fi
exit 0
