#!/usr/bin/env bash
# sensors.sh -- temperatures, fans and voltages the kernel reports. Read-only.
set -u
printf 'CHIP\tSENSOR\tREADING\n'
for mon in /sys/class/hwmon/hwmon*; do
    [ -d "$mon" ] || continue
    chip="$(cat "$mon/name" 2>/dev/null || basename "$mon")"
    for input in "$mon"/temp*_input "$mon"/fan*_input "$mon"/in*_input "$mon"/power*_average; do
        [ -r "$input" ] || continue
        base="${input%_input}"; base="${base%_average}"
        label="$(cat "${base}_label" 2>/dev/null || basename "$base")"
        value="$(cat "$input" 2>/dev/null)" || continue
        case "$(basename "$input")" in
            temp*) reading="$(awk -v v="$value" 'BEGIN { printf "%.1f °C", v / 1000 }')" ;;
            fan*) reading="$value RPM" ;;
            in*) reading="$(awk -v v="$value" 'BEGIN { printf "%.3f V", v / 1000 }')" ;;
            power*) reading="$(awk -v v="$value" 'BEGIN { printf "%.1f W", v / 1000000 }')" ;;
        esac
        printf '%s\t%s\t%s\n' "$chip" "$label" "$reading"
    done
done
exit 0
