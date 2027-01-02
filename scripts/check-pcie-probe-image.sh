#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# check-pcie-probe-image.sh — check that the normal Orin image holds nothing
# of the PCIe probe, and that the probe image holds it all; and that neither
# holds anything of what keeps the port on (OpenSpec orin-ethernet-rtl8168-v1,
# tasks 2.6 and 2.10).
#
# Usage: check-pcie-probe-image.sh <normal.efi> <normal.map> <probe.efi> <probe.map>
#                                  [<watch.efi> <watch.map> <keep.efi> <keep.map>
#                                   [<net.efi> <net.map>]]
#
# The maps come from the linker: build with `-C link-arg=/MAP:<file>`. Each
# search must find something in the image that should have it, or it shows
# nothing.

set -uo pipefail

[ $# -eq 4 ] || [ $# -eq 8 ] || [ $# -eq 10 ] || { sed -n '/^# Usage/,/^$/p' "$0"; exit 2; }
for file; do
    [ -s "$file" ] || { echo "FAIL: $file is missing or empty"; exit 1; }
done
here=$(dirname "$0")

failed=0
# Texts lie end to end in an image, so split at anything unprintable.
lines() { tr -c '[:print:]' '\n' < "$1"; }
check() { # <what> <pattern> <file with it> <file without it>...
    local what=$1 pattern=$2 with=$3 file count
    shift 3
    count=$(lines "$with" | grep -cE -- "$pattern")
    if [ "$count" -eq 0 ]; then
        echo "FAIL: $what: not in $(basename "$with") either, so this shows nothing"
        failed=1
        return
    fi
    for file; do
        # Counted, not `grep -q`: that one stops early, which ends `lines`
        # with an error, and so the whole pipe would say "not found".
        if [ "$(lines "$file" | grep -cE -- "$pattern")" -ne 0 ]; then
            echo "FAIL: $what: found in $(basename "$file")"
            lines "$file" | grep -E -m3 -- "$pattern" | cut -c1-160
            failed=1
            return
        fi
    done
    echo "ok    $what ($(basename "$with"): $count; none in $(for f; do basename "$f"; done | paste -sd' '))"
}

check "probe functions"       '10pcie_probe|pcie_probe::'           "$4" "$2"
check "marked read"           'marked_read'                         "$4" "$2"
check "questions to UEFI"     '13pcie_firmware|pcie_firmware::'     "$4" "$2"
check "configuration reader"  '8tegra234.*4pcie|tegra234::pcie'     "$4" "$2"
check "probe messages"        '\[pcie\]|PROBE BUILD'                "$3" "$1"

if [ $# -ge 8 ]; then
    watch=$5 watch_map=$6 keep=$7 keep_map=$8
    check "watch functions"   '12memory_watch|memory_watch::|10page_watch|page_watch::' "$watch_map" "$2" "$4"
    check "watch messages"    '\[watch\]'                           "$watch" "$1" "$3"
    # Also not in the image that the one with the entry is compared with.
    check "keep functions"    '9pcie_keep|pcie_keep::'              "$keep_map" "$2" "$4" "$watch_map"
    check "keep messages"     '\[keep\]'                            "$keep" "$1" "$3" "$watch"
    check "empty ACPI tables" 'RSD PTR|XSDT'                        "$keep" "$1" "$3" "$watch"
fi

if [ $# -eq 10 ]; then
    net=$9 net_map=${10}
    # Nothing that can write to the chip or to its configuration space is in an
    # image that says it only reads.
    check "network driver"    '7rtl8168|rtl8168::|8orin_net|orin_net::' "$net_map" "$2" "$4" "$watch_map" "$keep_map"
    check "network messages"  '\[net\]|CANDIDATE IMAGE'          "$net" "$1" "$3" "$watch" "$keep"
    # The model of the chip is for tests on a PC.
    if grep -qE '8rtl81685model|rtl8168::model' "$net_map"; then
        echo "FAIL: the model of the chip is in the board's image"
        failed=1
    fi
    # The exception that QEMU's stand-in chip gets comes with this flag.
    if ! grep -q '"net-not-known"' "$here/../arch/aarch64/src/orin_net.rs"; then
        echo "FAIL: no flag net-not-known in the source, so looking for it shows nothing"
        failed=1
    elif lines "$net" | grep -cE 'net-not-known|pcie-memory|TEST: ' >/dev/null; then
        echo "FAIL: an exception for QEMU's devices is in the board's image"
        failed=1
    else
        echo "ok    no exception for QEMU's devices in $(basename "$net")"
    fi
fi

# The calls that store a firmware setting or restart the machine are behind
# one pointer of UEFI's table. It is private and nothing names it.
source=$here/../arch/aarch64/src
if [ -f "$source/uefi.rs" ]; then
    uses=$(grep -rnE 'runtime_services' "$source" "$here/../kernel/src" | grep -vE ':\s*//')
    if [ "$(grep -c . <<< "$uses")" = 1 ] && grep -qE 'uefi\.rs:[0-9]+:    _runtime_services: \*const c_void,$' <<< "$uses"; then
        echo "ok    UEFI's runtime services are declared once, private, and never used"
    else
        echo "FAIL: UEFI's runtime services are used or can be:"
        echo "$uses"
        failed=1
    fi
fi

[ $failed = 0 ] || exit 1
echo "PASS: every image holds only what it should"
