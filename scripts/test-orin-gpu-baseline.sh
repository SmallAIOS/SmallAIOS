#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# test-orin-gpu-baseline.sh — test orin-gpu-baseline.sh and
# orin-gpu-firmware.sh against a recorded directory, a changed file, a missing
# file and a package. NVIDIA's files are not in the repository, so the tests
# use made-up files and a list of their checksums. With the real package as
# argument, that is tried with the real list, too.
#
# Usage: test-orin-gpu-baseline.sh [nvidia-l4t-firmware….deb]

set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failed=0
fail() { echo "FAIL $*"; failed=1; }
pass() { echo "PASS $*"; }

# The list is the table in sources.md.
sources=$(ls "$here"/../openspec/changes/{,archive/*-}orin-ga10b-compute-v1/sources.md 2>/dev/null)
sed -n '/^## Firmware files/,$p' "$sources" |
    sed -nE 's/^\| `([^`]+)` \| ([0-9]+) \| `([0-9a-f]{64})` \| ([0-9]+) \|$/\3 \2 \1 \4/p' > "$work/table"
if [ "$(wc -l < "$work/table")" = 11 ] && grep -v '^#' "$here/orin-gpu-firmware.list" | cmp -s - "$work/table"; then
    pass "the list has the 11 files of sources.md"
else
    fail "orin-gpu-firmware.list and sources.md differ"
fi

# The scripts as they will be on the stick, but with a list of our own files.
mkdir "$work/scripts"
cp "$here"/orin-gpu-{baseline,firmware}.sh "$work/scripts/"
system=$work/system
firmware=$system/lib/firmware/nvidia/ga10b
gpu=$system/sys/devices/platform/bus@0/17000000.gpu
rate=$system/sys/class/devfreq/17000000.gpu
clock=$system/sys/kernel/debug/bpmp/debug/clk
mkdir -p "$firmware" "$system"/{etc,commands,proc/device-tree} "$gpu" "$rate" "$clock"/{gpusys,emc}
for name in $(cut -d' ' -f3 "$work/table"); do
    head -c $((RANDOM + 1)) /dev/urandom > "$firmware/$name"
    echo "$(sha256sum < "$firmware/$name" | cut -d' ' -f1) $(stat -c %s "$firmware/$name") $name 4"
done > "$work/scripts/orin-gpu-firmware.list"
echo "not on the list" > "$firmware/other.bin"
echo '# R36 (release), REVISION: 4.7, GCID: 1, BOARD: generic' > "$system/etc/nv_tegra_release"
printf 'NVIDIA Jetson Orin NX\0' > "$system/proc/device-tree/model"
echo 0x1 > "$gpu/gpc_fs_mask"; echo 0xf > "$gpu/tpc_fs_mask"; echo secret > "$gpu/something_else"
echo 306000000 > "$rate/cur_freq"; echo nvhost_podgov > "$rate/governor"
echo 204000000 > "$clock/emc/rate"
printf '[1.0] usb 1-1: new device\n[2.0] nvgpu: 17000000.gpu nvgpu_acr_wait: done\n' > "$system/commands/dmesg"
echo 'nvidia-l4t-core 36.4.7' > "$system/commands/packages"

# Everything the scripts might write to by mistake, before and after.
snapshot() { (cd "$work" && find system* scripts home tmp package* 2>/dev/null | sort | while read -r f; do
    [ -f "$f" ] && sha256sum "$f" || echo "$f"; done); }
mkdir "$work/home" "$work/tmp"
sound() { HOME=$work/home TMPDIR=$work/tmp bash "$work/scripts/$1" "${@:2}" > "$work/out" 2>&1 < /dev/null; }
# Ubuntu mounts it below the login name.
user=alice-example
stick=$work/media/$user/SMALLAIOS
stick() { rm -rf "$stick"; mkdir -p "$stick"; }
copied() { ls "$stick/gpu/firmware" 2>/dev/null | wc -l; }
right() { while read -r sum _ name _; do
    [ "$(sha256sum < "$stick/gpu/firmware/$name" | cut -d' ' -f1)" = "$sum" ] || return 1
done < "$1"; }
list=$work/scripts/orin-gpu-firmware.list

before=$(snapshot)
stick
if sound orin-gpu-baseline.sh --recorded "$system" "$stick" && [ "$(copied)" = 11 ] && right "$list"; then
    pass "a recorded system: 11 files"
else fail "a recorded system: $(cat "$work/out")"; fi
report=$stick/gpu/baseline/report-1.txt
for wanted in 'REVISION: 4.7' 'nvidia-l4t-core 36.4.7' 'Jetson Orin NX' 'gpc_fs_mask: 0x1' 'tpc_fs_mask: 0xf' \
    'cur_freq: 306000000' 'emc/rate: 204000000' 'nvgpu_acr_wait' 'Copied 11 files'; do
    grep -qF -- "$wanted" "$report" || fail "no '$wanted' in the report"
done
private='usb 1-1|secret|'$user'|'$work
! grep -E "$private" "$report" || fail "the report has more than it should"
grep -qxF 'Copied 11 files to <stick>/gpu/firmware' "$report" || fail "the report does not say where the files are"
sum=$(sha256sum < "$report")
sound orin-gpu-baseline.sh --recorded "$system" "$stick" && [ -f "$stick/gpu/baseline/report-2.txt" ] &&
    [ "$(sha256sum < "$report")" = "$sum" ] && pass "a second run keeps the first report" || fail "a second run"

[ "$(snapshot)" = "$before" ] || fail "something outside the stick changed"

# A system where the driver shows nothing still gives a report and the files.
mkdir -p "$work/system-bare/lib/firmware/nvidia"; cp -r "$firmware" "$work/system-bare/lib/firmware/nvidia/"
before=$(snapshot)
stick
sound orin-gpu-baseline.sh --recorded "$work/system-bare" "$stick" && [ "$(copied)" = 11 ] &&
    grep -q 'NOT FOUND: nv_tegra_release' "$work/out" && pass "a system without facts" || fail "a system without facts"

# Run as on the board: scripts and list on the stick, started from there. A
# missing list, and no room for the files, are said without the path.
for fault in none list room; do
    stick
    mkdir "$stick/gpu"; cp "$work"/scripts/* "$stick/gpu/"
    [ $fault != list ] || rm "$stick/gpu/orin-gpu-firmware.list"
    [ $fault != room ] || : > "$stick/gpu/firmware"
    (cd "$stick/gpu" && HOME=$work/home TMPDIR=$work/tmp bash orin-gpu-baseline.sh --recorded "$system" .. \
        > "$work/out" 2>&1 < /dev/null)
    status=$? report=$stick/gpu/baseline/report-1.txt
    if [ $fault = none ]; then [ $status = 0 ]; else [ $status != 0 ] && grep -qE '<(stick|scripts)>' "$report"; fi &&
        [ -s "$report" ] && ! grep -E "$user" "$report" && pass "no login name in the report, fault: $fault" ||
        fail "the report with fault $fault: $(cat "$work/out")"
done

one=$(cut -d' ' -f3 "$list" | sed -n 5p)
reject() { # <what> <message> <source>
    stick
    if sound orin-gpu-firmware.sh "$3" "$stick"; then fail "$1 was accepted"
    elif ! grep -qE -- "$2" "$work/out"; then fail "$1: $(cat "$work/out")"
    elif [ -n "$(ls -A "$stick")" ]; then fail "$1: something was copied"
    else pass "$1: $(grep -E -- "$2" "$work/out" | cut -c1-70)"; fi
}
[ "$(snapshot)" = "$before" ] || fail "something outside the stick changed"

cp -r "$firmware" "$work/system-changed"
printf '\x01' | dd of="$work/system-changed/$one" bs=1 seek=0 conv=notrunc status=none
cmp -s "$firmware/$one" "$work/system-changed/$one" && printf '\x02' | dd of="$work/system-changed/$one" bs=1 conv=notrunc status=none
cp -r "$firmware" "$work/system-missing"; rm "$work/system-missing/$one"
cp -r "$firmware" "$work/system-longer"; echo >> "$work/system-longer/$one"

package() { # <name> <directory with the files>
    mkdir -p "$work/package-$1/DEBIAN" "$work/package-$1/lib/firmware/nvidia"
    cp -r "$2" "$work/package-$1/lib/firmware/nvidia/ga10b"
    printf 'Package: test\nVersion: 1\nArchitecture: all\nMaintainer: nobody\nDescription: test\n' > "$work/package-$1/DEBIAN/control"
    dpkg-deb --root-owner-group -b "$work/package-$1" "$work/package-$1.deb" >/dev/null
}
package good "$firmware"; package changed "$work/system-changed"; package missing "$work/system-missing"
head -c 3000 "$work/package-good.deb" > "$work/package-cut.deb"

before=$(snapshot)
reject "a changed file" "DIFFERS +$one" "$work/system-changed"
reject "a longer file" "DIFFERS +$one" "$work/system-longer"
reject "a missing file" "MISSING +$one" "$work/system-missing"
reject "a package with a changed file" "DIFFERS +$one" "$work/package-changed.deb"
reject "a package without a file" "MISSING +$one" "$work/package-missing.deb"
reject "half a package" "ERROR" "$work/package-cut.deb"
reject "no such source" "neither" "$work/nothing"
stick
sound orin-gpu-firmware.sh "$work/package-good.deb" "$stick" && [ "$(copied)" = 11 ] && right "$list" &&
    pass "a package: 11 files" || fail "a package: $(cat "$work/out")"
sound orin-gpu-firmware.sh "$firmware" "$work/no-stick" && fail "a stick that is not there"
[ ! -e "$work/no-stick" ] || fail "a stick that is not there was made up"
stick
cp -r "$work/system-changed" "$work/broken-system"
sound orin-gpu-baseline.sh "$stick" && fail "a target on the system's own disk"
grep -q 'own disk' "$work/out" && [ -z "$(ls -A "$stick")" ] && pass "a target on the system's own disk is refused" ||
    echo "NOTE: / and $work are different file systems, so that refusal was not tried"
if [ "$(snapshot)" = "$before" ]; then pass "nothing outside the stick changed"; else
    fail "something outside the stick changed"; diff <(echo "$before") <(snapshot); fi

if [ $# = 1 ]; then
    stick
    cp "$here/orin-gpu-firmware.list" "$list"
    sound orin-gpu-firmware.sh "$1" "$stick" && [ "$(copied)" = 11 ] && right "$work/table" &&
        pass "NVIDIA's package with the real list" || fail "NVIDIA's package: $(cat "$work/out")"
fi
[ $failed = 0 ] || exit 1
echo "PASS: baseline and firmware scripts"
