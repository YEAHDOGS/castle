#!/usr/bin/env bash
# hardware.sh -- the parts of the machine: board, processor, memory, every PCI and USB
# device. Read-only. (Memory sticks and serial numbers need root and are left out.)
set -u
printf 'KIND\tNAME\tDETAIL\n'
dmi() { cat "/sys/class/dmi/id/$1" 2>/dev/null | tr -s ' '; }
row() { printf '%s\t%s\t%s\n' "$1" "$(printf '%s' "$2" | tr '\t\n' '  ')" "$(printf '%s' "${3:--}" | tr '\t\n' '  ')"; }

[ -n "$(dmi sys_vendor)" ] && row 'Machine' "$(dmi sys_vendor) $(dmi product_name)" "$(dmi product_version)"
[ -n "$(dmi board_name)" ] && row 'Motherboard' "$(dmi board_vendor) $(dmi board_name)" "$(dmi board_version)"
[ -n "$(dmi bios_version)" ] && row 'Firmware' "$(dmi bios_vendor) $(dmi bios_version)" "dated $(dmi bios_date)"

if command -v lscpu >/dev/null 2>&1; then
    model="$(lscpu | sed -n 's/^Model name:[[:space:]]*//p' | head -1)"
    max="$(lscpu | sed -n 's/^CPU max MHz:[[:space:]]*//p' | head -1)"
    l3="$(lscpu | sed -n 's/^L3 cache:[[:space:]]*//p' | head -1)"
    row 'Processor' "$model" "$(nproc) threads${max:+, up to ${max%.*} MHz}${l3:+, L3 $l3}"
fi
row 'Memory' "$(awk '/^MemTotal:/ { printf "%.1f GiB", $2 / 1048576 }' /proc/meminfo)" "$(awk '/^SwapTotal:/ { printf "swap %.1f GiB", $2 / 1048576 }' /proc/meminfo)"

if command -v lspci >/dev/null 2>&1; then
    # -vmm: blocks of "Key:<tab>value" lines, a blank line between devices.
    lspci -vmm 2>/dev/null | awk -F'\t' -v OFS='\t' '
        $1 == "Slot:" { slot = $2 }
        $1 == "Class:" { class = $2 }
        $1 == "Vendor:" { vendor = $2 }
        $1 == "Device:" { device = $2 }
        $0 == "" { if (slot != "") print "PCI: " class, vendor " " device, "slot " slot; slot = class = vendor = device = "" }
        END { if (slot != "") print "PCI: " class, vendor " " device, "slot " slot }'
fi
if command -v lsusb >/dev/null 2>&1; then
    lsusb 2>/dev/null | awk -v OFS='\t' '{
        name = ""; for (i = 7; i <= NF; i++) name = name (i > 7 ? " " : "") $i
        if (name == "") name = "Unnamed device"
        print "USB", name, "bus " $2 ", device " substr($4, 1, length($4) - 1) ", id " $6
    }'
fi
for card in /sys/class/drm/card[0-9]; do
    [ -r "$card/device/mem_info_vram_total" ] || continue
    vram="$(awk '{ printf "%.1f GiB", $1 / 1073741824 }' "$card/device/mem_info_vram_total")"
    row 'Graphics memory' "$(basename "$card")" "$vram"
done
exit 0
