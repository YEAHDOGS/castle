#!/usr/bin/env bash
# packages.sh -- every installed package: version, why it is there, size, when it came.
# Read-only. Reads pacman's own database files directly (fast, and exact numbers);
# falls back to dpkg or rpm on other systems. SIZE is in bytes, INSTALLED is a date.
set -u
printf 'PACKAGE\tVERSION\tWHY\tFROM\tSIZE\tINSTALLED\tWHAT IT IS\n'

if [ -d /var/lib/pacman/local ] && command -v pacman >/dev/null 2>&1; then
    # Packages no repository knows about (built here, or from the AUR).
    foreign="$(pacman -Qqm 2>/dev/null | tr '\n' ' ')"
    for desc in /var/lib/pacman/local/*/desc; do
        [ -r "$desc" ] && cat "$desc"
        printf '\n%%END%%\n'
    done | awk -v OFS='\t' -v foreign=" $foreign " '
        $0 == "%END%" {
            if (name != "") {
                why = (reason == "1") ? "needed by another" : "chosen"
                from = index(foreign, " " name " ") ? "not from a repository" : "repository"
                when = (date != "") ? strftime("%Y-%m-%d %H:%M", date) : "-"
                gsub(/\t/, " ", desc)
                print name, ver, why, from, (size != "" ? size : 0), when, desc
            }
            name = ver = desc = size = date = reason = key = ""
            next
        }
        /^%[A-Z0-9]+%$/ { key = $0; next }
        $0 == "" { key = ""; next }
        key == "%NAME%" { name = $0 }
        key == "%VERSION%" { ver = $0 }
        key == "%DESC%" { desc = $0 }
        key == "%SIZE%" { size = $0 }
        key == "%INSTALLDATE%" { date = $0 }
        key == "%REASON%" { reason = $0 }' | sort -f
elif command -v dpkg-query >/dev/null 2>&1; then
    dpkg-query -W -f='${Package}\t${Version}\t${Status}\t${Installed-Size}\t${binary:Summary}\n' 2>/dev/null |
        awk -F'\t' -v OFS='\t' '$3 ~ /installed/ { print $1, $2, "-", "repository", $4 * 1024, "-", $5 }' | sort -f
elif command -v rpm >/dev/null 2>&1; then
    rpm -qa --qf '%{NAME}\t%{VERSION}-%{RELEASE}\t-\trepository\t%{SIZE}\t%{INSTALLTIME:date}\t%{SUMMARY}\n' 2>/dev/null | sort -f
else
    printf -- '-\t-\t-\t-\t0\t-\tNo package manager this knows how to read\n'
fi
exit 0
