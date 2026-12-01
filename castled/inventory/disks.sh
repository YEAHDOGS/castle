#!/usr/bin/env bash
# disks.sh -- every disk and partition, how full each mounted one is, and how it is
# connected. Read-only. SIZE, USED and FREE are in bytes.
set -u
printf 'DEVICE\tKIND\tSIZE\tUSED\tFREE\tFILESYSTEM\tLABEL\tMOUNTED AT\tMODEL\tCONNECTION\tREAD ONLY\n'
command -v lsblk >/dev/null 2>&1 || exit 0

# Usage of everything mounted, by mount point.
usage="$(df -B1 --output=target,used,avail 2>/dev/null | awk 'NR > 1 { print $1 "\t" $2 "\t" $3 }')"

lsblk -b -P -o NAME,TYPE,SIZE,FSTYPE,LABEL,MOUNTPOINT,MODEL,TRAN,RO 2>/dev/null |
    while IFS= read -r line; do
        NAME='' TYPE='' SIZE='' FSTYPE='' LABEL='' MOUNTPOINT='' MODEL='' TRAN='' RO=''
        eval "$line" 2>/dev/null || continue
        used='' free=''
        if [ -n "$MOUNTPOINT" ]; then
            used="$(printf '%s\n' "$usage" | awk -F'\t' -v m="$MOUNTPOINT" '$1 == m { print $2; exit }')"
            free="$(printf '%s\n' "$usage" | awk -F'\t' -v m="$MOUNTPOINT" '$1 == m { print $3; exit }')"
        fi
        ro=no; [ "$RO" = 1 ] && ro=yes
        printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' \
            "$NAME" "$TYPE" "${SIZE:-0}" "${used:--}" "${free:--}" "${FSTYPE:--}" "${LABEL:--}" \
            "${MOUNTPOINT:--}" "${MODEL:--}" "${TRAN:--}" "$ro"
    done
exit 0
