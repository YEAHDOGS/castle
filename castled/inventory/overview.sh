#!/usr/bin/env bash
# overview.sh -- the machine at a glance: what it is, what it runs, how it is doing.
# Read-only. Output: a header line, then one tab-separated FIELD / VALUE row each.
set -u
row() { [ -n "${2:-}" ] && printf '%s\t%s\n' "$1" "$(printf '%s' "$2" | tr '\t\n' '  ')"; }
dmi() { cat "/sys/class/dmi/id/$1" 2>/dev/null | tr -s ' '; }
printf 'FIELD\tVALUE\n'

row 'Name' "$(cat /proc/sys/kernel/hostname 2>/dev/null)"
if [ -r /etc/os-release ]; then
    row 'System' "$(. /etc/os-release; printf '%s' "${PRETTY_NAME:-$NAME}")"
fi
row 'Kernel' "$(uname -sr 2>/dev/null)"
row 'Architecture' "$(uname -m 2>/dev/null)"
row 'Up since' "$(uptime -s 2>/dev/null)"
row 'Up for' "$(uptime -p 2>/dev/null | sed 's/^up //')"
read -r l1 l5 l15 procs _ < /proc/loadavg 2>/dev/null && row 'Load (1, 5, 15 min)' "$l1, $l5, $l15 (running/all: $procs)"

if command -v lscpu >/dev/null 2>&1; then
    row 'Processor' "$(lscpu 2>/dev/null | sed -n 's/^Model name:[[:space:]]*//p' | head -1)"
    cores="$(lscpu -p=core 2>/dev/null | grep -v '^#' | sort -u | wc -l)"
    threads="$(nproc 2>/dev/null)"
    row 'Cores / threads' "$cores / $threads"
    row 'Virtualisation' "$(lscpu 2>/dev/null | sed -n 's/^Virtualization:[[:space:]]*//p' | head -1)"
fi
mem() { awk -v k="$1" '$1 == k":" { printf "%.1f GiB", $2 / 1048576 }' /proc/meminfo 2>/dev/null; }
row 'Memory' "$(mem MemTotal) total, $(mem MemAvailable) free to use"
row 'Swap' "$(mem SwapTotal) total, $(mem SwapFree) free"
if command -v lspci >/dev/null 2>&1; then
    row 'Graphics' "$(lspci -vmm 2>/dev/null | awk -F'\t' '
        function out() { if (c ~ /VGA|3D|Display/) { printf "%s%s %s", sep, v, d; sep = "; " } c = v = d = "" }
        $1 == "Class:" { c = $2 } $1 == "Vendor:" { v = $2 } $1 == "Device:" { d = $2 }
        $0 == "" { out() } END { out() }')"
fi
board="$(dmi board_vendor) $(dmi board_name)"
row 'Motherboard' "$(printf '%s' "$board" | sed 's/^ *//; s/ *$//')"
row 'Firmware' "$(printf '%s %s (%s)' "$(dmi bios_vendor)" "$(dmi bios_version)" "$(dmi bios_date)" | sed 's/^ *//')"

if command -v timedatectl >/dev/null 2>&1; then
    row 'Time zone' "$(timedatectl show -p Timezone --value 2>/dev/null)"
    row 'Clock synchronised' "$(timedatectl show -p NTPSynchronized --value 2>/dev/null)"
fi

if command -v pacman >/dev/null 2>&1; then
    all="$(pacman -Qq 2>/dev/null | wc -l)"
    chosen="$(pacman -Qqe 2>/dev/null | wc -l)"
    foreign="$(pacman -Qqm 2>/dev/null | wc -l)"
    row 'Packages' "$all installed ($chosen chosen, $((all - chosen)) needed by others, $foreign not from a repository)"
    last="$(grep -a 'starting full system upgrade' /var/log/pacman.log 2>/dev/null | tail -1 | sed 's/^\[\([^]]*\)\].*/\1/')"
    row 'Last full update' "$last"
elif command -v dpkg-query >/dev/null 2>&1; then
    row 'Packages' "$(dpkg-query -f '.\n' -W 2>/dev/null | wc -l) installed"
elif command -v rpm >/dev/null 2>&1; then
    row 'Packages' "$(rpm -qa 2>/dev/null | wc -l) installed"
fi

if command -v systemctl >/dev/null 2>&1; then
    installed="$(systemctl list-unit-files --type=service --no-legend --no-pager 2>/dev/null | wc -l)"
    running="$(systemctl list-units --type=service --state=running --no-legend --no-pager 2>/dev/null | wc -l)"
    failed="$(systemctl list-units --state=failed --no-legend --no-pager 2>/dev/null | wc -l)"
    row 'Services' "$running running of $installed installed, $failed failed"
    row 'Starts into' "$(systemctl get-default 2>/dev/null)"
    row 'System state' "$(systemctl is-system-running 2>/dev/null)"
fi

if command -v ip >/dev/null 2>&1; then
    row 'Addresses' "$(ip -o addr show scope global 2>/dev/null | awk '{ printf "%s%s %s", sep, $2, $4; sep = ", " }')"
    row 'Gateway' "$(ip route show default 2>/dev/null | awk '{ print $3 " via " $5; exit }')"
fi
dns="$(awk '/^nameserver/ { printf "%s%s", sep, $2; sep = ", " }' /etc/resolv.conf 2>/dev/null)"
row 'DNS servers' "$dns"
if command -v firewall-cmd >/dev/null 2>&1; then
    row 'Firewall zone' "$(firewall-cmd --get-default-zone 2>/dev/null)"
fi

row 'Root disk' "$(df -h / 2>/dev/null | awk 'NR == 2 { print $3 " used of " $2 " (" $5 "), " $4 " free" }')"
row 'Accounts signed in' "$(who 2>/dev/null | wc -l)"
row 'Boot options' "$(cat /proc/cmdline 2>/dev/null)"
exit 0
