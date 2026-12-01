#!/usr/bin/env bash
# services.sh -- every service, socket, timer, path and mount systemd knows: installed or
# not running, whether it starts with the box, and what it is doing now. Read-only.
set -u
printf 'UNIT\tKIND\tSTARTS WITH BOX\tNOW\tSTATE\tWHAT IT IS\n'
command -v systemctl >/dev/null 2>&1 || { printf -- '-\t-\t-\t-\t-\tThis box does not use systemd\n'; exit 0; }
types='service,socket,timer,path,mount'

joined="$(
    {
        systemctl list-unit-files --type="$types" --no-legend --no-pager 2>/dev/null |
            awk -v OFS='\t' '{ print "F", $1, $2 }'
        systemctl list-units --all --type="$types" --no-legend --no-pager --plain 2>/dev/null |
            awk -v OFS='\t' '{ d = ""; for (i = 5; i <= NF; i++) d = d (i > 5 ? " " : "") $i; print "U", $1, $3, $4, d }'
    } | awk -F'\t' -v OFS='\t' '
        $1 == "F" { file[$2] = $3; seen[$2] = 1 }
        $1 == "U" { act[$2] = $3; st[$2] = $4; desc[$2] = $5; seen[$2] = 1 }
        END {
            for (u in seen) {
                kind = u; sub(/.*\./, "", kind)
                print u, kind, (u in file ? file[u] : "-"), (u in act ? act[u] : "inactive"), (u in st ? st[u] : "dead"), desc[u]
            }
        }'
)"

# Units that are installed but not loaded have no description in the lists above: ask
# systemd for all of them in one go (templates such as getty@.service cannot be asked).
missing="$(printf '%s\n' "$joined" | awk -F'\t' '$6 == "" && $1 !~ /@\./ { print $1 }')"
if [ -n "$missing" ]; then
    # shellcheck disable=SC2086
    about="$(systemctl show --property=Id,Description -- $missing 2>/dev/null |
        awk -F= -v OFS='\t' '$1 == "Id" { id = $2 } $1 == "Description" { print id, substr($0, 13) }')"
else
    about=''
fi

{ printf '%s\n' "$about" | sed 's/^/D\t/'; printf '%s\n' "$joined" | sed 's/^/R\t/'; } |
    awk -F'\t' -v OFS='\t' '
        $1 == "D" { d[$2] = $3; next }
        $1 == "R" && $2 != "" {
            desc = $7; if (desc == "" && ($2 in d)) desc = d[$2]
            if (desc == "") desc = "-"
            print $2, $3, $4, $5, $6, desc
        }' | sort -f
exit 0
