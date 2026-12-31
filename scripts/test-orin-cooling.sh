#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# test-orin-cooling.sh — boot the kernel in QEMU with a pretend Orin fan and
# power controller, make one thing go wrong per boot, and check that the
# board ends up cooled or switched off (OpenSpec orin-thermal-fan-v1). The
# pretend chip also reports temperatures from a script.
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
. "$(dirname "$0")/aavmf-boot.sh"
aavmf_retries=$work/firmware-retries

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

# boot <name> <machine and cpu> <flags, or "-" for a machine that is no Orin;
#      ":" and temperatures, one for each second, may follow, and after a
#      "/" fan speeds in the same way>
#      <pattern that ends the run, or "off" to wait for the power-off>
#      [seconds to go on after the pattern, default 1]
boot_once() {
    local name=$1 machine=${2% *} cpu=${2#* } flags=$3 until=$4 linger=${5:-1}
    local d=$work/$name log=$logs/$name.log
    mkdir -p "$d"
    qemu-system-aarch64 -M "$machine,dumpdtb=$d/virt.dtb" -cpu "$cpu" -m 1G \
        -display none -nic none >/dev/null 2>&1
    dtc -q -I dtb -O dts "$d/virt.dtb" > "$d/virt.dts"
    if [ "$flags" != - ]; then
        sed -i 's/compatible = "linux,dummy-virt";/compatible = "linux,dummy-virt", "nvidia,tegra234";/
                $d' "$d/virt.dts"
        local temperatures=40250 speeds=5000
        [ "$flags" = "${flags#*/}" ] || speeds=${flags#*/}
        flags=${flags%%/*}
        [ "$flags" = "${flags#*:}" ] || temperatures=${flags#*:}
        flags=${flags%%:*}
        printf 'smallaios-test { flags = "%s"; temperatures = "%s"; speeds = "%s"; };\n};\n' \
            "${flags//,/\", \"}" "${temperatures//,/\", \"}" "${speeds//,/\", \"}" >> "$d/virt.dts"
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
# A boot in which the firmware never got to our image is repeated.
boot() { aavmf_boot "$1" "$logs/$1.log" boot_once "$@"; }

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
# Temperatures. A monitor or an operator that hangs must end in a power-off
# after 30 s, and a busy but healthy kernel must not.
hot7=86000,86000,86000,86000,86000,86000,86000
run busy-35s        "$el2" work 'heartbeat 35 '
run warm            "$el2" "work:40000,40000,$hot7,80000,79900" 'work 2 finished'
run hot             "$el2" long-work:40000,40000,96000,82000,80000,79900 'work 2 began' 3
run critical        "$el2" work:40000,100000,refuse,100500,silent,101000 off
run critical-stays  "$el2" work,off-returns:40000,101000 'STILL ON' 12
run spikes          "$el2" work:101000,101000,99900,101000,101000,40000 'heartbeat 8 '
run impossible      "$el2" none:40000,200000,-41000,-1500 'heartbeat 5 '
run lost-cool       "$el2" long-work:50000,silent 'heartbeat 36 '
run lost-hot        "$el2" work:50000,96000,silent off
run lost-back       "$el2" work:50000,refuse,refuse,refuse,refuse,refuse,refuse,refuse,refuse,79900 'work 2 finished'
run never-known     "$el2" work:silent off
run stuck           "$el2" stuck off
run stuck-el1       "$el1" stuck,audit-stuck off
run stuck-stays     "$el2" stuck,off-returns 'nobody looked' 14
run late-end        "$el2" late,off-returns:40000,86000,86000,79000 'Still no work' 2
run blind-then-hot  "$el2" none:50000,$(printf 'refuse,%.0s' {1..5})88000 'heartbeat 9 '
run no-timer-stays  "$el2" no-timer,off-returns,fast '\[temp\] ' 11
run limits          "$el2" limits off
run deaf            "$el2" deaf:40000,96000 off
# Fan speeds. A fan that stands still stops work after 5 s, and turns for 5 s
# before work is accepted again. A speed signal that cannot be read changes
# nothing about the fan.
turns=5000,5000,5000
still=0,0,0,0,0,0,0,0
run fan-stops       "$el2" long-work:40000/$turns,0 'heartbeat 12 '
run fan-returns     "$el2" long-work:40000/$turns,$still,5000 'work 2 began' 2
run fan-never       "$el1" none:40000/0 'heartbeat 8 '
run fan-pauses      "$el2" work:40000/$turns,0,0,0,$turns,0,0,0,5000 'heartbeat 14 '
run fan-keeps       "$el2" long-work,tach-keeps:40000/$turns,0 'heartbeat 12 '
run fan-slow-ops    "$el2" long-work,slow-ops:40000/$turns,0 'rotation=stopped' 3
run fan-slow-keeps  "$el2" long-work,slow-ops,tach-keeps:40000/$turns,0 'rotation=stopped' 3
run fan-slow-fine   "$el2" long-work,slow-ops 'heartbeat 1[4-9] '
run soak            "$el2" soak 'soak$'
run soak-blind      "$el2" soak:40000,40000,40000,refuse,40000 'missing$'
run fan-hot         "$el2" none:40000,96000/$turns,0 'heartbeat 12 '
run fan-still-blind "$el2" none:50000,silent/$turns,0 off
run tach-unmapped   "$el2" tach-unmapped 'heartbeat 7 '
run tach-far        "$el2" tach-far 'heartbeat 7 '
run tach-far-el1    "$el1" tach-far 'heartbeat 7 '
run tach-dead       "$el2" tach-dead 'heartbeat 7 '
run tach-refused    "$el2" tach-refused 'heartbeat 7 '
wait

cool='temp_c=40.2 fan=full rotation=turning rpm=5000 work=accepted$'
mapped='speed signal, before: not mapped'
unchecked='temp_c=40.2 fan=full rotation=not-checked work=accepted$'
expect normal-el2     "$full" 'Full speed: clock 19200000' '40.2. Work is accepted' "$mapped" 'signal, read' 'mapped, new tables: ' 'Rotation is checked' "$alive.*$cool" '!\[power\]' '!FATAL'
expect normal-el1     "$full" 'Full speed: clock 19200000' "$mapped" 'signal, read' 'mapped, new tables: ' 'Rotation is checked' "$alive.*$cool" '!\[power\]' '!FATAL'
expect not-an-orin    "$alive.*unexpected=0$" '!\[fan\]' '!\[power\]'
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

unknown='no new work, temperature-unknown'
expect busy-35s       'work 5 finished' 'heartbeat 35 ' '!\[power\]' '!WARNING'
expect warm           'work 1 began' '86.0. WARNING: no new work, too-hot' 'work 1 finished' \
                      'next one refused: too-hot' 'temp_c=80.0 .*work=too-hot' \
                      '79.9. Work is accepted' 'work 2 began' 'work 2 finished' '!stopped:' '!\[power\]'
expect hot            'work 1 began' '96.0. WARNING: all work stops, too-hot' 'work 1 stopped: too-hot' \
                      'next one refused: too-hot' 'temp_c=82.0 .*work=too-hot' '79.9. Work is accepted' \
                      'work 2 began' '!work 1 finished' '!\[power\]'
expect critical       'all work stops, too-hot' 'unknown:refused' '101.0. CRITICAL: too-hot' "$full" \
                      'Switching off: the chip is too hot' "$off" "$is_off after [5-7][0-9]{3} ms" '!work 2'
expect critical-stays 'CRITICAL' 'FAILED: the firmware' 'STILL ON' '\[temp\] 101.0$' 'STILL ON' '!work 2'
expect spikes         'all work stops' 'heartbeat 8 ' '!CRITICAL' '!\[power\]'
expect impossible     'temp_c=unknown:bad-reply' 'temp_c=-1.5 ' '!temp_c=(200|-41)' '!\[power\]'
expect lost-cool      'heartbeat 2 .*temp_c=unknown:timeout .*work=accepted' "$unknown" 'work=temperature-unknown' \
                      'heartbeat 29 ' 'all work stops, temperature-unknown' 'work 1 stopped: temperature-unknown' \
                      'heartbeat 36 .*unknown:timeout fan=full' '!\[power\]' '!temp_c=50.0.*work=temp'
expect lost-hot       'all work stops, too-hot' 'heartbeat 30 ' 'CRITICAL: temperature-unknown' "$off" "$is_off after 3[1-3][0-9]{3} ms"
expect lost-back      "$unknown" 'next one refused: temperature-unknown' '79.9. Work is accepted' 'work 2 finished' '!\[power\]'
expect never-known    "$unknown" 'heartbeat 29 ' 'CRITICAL: temperature-unknown' "$off" "$is_off" '!work 1 began'
expect stuck          'never ends' "$full" 'nobody looked at the temperature for 30 s' "$off" 'monitor ran 30[0-9]{3} ms ago' "$is_off after 3[01][0-9]{3} ms"
expect stuck-el1      'never ends' 'nobody looked' 'No audit record' "$off" 'monitor ran 30[0-9]{3} ms ago' "$is_off after 3[01][0-9]{3} ms"
expect stuck-stays    'nobody looked' 'FAILED: the firmware' 'nobody looked' 'FAILED: the firmware'
expect late-end       'nobody looked' 'FAILED: the firmware' 'operator ended' '79.0. Still no work, powering-off'
expect blind-then-hot "$unknown" '88.0. WARNING: no new work, too-hot' 'temp_c=88.0 .*work=too-hot' '!\[power\]'
expect no-timer-stays 'STILL ON' '\[temp\] 40.2$' 'STILL ON' '\[temp\] 40.2$'
expect limits         'Lowered: no new work' 'WARNING: no new work, too-hot' 'short work [0-9]+ next one refused: too-hot' \
                      'Lowered: all work stops' 'WARNING: all work stops' 'long work 1 stopped: too-hot' \
                      'Lowered: switch off' 'CRITICAL: too-hot' "$off" "$is_off" '!FAIL'
expect deaf           'all work stops, too-hot' 'heartbeat 10 ' 'work did not stop within 10 s' "$off" "$is_off after 1[12][0-9]{3} ms"

expect fan-stops      'work 1 began' 'heartbeat 7 .*rotation=turning rpm=0 work=accepted$' 'WARNING: all work stops, fan-stopped' \
                      'work 1 stopped: fan-stopped' 'heartbeat 12 .*fan=full rotation=stopped rpm=0 work=fan-stopped$' '!\[power\]'
for name in fan-keeps fan-slow-ops fan-slow-keeps; do
    expect $name      'work 1 began' 'the fan does not turn' 'all work stops, fan-stopped' 'work 1 stopped: fan-stopped' \
                      'rotation=stopped rpm=0 work=fan-stopped$' '!\[power\]'
done
expect fan-slow-fine  'work 1 began' 'heartbeat 1[4-9] .*rotation=turning' '!WARNING' '!\[power\]'
expect soak           'Phase 1' 'highest while idle 40250' 'highest while busy 40250' 'PASS: soak' '!WARNING'
expect soak-blind     'FAIL: a reading was missing' '!PASS'
expect fan-hot        'all work stops, too-hot' 'WARNING: the fan does not turn' 'rotation=stopped rpm=0 work=too-hot$' '!\[power\]'
expect fan-returns    'the fan does not turn' 'all work stops, fan-stopped' 'rotation=stopped rpm=5000 work=fan-stopped$' 'The fan turns again' 'Work is accepted' 'work 2 began' '!\[power\]'
expect fan-never      'Work is accepted' 'heartbeat 3 .*rotation=not-checked rpm=0 work=accepted$' 'all work stops, fan-stopped' \
                      'heartbeat 8 .*rotation=stopped' '!\[power\]'
expect fan-pauses     'rotation=turning rpm=0 ' 'rotation=turning rpm=5000 ' 'rotation=turning rpm=0 ' 'heartbeat 14 ' '!WARNING' '!\[power\]'
expect fan-still-blind 'all work stops, fan-stopped' 'heartbeat 29 ' 'CRITICAL: temperature-unknown' "$off" "$is_off after 3[01][0-9]{3} ms"
expect tach-unmapped  "$full" 'Rotation not checked: mapped, but not as device memory' "heartbeat 7 .*$unchecked" '!WARNING' '!\[power\]'
for name in tach-far tach-far-el1; do
    expect $name      "$mapped" 'mapped, new tables: 2' 'Rotation is checked' 'heartbeat 7 .*rotation=turning' '!WARNING'
done
expect tach-dead      "$full" 'Rotation not checked: its register does not answer' "heartbeat 7 .*$unchecked" '!WARNING' '!\[power\]'
expect tach-refused   "$full" 'Rotation not checked: clock on: refused' "heartbeat 7 .*$unchecked" '!WARNING' '!\[power\]'

aavmf_summary || echo firmware >> "$failures"
if [ -s "$failures" ]; then
    echo "$(wc -l < "$failures") check(s) failed; logs are in $logs"
    exit 1
fi
echo "All cooling checks passed"
