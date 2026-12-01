#!/usr/bin/env bash
# network.sh -- every network interface: up or down, its addresses, its speed. Read-only.
set -u
printf 'INTERFACE\tSTATE\tADDRESSES\tMAC\tMTU\tSPEED\tRECEIVED\tSENT\n'
command -v ip >/dev/null 2>&1 || exit 0
for dir in /sys/class/net/*; do
    name="$(basename "$dir")"
    state="$(cat "$dir/operstate" 2>/dev/null)"
    mac="$(cat "$dir/address" 2>/dev/null)"
    mtu="$(cat "$dir/mtu" 2>/dev/null)"
    speed="$(cat "$dir/speed" 2>/dev/null)"
    case "$speed" in ''|-*) speed='-' ;; *) speed="$speed Mb/s" ;; esac
    rx="$(cat "$dir/statistics/rx_bytes" 2>/dev/null || echo 0)"
    tx="$(cat "$dir/statistics/tx_bytes" 2>/dev/null || echo 0)"
    addrs="$(ip -o addr show dev "$name" 2>/dev/null | awk '{ printf "%s%s", sep, $4; sep = ", " }')"
    printf '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\n' "$name" "${state:--}" "${addrs:--}" "${mac:--}" "${mtu:--}" "$speed" "$rx" "$tx"
done
exit 0
