#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# test-boot-screen.sh — boot the kernel in QEMU with different screens and
# compare what they show, pixel by pixel, with the picture the kernel's
# drawing code makes on this computer (OpenSpec boot-splash-branding-v1).
#
# Usage: test-boot-screen.sh <smallaios-uefi-virt-test.efi> <boot_picture> [log directory]
#
# The image must be built with `--features cooling-test,boot-screen`.
# `boot_picture` is the example program of the kernel crate:
#   cargo build -p smallaios-kernel --features no-global-alloc --example boot_picture
# Needs qemu-system-aarch64, the AAVMF firmware, mtools, dtc and python3.

set -uo pipefail

[ $# -ge 2 ] || { sed -n '/^# Usage/,/^$/p' "$0"; exit 2; }
efi=$1
picture=$2
logs=${3:-boot-screen-logs}
[ -f "$efi" ] && [ -x "$picture" ] || { echo "FAIL: $efi or $picture is missing"; exit 1; }
mkdir -p "$logs"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

img=$work/boot.img
dd if=/dev/zero of="$img" bs=1M count=64 status=none
mformat -F -v SMALLAIOS -i "$img" ::
mmd -i "$img" ::/EFI ::/EFI/BOOT
mcopy -i "$img" "$efi" ::/EFI/BOOT/BOOTAA64.EFI || exit 1
machine=virt,gic-version=3,acpi=off,virtualization=on
qemu-system-aarch64 -M "$machine,dumpdtb=$work/virt.dtb" -cpu cortex-a72 -m 1G \
    -display none -nic none >/dev/null 2>&1
dtc -q -I dtb -O dts "$work/virt.dtb" > "$work/virt.dts"

# Ask QEMU for a picture of the screen.
cat > "$work/screenshot.py" <<'PY'
import socket, sys, time
with socket.socket(socket.AF_UNIX) as monitor:
    monitor.settimeout(20)
    monitor.connect(sys.argv[1])
    def answer():
        text = b""
        while not text.endswith(b"(qemu) "):
            text += monitor.recv(4096)
        return text
    answer()
    monitor.sendall(b"screendump " + sys.argv[2].encode() + b"\n")
    answer()
PY

# boot <name> <screen device or "none"> <flags> <serial text to take the
#      screenshot after, or "none">    The boot ends at the third heartbeat.
boot() {
    local name=$1 device=$2 flags=$3 shoot=$4
    local d=$work/$name log=$logs/$name.log
    mkdir -p "$d"
    sed 's/compatible = "linux,dummy-virt";/compatible = "linux,dummy-virt", "nvidia,tegra234";/
         $d' "$work/virt.dts" > "$d/test.dts"
    printf 'smallaios-test { flags = "%s"; };\n};\n' "$flags" >> "$d/test.dts"
    dtc -q -I dts -O dtb "$d/test.dts" > "$d/test.dtb"
    cp /usr/share/AAVMF/AAVMF_VARS.fd "$d/vars"
    cp "$img" "$d/img"
    : > "$log"
    rm -f "$logs/$name.ppm"
    local screen=()
    [ "$device" = none ] || screen=(-device "$device")
    timeout 60 qemu-system-aarch64 -M "$machine" -cpu cortex-a72 -m 1G \
        -display none -nic none -vga none -monitor "unix:$d/monitor,server,nowait" \
        -dtb "$d/test.dtb" "${screen[@]}" \
        -drive if=pflash,format=raw,readonly=on,file=/usr/share/AAVMF/AAVMF_CODE.fd \
        -drive if=pflash,format=raw,file="$d/vars" \
        -drive if=none,format=raw,file="$d/img",id=hd0 \
        -device virtio-blk-pci,drive=hd0 -serial "file:$log" >"$d/err" 2>&1 &
    local qemu=$!
    while kill -0 "$qemu" 2>/dev/null; do
        sleep 0.2
        if [ "$shoot" != none ] && grep -aqF -- "$shoot" "$log"; then
            python3 "$work/screenshot.py" "$d/monitor" "$logs/$name.ppm" >>"$d/err" 2>&1
            shoot=none
        fi
        ! grep -aqE 'heartbeat 3 ' "$log" || kill "$qemu" 2>/dev/null
    done
    wait "$qemu" 2>/dev/null
    cat "$d/err" >> "$log"
    sed -i 's/\r$//' "$log"
}

failed=0
fail() { echo "FAIL $1: $2"; failed=1; }

# check <name> <serial pattern>   Every boot must get to the heartbeat with
# exactly one result about the screen, and announce both steps before.
check() {
    local log=$logs/$1.log order
    order=$(grep -aoE 'Clearing the screen|Hello, world|Drawing the picture|^\[scrn\]|Calling Exit' "$log" | tr '\n' ,)
    [ "$order" = 'Clearing the screen,Hello, world,Drawing the picture,[scrn],Calling Exit,' ] ||
        fail "$1" "steps out of order: $order"
    grep -aqE 'heartbeat 3 ' "$log" || fail "$1" "did not reach the third heartbeat"
    [ "$(grep -ac '^\[scrn\]' "$log")" = 1 ] || fail "$1" "not one [scrn] line"
    grep -aqE -- "$2" "$log" || fail "$1" "no '$2': $(grep -a '^\[scrn\]' "$log")"
}

# shows <name> [size]   The screenshot is exactly the expected picture.
shows() {
    local name=$1 log=$logs/$1.log size version
    size=$(sed -nE 's/^\[scrn\] SmallAIOS picture shown: ([0-9]+)x([0-9]+) .*/\1 \2/p' "$log")
    version=$(sed -nE 's/^  SmallAIOS ([0-9][^ ]*)$/\1/p' "$log")
    [ -z "${2:-}" ] || [ "$size" = "$2" ] || fail "$name" "screen is '$size', not '$2'"
    # shellcheck disable=SC2086 # two numbers
    "$picture" $size "Console continues on serial, 115200 8N1" Version "$version" \
        Machine linux,dummy-virt Status starting > "$logs/$name-expected.ppm" ||
        { fail "$name" "no expected picture"; return; }
    if cmp -s "$logs/$name.ppm" "$logs/$name-expected.ppm"; then
        echo "PASS $name: the screen shows exactly the picture ($size)"
    else
        fail "$name" "the screen differs: compare $name.ppm and $name-expected.ppm in $logs"
    fi
}

# ramfb is plain memory and keeps its picture after UEFI. virtio-gpu is like
# the Orin: its service copies blocks and gives no memory address. It goes
# dark when UEFI ends, so there the kernel waits for the screenshot.
boot ramfb ramfb                               none        'heartbeat 2 ' &
boot gpu   virtio-gpu-pci,xres=1280,yres=1024  screen-hold 'SmallAIOS picture shown' &
boot wide  virtio-gpu-pci,xres=1920,yres=1080  screen-hold 'SmallAIOS picture shown' &
wait
boot none  none                                none        none &
boot fails ramfb                               screen-fails 'heartbeat 2 ' &
boot slow  ramfb                               screen-slow none &
wait

check ramfb 'picture shown: [0-9]+x[0-9]+ in [0-9]+ ms' && shows ramfb
check gpu 'picture shown: 1280x1024 ' && shows gpu "1280 1024"
check wide 'picture shown: 1920x1080 ' && shows wide "1920 1080"
check none 'No picture: the firmware offers no graphics .*boot goes on'
check fails 'No picture: a graphics call failed, status=0x8000000000000007; boot goes on'
# This one is stopped after the note at the bottom, which it must still show.
bottom=$((800 * 3 * 50))
if [ -s "$logs/fails.ppm" ] && ! cmp -s "$logs/fails.ppm" "$logs/ramfb-expected.ppm" &&
    cmp -s <(tail -c $bottom "$logs/fails.ppm") <(tail -c $bottom "$logs/ramfb-expected.ppm"); then
    echo "PASS fails: the note about the serial console is on the unfinished screen"
else
    fail fails "the unfinished screen has no note about the serial console, or is not unfinished"
fi
check slow 'No picture: drawing took too long; boot goes on'

[ $failed = 0 ] || exit 1
echo "PASS: boot screen, 6 boots"
