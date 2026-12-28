#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# check-contained-image.sh — check that a kernel built with the `contained`
# feature holds no code for the board's fan, power controller, power switch or
# screen (OpenSpec orin-thermal-fan-v1, task 7.2; boot-splash-branding-v1).
#
# Usage: check-contained-image.sh <contained.efi> <contained.map> <normal.efi> <normal.map>
#
# The maps come from the linker: build with `-C link-arg=/MAP:<file>`. The
# normal image shows that each search can find something: a pattern that is
# not in there either proves nothing and fails the check.

set -uo pipefail

[ $# -eq 4 ] || { sed -n '/^# Usage/,/^$/p' "$0"; exit 2; }
objdump=$(find "$(rustc --print sysroot)" -name llvm-objdump | head -1)
[ -x "$objdump" ] || { echo "FAIL: no llvm-objdump; add the llvm-tools component"; exit 1; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
for which in contained normal; do
    "$objdump" -d "$1" > "$work/$which.code" || exit 1
    # Texts lie end to end in the file, so split at anything unprintable.
    tr -c '[:print:]' '\n' < "$1" > "$work/$which.text"
    cp "$2" "$work/$which.map" || exit 1
    shift 2
done

failed=0
check() { # <what> <code|text|map> <pattern>
    local ours normal
    ours=$(grep -acE -- "$3" "$work/contained.$2")
    normal=$(grep -acE -- "$3" "$work/normal.$2")
    if [ "$normal" -eq 0 ]; then
        echo "FAIL: $1: not in the normal image either, so this shows nothing"
    elif [ "$ours" -ne 0 ]; then
        echo "FAIL: $1: found in the contained image"
        grep -aE -m3 -- "$3" "$work/contained.$2" | cut -c1-160
    else
        echo "ok    $1 (normal image: $normal)"
        return
    fi
    failed=1
}

check "firmware calls"                    code $'\t(smc|hvc)\t'
check "fan register address"              code '#0x32a0000\b'
check "power controller memory address"   code '#0x4007[01]?0{3,4}\b'
check "fan speed signal address"          code '#0x39c0000\b'
check "power controller functions"        map  '8tegra234.*4bpmp|tegra234::bpmp'
check "fan functions"                     map  '8tegra234.*(3fan|4tach)|tegra234::(fan|tach)'
check "cooling and temperature functions" map  'aarch64(7cooling|4heat|8one_page)|aarch64::(cooling|heat|one_page)'
check "boot screen functions"             map  '11boot_screen|boot_screen::|10live_panel|live_panel::'
check "power-off functions"               map  'psci_system_off|power_off'
check "power-off messages"                text 'SYSTEM_OFF|Switching off'
check "fan messages"                      text 'Full speed'
check "device tree names"                 text 'nvidia,tegra234-bpmp|pwm-fan|tachometer'

[ $failed = 0 ] || exit 1
echo "PASS: no fan, power controller, power-off or boot screen code in the contained image"
