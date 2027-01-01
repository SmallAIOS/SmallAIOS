#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# check-pcie-probe-image.sh — check that the normal Orin image holds nothing
# of the PCIe probe, and that the probe image holds it all (OpenSpec
# orin-ethernet-rtl8168-v1, task 2.6).
#
# Usage: check-pcie-probe-image.sh <normal.efi> <normal.map> <probe.efi> <probe.map>
#
# The maps come from the linker: build with `-C link-arg=/MAP:<file>`. Each
# search must find something in the probe image, or it shows nothing.

set -uo pipefail

[ $# -eq 4 ] || { sed -n '/^# Usage/,/^$/p' "$0"; exit 2; }

failed=0
check() { # <what> <normal file> <probe file> <pattern>
    local normal probe
    # Texts lie end to end in an image, so split at anything unprintable.
    normal=$(tr -c '[:print:]' '\n' < "$2" | grep -cE -- "$4")
    probe=$(tr -c '[:print:]' '\n' < "$3" | grep -cE -- "$4")
    if [ "$probe" -eq 0 ]; then
        echo "FAIL: $1: not in the probe image either, so this shows nothing"
    elif [ "$normal" -ne 0 ]; then
        echo "FAIL: $1: found in the normal image"
        tr -c '[:print:]' '\n' < "$2" | grep -E -m3 -- "$4" | cut -c1-160
    else
        echo "ok    $1 (probe image: $probe)"
        return
    fi
    failed=1
}

check "probe functions"       "$2" "$4" '10pcie_probe|pcie_probe::'
check "marked read"           "$2" "$4" 'marked_read'
check "questions to UEFI"     "$2" "$4" '13pcie_firmware|pcie_firmware::'
check "configuration reader"  "$2" "$4" '8tegra234.*4pcie|tegra234::pcie'
check "probe messages"        "$1" "$3" '\[pcie\]|PROBE BUILD'

[ $failed = 0 ] || exit 1
echo "PASS: nothing of the PCIe probe in the normal image"
