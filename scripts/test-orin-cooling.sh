#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# test-orin-cooling.sh — boot the kernel in QEMU with a pretend Orin fan and
# power controller, make one thing go wrong per boot, and check that the
# board ends up cooled or switched off (OpenSpec orin-thermal-fan-v1).
#
# Usage: test-orin-cooling.sh <smallaios-uefi-virt-test.efi> [log directory]
#
# The image must be built with `--features cooling-test`. What goes wrong is
# chosen by flags in the device tree; arch/aarch64/src/cooling_test.rs lists
# them. Needs qemu-system-aarch64, the AAVMF firmware, mtools and dtc. Runs
# JOBS boots at a time (default: half the processors).

set -uo pipefail

[ $# -ge 1 ] || { sed -n '/^# Usage/,/^$/p' "$0"; exit 2; }
efi=$1
logs=${2:-cooling-logs}
jobs=${JOBS:-$(( ($(nproc) + 1) / 2 ))}
mkdir -p "$logs"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

img=$work/boot.img
dd if=/dev/zero of="$img" bs=1M count=64 status=none
mformat -F -v SMALLAIOS -i "$img" ::
mmd -i "$img" ::/EFI ::/EFI/BOOT
mcopy -i "$img" "$efi" ::/EFI/BOOT/BOOTAA64.EFI

# <machine> <cpu>: EL2 without VHE, EL1, and EL2 with VHE (where the kernel
# refuses to leave EL2).
el2="virt,gic-version=3,acpi=off,virtualization=on cortex-a72"
el1="virt,gic-version=3,acpi=off cortex-a76"
vhe="virt,gic-version=3,acpi=off,virtualization=on cortex-a76"

# boot <name> <machine and cpu> <flags, or "-" for a machine that is no Orin>
#      <pattern that ends the run, or "off" to wait for the power-off>
#      [seconds to go on after the pattern, default 1]
boot() {
    local name=$1 machine=${2% *} cpu=${2#* } flags=$3 until=$4 linger=${5:-1}
    local d=$work/$name log=$logs/$name.log
    mkdir -p "$d"
    qemu-system-aarch64 -M "$machine,dumpdtb=$d/virt.dtb" -cpu "$cpu" -m 1G \
        -display none -nic none >/dev/null 2>&1
    dtc -q -I dtb -O dts "$d/virt.dtb" > "$d/virt.dts"
    if [ "$flags" != - ]; then
        sed -i 's/compatible = "linux,dummy-virt";/compatible = "linux,dummy-virt", "nvidia,tegra234";/
                $d' "$d/virt.dts"
        printf 'smallaios-test { flags = "%s"; };\n};\n' "${flags//,/\", \"}" >> "$d/virt.dts"
    fi
    dtc -q -I dts -O dtb "$d/virt.dts" > "$d/test.dtb"
    cp /usr/share/AAVMF/AAVMF_VARS.fd "$d/vars"
    cp "$img" "$d/img"
    : > "$log"
    timeout 150 qemu-system-aarch64 -M "$machine" -cpu "$cpu" -m 1G \
        -display none -nic none -monitor none -dtb "$d/test.dtb" \
        -drive if=pflash,format=raw,readonly=on,file=/usr/share/AAVMF/AAVMF_CODE.fd \
        -drive if=pflash,format=raw,file="$d/vars" \
        -drive if=none,format=raw,file="$d/img",id=hd0 \
        -device virtio-blk-pci,drive=hd0 -serial "file:$log" >"$d/err" 2>&1 &
    local qemu=$! began='' ended=''
    while kill -0 "$qemu" 2>/dev/null; do
        sleep 0.2
        [ -n "$began" ] || ! grep -aqF 'boot services exited' "$log" || began=$(date +%s%N)
        if [ "$until" != off ] && grep -aqE -- "$until" "$log"; then
            sleep "$linger"
            kill -0 "$qemu" 2>/dev/null && ended=stopped-by-test && kill "$qemu"
        fi
    done
    wait "$qemu" 2>/dev/null
    local code=$?
    # QEMU leaves with 0 only if the guest switched the machine off. A guest
    # that resets instead boots again, until `timeout` ends it.
    [ -n "$ended" ] || { [ $code -eq 0 ] && ended=switched-off || ended="qemu-exit-$code"; }
    printf '\n[host] %s after %d ms\n' "$ended" $(( ($(date +%s%N) - ${began:-0}) / 1000000 )) >> "$log"
    cat "$d/err" >> "$log"
    sed -i 's/\r$//' "$log"
}

failures=$work/failures
: > "$failures"
fail() { echo "FAIL $1: $2" | tee -a "$failures"; }

# expect <name> <pattern>...   A pattern starting with "!" must not appear.
# The others must appear in this order.
expect() {
    local name=$1 log=$logs/$1.log from=1 line p ok=1
    shift
    for p in "$@"; do
        if [ "${p#!}" != "$p" ]; then
            ! grep -aqE -- "${p#!}" "$log" || { fail "$name" "found '${p#!}'"; ok=0; }
            continue
        fi
        line=$(tail -n "+$from" "$log" | grep -anE -m1 -- "$p" | cut -d: -f1)
        [ -n "$line" ] || { fail "$name" "no '$p' after line $from"; ok=0; break; }
        from=$((from + line))
    done
    [ $ok -eq 0 ] || echo "PASS $name"
}

alive='heartbeat 3 '
full='fan register <- 0x0*81000002'
off='PSCI SYSTEM_OFF' ; is_off='\[host\] switched-off'
untouched='!fan register'

run() {
    while [ "$(jobs -rp | wc -l)" -ge "$jobs" ]; do wait -n; done
    boot "$@" &
}
run normal-el2      "$el2" none "$alive"
run normal-el1      "$el1" none "$alive"
run not-an-orin     "$el2" - "$alive"
run silent-60s      "$el2" silent off
run silent-el1      "$el1" silent,fast off
run slow            "$el2" slow "$alive"
run refuses         "$el2" refuses,fast off
run bad-readback    "$el2" bad-readback,fast off
run unmapped        "$el2" unmapped,fast off
run audit-stuck     "$el2" silent,audit-stuck,fast off
run off-returns     "$el2" silent,off-returns,fast 'STILL ON'
run stays-at-el2    "$vhe" fast off
run no-timer        "$el2" no-timer,fast off
run stay-in-uefi    "$el2" stay-in-uefi ' ready'
run fault-before    "$el2" brk@before-fan off
# Longer than the 10 s after which a board without a fan switches off.
run fault-after     "$el2" brk@after-fan 'Switch off by hand' 13
run panic-before    "$el2" panic@before-fan off
run panic-after     "$el2" panic@after-fan 'Switch off by hand'
run el2-before      "$el2" hvc@before-fan off
run el2-after       "$el2" hvc@after-fan 'Switch off by hand'
run report-before   "$el2" brk@before-fan,brk@in-report off
run report-after    "$el2" brk@after-fan,brk@in-report 'Switch off by hand'
run fault-in-fatal  "$el2" brk@before-fan,brk@in-fatal off
run fatal-stays-on  "$el2" brk@before-fan,off-returns 'FAILED: the firmware'
wait

expect normal-el2     "$full" 'Full speed: clock 19200000' "$alive" '!\[power\]' '!FATAL'
expect normal-el1     "$full" 'Full speed: clock 19200000' "$alive" '!\[power\]' '!FATAL'
expect not-an-orin    "$alive" '!\[fan\]' '!\[power\]'
expect silent-60s     'ping: reset-timeout' 'off in 60 s' 'off in 1 s' "$off" "$is_off after [67][0-9]{4} ms" "$untouched"
expect silent-el1     'ping: reset-timeout' "$off" "$is_off" "$untouched"
expect slow           'ping: reset-timeout' 'off in 60 s' "$full" 'Countdown cancelled' "$alive"
expect refuses        'ping: refused -22' "$off" "$is_off" "$untouched"
expect bad-readback   'reads back 0x0+$' "$off" "$is_off" '!Full speed'
expect unmapped       'not mapped' "$off" "$is_off" "$untouched"
expect audit-stuck    'Switching off' 'No audit record' "$off" "$is_off"
expect off-returns    "$off" 'FAILED: the firmware' 'STILL ON' "$untouched"
expect stays-at-el2   'hcr-e2h-set' 'no exception handlers. No work' "$off" "$is_off" "$untouched"
expect no-timer       "$full" 'timer did not start. No work' "$full" "$off" "$is_off"
expect stay-in-uefi   'Left to UEFI.*No work' ' ready' "$untouched" '!\[power\]'
expect fault-before   'exc\] FATAL' 'off in 10 s' "$off" "$is_off after 1[0-9]{4} ms" "$untouched"
expect fault-after    "$full" 'exc\] FATAL' 'exc\] halted' "$full" 'Switch off by hand' 'stopped-by-test' '!SYSTEM_OFF'
expect panic-before   'PANIC' 'off in 10 s' "$off" "$is_off" "$untouched"
expect panic-after    "$full" 'PANIC' "$full" 'Switch off by hand' 'stopped-by-test'
expect el2-before     'el2\] FATAL' 'off in 10 s' "$off" "$is_off" "$untouched"
expect el2-after      "$full" 'el2\] FATAL' "$full" 'Switch off by hand' 'stopped-by-test'
expect report-before  '!exc\] halted' 'exc\] FATAL' 'off in 10 s' "$off" "$is_off" "$untouched"
expect report-after   "$full" 'exc\] FATAL' "$full" 'Switch off by hand' '!exc\] halted'
expect fault-in-fatal 'exc\] FATAL' "$is_off" "$untouched" '!SYSTEM_OFF'
expect fatal-stays-on 'exc\] FATAL' 'FAILED: the firmware' "$untouched"

if [ -s "$failures" ]; then
    echo "$(wc -l < "$failures") check(s) failed; logs are in $logs"
    exit 1
fi
echo "All cooling checks passed"
