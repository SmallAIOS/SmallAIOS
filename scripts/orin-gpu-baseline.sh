#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# orin-gpu-baseline.sh — step 0 of OpenSpec orin-ga10b-compute-v1: under L4T
# on the Orin, write down how NVIDIA's own driver finds the GPU, and copy its
# firmware files to the SmallAIOS stick.
#
# Usage: sudo bash orin-gpu-baseline.sh <stick>
#
#   <stick>  where the stick is mounted, for example /media/you/SMALLAIOS
#
# Needs no network. Reads, and writes only to <stick>/gpu. Changes no setting,
# starts no service, installs nothing. Works without sudo too, but may then
# not see the driver's log and the clocks.
# Needs orin-gpu-firmware.sh and orin-gpu-firmware.list beside it.
#
# For its test: with --recorded <directory> before <stick>, it reads a copy of
# the system's files there, and `commands/<name>` instead of running a command.

set -uo pipefail
export LC_ALL=C

root='' recorded=
if [ "${1:-}" = --recorded ] && [ $# -eq 3 ]; then
    recorded=$2 root=$2
    shift 2
fi
[ $# -eq 1 ] || { sed -n '/^# Usage/,/^# Needs orin/p' "$0"; exit 2; }
die() { echo "ERROR: $*" >&2; exit 1; }
stick=$(cd -- "$1" 2>/dev/null && pwd) || die "$1 is not a directory. Is the stick mounted?"
here=$(cd -- "$(dirname -- "$0")" && pwd)
if [ -z "$recorded" ] && [ "$(stat -c %d -- "$stick")" = "$(stat -c %d /)" ]; then
    die "$stick is on the board's own disk, not on a stick. Nothing was written"
fi

mkdir -p "$stick/gpu/baseline" || die "cannot write to $stick"
# Never over an older report.
n=1
while [ -e "$stick/gpu/baseline/report-$n.txt" ]; do n=$((n + 1)); done
report=$stick/gpu/baseline/report-$n.txt
: > "$report" || die "cannot write to $stick"

# The stick is mounted below the login name, which is not for the report.
anonymous() {
    local line
    while IFS= read -r line || [ -n "$line" ]; do
        line=${line//"$stick"/<stick>}
        printf '%s\n' "${line//"$here"/<scripts>}"
    done
}

title() { printf '\n== %s\n' "$*" >> "$report"; }

# run <name> <command>...   Its output. No host or user name is asked for.
run() {
    local name=$1
    shift
    if [ -n "$recorded" ]; then
        cat -- "$root/commands/$name" 2>/dev/null
    else
        timeout 20 "$@" 2>/dev/null
    fi
}

# show <file>...   Name and content of each that can be read.
show() {
    local file value
    for file in "$@"; do
        [ -f "$file" ] && [ -r "$file" ] || continue
        value=$(timeout 5 head -c 4096 -- "$file" 2>/dev/null | tr '\0\n' '  ')
        printf '%s: %s\n' "${file#"$root"}" "$value" >> "$report"
    done
}

title "L4T release"
show "$root/etc/nv_tegra_release"
run packages dpkg-query -W 'nvidia-l4t-core' 'nvidia-l4t-firmware' 'nvidia-l4t-kernel' >> "$report"
run kernel uname -srvm >> "$report"

title "Board"
show "$root/proc/device-tree/model" "$root/proc/device-tree/compatible"

title "GPC and TPC layout"
show "$root"/sys/devices/platform/*17000000.gpu/*_mask "$root"/sys/devices/platform/*/17000000.gpu/*_mask

title "GPU rates, Hz"
for name in governor cur_freq min_freq max_freq available_frequencies; do
    show "$root"/sys/class/devfreq/*17000000.gpu/$name
done

title "Clocks as the power controller reports them"
for clock in gpusys gpc0clk gpc1clk fuse emc; do
    show "$root/sys/kernel/debug/bpmp/debug/clk/$clock"/{state,rate}
done

title "Driver log"
log=$(run dmesg dmesg | grep -iE 'nvgpu|gk20a|ga10b|17000000\.gpu')
if [ -n "$log" ]; then
    printf '%s\n' "$log" | tail -n 500 >> "$report"
else
    echo "none found, or not permitted without sudo" >> "$report"
fi

echo "Report: $report"
missing=0
for wanted in 'nv_tegra_release: ' '_mask: ' 'cur_freq: '; do
    grep -qF -- "$wanted" "$report" || { echo "NOT FOUND: ${wanted%: }"; missing=1; }
done

title "Firmware"
bash "$here/orin-gpu-firmware.sh" "$root/lib/firmware/nvidia/ga10b" "$stick" 2>&1 |
    anonymous | tee -a "$report"
firmware=${PIPESTATUS[0]}
sync -f "$stick"
[ "$firmware" = 0 ] || die "no firmware was copied; the report is written"
[ $missing = 0 ] || echo "Some facts are missing, see above. The rest is in the report"
echo "Done. Unmount the stick before pulling it out: umount '$stick'"
