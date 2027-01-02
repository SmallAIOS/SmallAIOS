#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# test-orin-rates.sh — boot the kernel in QEMU with stand-ins for the Orin's
# power controller, its CPU rate registers, its GPU's unit masks and its power
# sensor, and check the stages of OpenSpec orin-llm-speed-v1 that are built so
# far: T0 (reads only), T1 (the module's power sensor), T2 (the memory's
# floor), T3 (the CPU's rate number), T4 (the one strap for two of the GPU's
# units, then its core clock in steps) and T5 (all three). The requests that
# reach the power controller are compared word for word, and one thing goes
# wrong per boot. The stages T3 to T5 exist in this test image only. A kernel
# for the board holds T2 and none of those.
#
# Usage: test-orin-rates.sh <smallaios-uefi-virt-test.efi> [log directory] [the same with a language model]
#        test-orin-rates.sh --self-test
#
# --self-test boots nothing: it feeds the three checks (lines on serial,
# requests word for word, writes to the CPU's rate registers) logs they must
# accept and logs they must reject, so that a check that accepts everything
# is found before its verdict is used.
#
# The image must be built with `--features rates-test,boot-screen,model-files`,
# and the other one with `llm` instead of the last of these; without the
# second there are no boots in which the tiny Granite model answers. What goes
# wrong is chosen by flags in the device tree, see
# arch/aarch64/src/rates_test.rs. With JUDGE_ONLY=1 in the environment no
# boot is made and the logs already in the log directory are judged. Needs qemu-system-aarch64, the AAVMF
# firmware, mtools and dtc. Runs JOBS boots at a time (default: half the
# processors). Each takes up to a minute.

set -uo pipefail

[ $# -ge 1 ] || { sed -n '/^# Usage/,/^$/p' "$0"; exit 2; }
self_test=
if [ "$1" = --self-test ]; then
    self_test=yes
    work=$(mktemp -d)
    trap 'rm -rf "$work"' EXIT
    logs=$work/logs
    mkdir -p "$logs"
    failures=$work/failures
    : > "$failures"
    fail() { echo "FAIL $1: $2" >> "$failures"; }
fi
if [ -z "$self_test" ]; then
efi=$1
logs=${2:-rates-logs}
with_model=${3:-}
jobs=${JOBS:-$(( ($(nproc) + 1) / 2 ))}
tiny=$(dirname "$0")/../onnx-rt/tests/fixtures/granite-tiny
for file in "$efi" ${with_model:+"$with_model" "$tiny/model.safetensors"}; do
    [ -f "$file" ] || { echo "FAIL: no $file"; exit 1; }
done
mkdir -p "$logs"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
. "$(dirname "$0")/aavmf-boot.sh"
aavmf_retries=$work/firmware-retries
machine=virt,gic-version=3,acpi=off,virtualization=on
failures=$work/failures
: > "$failures"
fail() { echo "FAIL $1: $2" | tee -a "$failures"; }

img=$work/boot.img
dd if=/dev/zero of="$img" bs=1M count=64 status=none
mformat -F -v SMALLAIOS -i "$img" ::
mmd -i "$img" ::/EFI ::/EFI/BOOT ::/gpu
mcopy -i "$img" "$efi" ::/EFI/BOOT/BOOTAA64.EFI
qemu-system-aarch64 -M "$machine,dumpdtb=$work/virt.dtb" -cpu cortex-a72 -m 1G \
    -display none -nic none >/dev/null 2>&1
dtc -q -I dtb -O dts "$work/virt.dtb" > "$work/virt.dts"
if [ -n "$with_model" ]; then
    cp "$img" "$work/answers.img"
    mcopy -o -i "$work/answers.img" "$with_model" ::/EFI/BOOT/BOOTAA64.EFI
    mkdir "$work/tiny"
    cp "$tiny"/{config.json,tokenizer.json,model.safetensors} "$work/tiny/"
    (cd "$work/tiny" && sha256sum * > "$work/sums"; mv "$work/sums" SHA256SUMS)
    mcopy -s -i "$work/answers.img" "$work/tiny" ::/model
fi

fi
node='gpu@17000000 { compatible = "nvidia,ga10b"; reg = <0x0 0x17000000 0x0 0x1000000 0x0 0x18000000 0x0 0x1000000>; };'

# boot <name> <content of the stage file, or "none"> <content of the step
#      file, or "none"> <flags> <pattern that ends the run>
#      [seconds to go on after it, default 2]
# With answers=yes: the image and the files of the tiny language model.
boot_once() {
    local name=$1 stage=$2 step=$3 flags=$4 until=$5 linger=${6:-2}
    local d=$work/$name log=$logs/$name.log
    mkdir -p "$d"
    sed 's/compatible = "linux,dummy-virt";/compatible = "linux,dummy-virt", "nvidia,tegra234";/
         $d' "$work/virt.dts" > "$d/test.dts"
    printf '%s\nsmallaios-test { flags = "%s"; temperatures = "40250"; };\n};\n' \
        "$node" "${flags//,/\", \"}" >> "$d/test.dts"
    dtc -q -I dts -O dtb "$d/test.dts" > "$d/test.dtb" || fail "$name" "bad device tree"
    cp /usr/share/AAVMF/AAVMF_VARS.fd "$d/vars"
    if [ -n "${answers:-}" ]; then cp "$work/answers.img" "$d/img"; else cp "$img" "$d/img"; fi
    if [ "$stage" != none ]; then
        printf "$stage" > "$d/stage.txt"
        mcopy -i "$d/img" "$d/stage.txt" ::/gpu/stage.txt
    fi
    if [ "$step" != none ]; then
        printf "$step" > "$d/step.txt"
        mcopy -i "$d/img" "$d/step.txt" ::/gpu/step.txt
    fi
    : > "$log"
    timeout 120 qemu-system-aarch64 -M "$machine" -cpu cortex-a72 -m 1G \
        -display none -nic none -monitor none -dtb "$d/test.dtb" \
        -drive if=pflash,format=raw,readonly=on,file=/usr/share/AAVMF/AAVMF_CODE.fd \
        -drive if=pflash,format=raw,file="$d/vars" \
        -drive if=none,format=raw,file="$d/img",id=hd0 \
        -device virtio-blk-pci,drive=hd0 -serial "file:$log" >"$d/err" 2>&1 &
    local qemu=$! ended='timeout'
    while kill -0 "$qemu" 2>/dev/null; do
        sleep 0.2
        if grep -aqE -- "$until" "$log"; then
            sleep "$linger"
            kill -0 "$qemu" 2>/dev/null && ended=stopped-by-test && kill "$qemu"
            break
        fi
    done
    wait "$qemu" 2>/dev/null && [ "$ended" = timeout ] && ended=switched-off
    printf '\n[host] %s\n' "$ended" >> "$log"
    cat "$d/err" >> "$log"
    sed -i 's/\r$//' "$log"
}
# A boot in which the firmware never got to our image is repeated.
boot() { aavmf_boot "$1" "$logs/$1.log" boot_once "$@"; }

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

# requests <name> <expected lines>   Everything that reached the power
# controller, word for word, the temperature's requests apart. Those for the
# fan and its speed signal come first and are the same in every boot.
fan='22: 0x700006b
20: 0x3 0x46
22: 0x200006b 0x0 0x124f800 0x0
22: 0x100006b
22: 0x7000098
22: 0x2000098 0x0 0xf6b5e 0x0
20: 0x3 0x5f
22: 0x1000098'
requests() {
    local name=$1 got wanted=$fan
    [ -z "$2" ] || wanted+=$'\n'$2
    got=$(grep -a '^\[test\] bpmp <- ' "$logs/$name.log" | sed 's/^\[test\] bpmp <- //' | tr A-F a-f)
    # While the memory's floor is held, and after it, the memory's rate is read
    # once a second, so how often depends on the clock. Where the floor is in
    # the log those reads are left out on both sides; `floor_is_watched`
    # checks that they come. Every other request is compared as it is.
    if grep -q '^83: 0x2 0x2 0x0 0x0 0x208c08 0x1$' <<< "$got"; then
        got=$(grep -vx '22: 0x100001f' <<< "$got")
        wanted=$(grep -vx '22: 0x100001f' <<< "$wanted")
    fi
    if [ "$got" = "$wanted" ]; then
        echo "PASS $name: requests, word for word"
    else
        fail "$name" "requests differ"
        diff <(echo "$wanted") <(echo "$got") | head -20
    fi
}

# floor_is_watched <name>   While the floor was held: the memory's rate was read
# about once a second, and the temperature at least four times a second, as
# the stand-in counted them.
floor_is_watched() {
    local name=$1 reads asked ms
    reads=$(sed -n 's/.*the last rate read while it was held: .* in all \([0-9]*\) readings.*/\1/p' "$logs/$name.log")
    read -r asked ms < <(sed -n 's/.*under the floor the temperature was asked for \([0-9]*\) times in \([0-9]*\) ms.*/\1 \2/p' "$logs/$name.log")
    if [ "${reads:-0}" -ge 1 ] && [ "${ms:-0}" -ge 1000 ] &&
        [ $((reads * 1000)) -ge $((ms - 1500)) ] && [ $((asked * 1000)) -ge $((ms * 4 - 1000)) ]; then
        echo "PASS $name: $reads readings of the rate and $asked of the temperature in $ms ms"
    else
        fail "$name" "the held floor is not watched: ${reads:-no} readings, ${asked:-no} temperatures, ${ms:-no} ms"
    fi
}

# writes <name> <expected>   Every write to a core's rate register, as
# "<core> <number>" lines in their order.
writes() {
    local name=$1 got
    got=$(grep -a '^\[test\] CPU core ' "$logs/$name.log" | sed 's/.*core \([0-9]*\) rate register <- /\1 /')
    if [ "$got" = "$2" ]; then
        echo "PASS $name: writes to the CPU's rate registers"
    else
        fail "$name" "writes to the CPU's rate registers differ: $(echo "$got" | tr '\n' ';')"
    fi
}

if [ -n "$self_test" ]; then
    good=$'[rate] stage t3: first\n[test] bpmp <- 22: 0x700006B\n[test] bpmp <- 20: 0x3 0x46\n'
    good+=$'[test] bpmp <- 22: 0x200006B 0x0 0x124F800 0x0\n[test] bpmp <- 22: 0x100006B\n'
    good+=$'[test] bpmp <- 22: 0x7000098\n[test] bpmp <- 22: 0x2000098 0x0 0xF6B5E 0x0\n'
    good+=$'[test] bpmp <- 20: 0x3 0x5F\n[test] bpmp <- 22: 0x1000098\n[test] bpmp <- 66: 0x2 0x23 0x0\n'
    good+=$'[test] CPU core 0 rate register <- 111\n[rate] CPU: held\n'
    good+=$'[test] CPU core 0 rate register <- 75\n[rate] stage t3: passed\n'
    bad=0
    # check <accept|reject> <what> <log> <the check, with "case" as the boot's name>...
    check() {
        local want=$1 what=$2 before got=accept
        printf '%s' "$3" > "$logs/case.log"
        shift 3
        before=$(wc -l < "$failures")
        "$@" > /dev/null
        [ "$(wc -l < "$failures")" -eq "$before" ] || got=reject
        if [ "$got" = "$want" ]; then
            echo "PASS self-test: $what"
        else
            echo "FAIL self-test: $what: wanted $want, got $got"
            bad=1
        fi
    }
    state='66: 0x2 0x23 0x0'
    check accept 'lines in their order' "$good" expect case 'stage t3: first' 'CPU: held' 'stage t3: passed' '!FALL BACK'
    check reject 'a line that is missing' "$good" expect case 'stage t3: first' 'CPU: held at'
    check reject 'lines in another order' "$good" expect case 'stage t3: passed' 'CPU: held'
    check reject 'a line that must not appear' "$good" expect case 'stage t3: first' '!CPU: held'
    check reject 'a log that is empty' '' expect case 'stage t3: first'
    check accept 'the requests, word for word' "$good" requests case "$state"
    check reject 'one request too many' "$good"$'[test] bpmp <- 68: 0x1 0x3 0xC\n' requests case "$state"
    check reject 'a request with another word' "${good/0x2 0x23 0x0/0x1 0x23 0x1}" requests case "$state"
    check reject 'a request that is missing' "${good/\[test\] bpmp <- 66: 0x2 0x23 0x0/}" requests case "$state"
    check reject 'no request at all' '' requests case "$state"
    held=$'[test] bpmp <- 83: 0x2 0x2 0x0 0x0 0x208C08 0x1\n'
    often=$'[test] bpmp <- 22: 0x100001F\n'
    floored=$state$'\n83: 0x2 0x2 0x0 0x0 0x208c08 0x1'
    check accept 'reads of the rate while the floor is held' "$good$held$often$often" requests case "$floored"
    check reject 'such reads without the floor' "$good$often" requests case "$state"
    check reject 'another request beside them' "$good$held$often"$'[test] bpmp <- 22: 0x1000029\n' requests case "$floored"
    kept=$'memory: the last rate read while it was held: 2133000000 Hz, as in all 9 readings\n'
    count='[test] under the floor the temperature was asked for'
    check accept 'a floor that is watched' "$kept$count 50 times in 10000 ms"$'\n' floor_is_watched case
    check reject 'a rate read too seldom' "${kept/9 read/3 read}$count 50 times in 10000 ms"$'\n' floor_is_watched case
    check reject 'a temperature asked for too seldom' "$kept$count 12 times in 10000 ms"$'\n' floor_is_watched case
    check reject 'a floor of which nothing is counted' "$good" floor_is_watched case
    check accept 'the writes to the rate registers' "$good" writes case $'0 111\n0 75'
    check reject 'a write too many' "$good"$'[test] CPU core 1 rate register <- 111\n' writes case $'0 111\n0 75'
    check reject 'a write of another number' "${good/<- 111/<- 117}" writes case $'0 111\n0 75'
    check reject 'a write where none may be' "$good" writes case ''
    [ $bad -eq 0 ] || exit 1
    echo "PASS: the checks reject what they must"
    exit 0
fi

# With JUDGE_ONLY set nothing is booted: the logs of an earlier run in the
# log directory are judged again.
run() {
    [ -z "${JUDGE_ONLY:-}" ] || return 0
    while [ "$(jobs -rp | wc -l)" -ge "$jobs" ]; do wait -n; done
    boot "$@" &
}

beat='heartbeat 3 '
t0_done='stage t0: the block is complete'
t1_looks='stage t1: VDD_IN is looked at'
ends='stage t[1-5] ends:|No further answer'
verdict='stage t[2-5]: (passed|not passed|ended with|two units)|stage t[2-5] ends:'
gpu_done='GPU step 2 of 2 done|FAILED|stays untouched|is not started'
# T0 and T1 are recorded in the repository (RECORDED in rates.rs), so t1 and
# t2 need no flag.
t1=rate-trace
# The stage file judged as a kernel for the board judges it.
board=rate-trace,image-reads
all=rate-trace,rate-recorded-all,gpu-power-off
# As the board answers today: the GPU's power domain reads "on" from the start.
on=rate-trace,rate-recorded-all

run no-file         none       none   rate-trace "$beat"
run t0              't0\n'     none   rate-trace "$t0_done"
run t0-old          't0\n'     none   rate-trace,rate-old-firmware "$t0_done"
run t0-no-floor     't0\n'     none   rate-trace,rate-no-floor "$t0_done"
run t0-gpu          't0\r\n'   '2'    none 'GPU step 2 of 2 done|FAILED' 3
run gpu-alone       none       '2'    rate-trace 'GPU step 2 of 2 done|FAILED' 3
run two-stages      't0\nt1\n' none   rate-trace "$beat"
run comment-only    '# t0\n\n' none   rate-trace "$beat"
run no-such-stage   'full\n'   none   rate-trace "$beat"
run board-t0        't0\n'     none   $board "$t0_done"
run board-t1        't1\n'     none   $board "$t1_looks"
run board-t2        't2\n'     none   $board "$verdict"
run board-t3        't3\n'     none   $board,rate-recorded-all "$beat"
run board-t4        't4\n'     none   $board,rate-recorded-all "$beat"
run board-t4-408    't4 408\n' none   $board,rate-recorded-all "$beat"
run board-t4-612    't4 612\n' none   $board,rate-recorded-all "$beat"
run board-t5        't5\n'     none   $board,rate-recorded-all "$beat"
run t1              't1\n'     none   $t1 "$t1_looks" 4
run t1-clock-off    't1\n'     none   $t1,i2c-clock-off "$t1_looks"
run t1-pins         't1\n'     none   $t1,pins-unset "$ends"
run t1-fast         't1\n'     none   $t1,i2c-clock-fast "$ends"
# The clock is refused, or the request is never answered: nothing follows it.
run t1-clock-refused 't1\n'    none   $t1,i2c-clock-refuse "$ends" 4
run t1-clock-silent 't1\n'     none   $t1,i2c-clock-silent "$ends" 4
run t1-absent       't1\n'     none   $t1,ina-absent "$ends"
run t1-busy         't1\n'     none   $t1,ina-busy "$ends"
run t1-lost         't1\n'     none   $t1,ina-lost "$ends"
run t1-empty        't1\n'     none   $t1,ina-empty "$ends"
run t1-deaf         't1\n'     none   $t1,ina-deaf "$ends"
run t0-bus-error    't0\n'     none   rate-trace,bus-error-pins 'stage t0 ends|stage t0: the block'
run t0-bus-before   't0\n'     none   rate-trace,bus-error-before 'stage t0 ends|stage t0: the block'
run t1-bus-error    't1\n'     none   $t1,bus-error-pins "$ends"
run t1-bus-looks    't1\n'     none   $t1,bus-error-looks "$ends" 4
# The same with the GPU's step 2 permitted: it must not begin.
run t0-bus-gpu      't0\n'     '2'    rate-trace,bus-error-pins 'the GPU stays untouched|GPU step'
run t1-bus-gpu      't1\n'     '2'    $t1,bus-error-look-1 'the GPU stays untouched|GPU step'
run t1-bus-pins-gpu 't1\n'     '2'    $t1,bus-error-pins 'the GPU stays untouched|GPU step'
# The bus error comes later, when the GPU's steps have begun: they end.
run t1-bus-work-gpu 't1\n'     '2'    $t1,bus-error-work 'GPU step 2 of 2|FAILED|runs on' 3
# The sensor stops answering for good: given up after ten looks in a row.
run t1-silent       't1\n'     none   $t1,ina-absent-looks 'the sensor is not read again' 4
run t1-config       't1\n'     none   $t1,ina-config "$t1_looks"
# Just within 16 W and 3.2 A, and just above either and both. The sensor shows
# steps of 8 mV and 8 mA.
run t1-at-edge      't1\n'     none   $t1,power=5000/3200 "$t1_looks" 4
run t1-high-w       't1\n'     none   $t1,power=5008/3200 'outside the limits table' 3
run t1-high-a       't1\n'     none   $t1,power=4984/3208 'outside the limits table' 3
run t1-high         't1\n'     none   $t1,power=5000/3208 'outside the limits table' 3
run t1-stop-a       't1\n'     '2'    $t1,power=5000/4800 'the GPU stays untouched|GPU step'
run t1-stop-heat    't1\n'     '2'    $t1,heat=85000 'the GPU stays untouched|GPU step'
run t1-stop         't1\n'     '2'    $t1,power=5400/4640 'the GPU stays untouched|GPU step'

# Lines that are refused before anything is asked.
run line-t2-rate    't2 2133\n'  none $all "$beat"
run line-t3-rate    't3 1420\n'  none $all "$beat"
run line-t4-306     't4 306\n'   none $all "$beat"
run line-t4-510     't4 510\n'   none $all "$beat"
run line-t4-918     't4 918\n'   none $all "$beat"
run line-t4-1173    't4 1173\n'  none $all "$beat"
run line-t5-rate    't5 612\n'   none $all "$beat"
run line-f0         'f0\n'       none $all "$beat"
run line-f1         'f1\n'       none $all "$beat"
run line-f2         'f2 408\n'   none $all "$beat"
run line-f2-918     'f2 918\n'   none $all "$beat"
run line-f4         'f4 1173\n'  none $all "$beat"
run line-f5         'f5\n'       none $all "$beat"
run line-then-gpu   't4 918\n'   '2'  $all 'GPU step 2 of 2 done|FAILED' 3
run t2-not-recorded 't2\n'       none rate-trace,rate-forget-t1 "$beat"
run t2-recorded     't2\n'       none rate-trace "$verdict"
run t3-not-recorded 't3\n'       none rate-trace "$beat"
run t4-not-recorded 't4\n'       none rate-trace,rate-recorded-t2 "$beat"
# The record is kept for each line: `t4` before `t4 408`, that before
# `t4 612`, and that before `t5`.
to_t3=rate-trace,rate-recorded-t2,rate-recorded-t3
run t4-408-not-recorded 't4 408\n' none $to_t3 "$beat"
run t4-612-not-recorded 't4 612\n' none $to_t3,rate-recorded-t4 "$beat"
run t5-not-recorded 't5\n'       none $to_t3,rate-recorded-t4,rate-recorded-t4-408 "$beat"

# Stage T2: the memory's floor.
run t2-good         't2\n'     none   $all "$verdict"
run t2-moves        't2\n'     none   $all,memory-moves "$verdict"
# The rate moves while the floor is held, or nothing shows that it went back.
run t2-kept         't2\n'     none   $all,floor-kept "$verdict"
run t2-slow         't2\n'     none   $all,floor-slow "$verdict"
run t2-later-low    't2\n'     none   $all,floor-later=665600 "$verdict"
run t2-later-high   't2\n'     none   $all,floor-later=3199000 "$verdict"
run t2-work-low     't2\n'     none   $all,floor-at-work=665600 "$verdict"
run t2-climbs       't2\n'     none   $all,memory-climbs "$verdict"
# A bus error, and the sensor gone for good, in the load before the floor.
run t2-bus-before   't2\n'     '2'    $all,bus-error-looks 'the GPU stays untouched|GPU step'
run t2-lost-before  't2\n'     '2'    $all,ina-absent-looks 'the GPU stays untouched|GPU step'
run t2-gpu          't2\n'     '2'    $all "$verdict"
run t2-power        't2\n'     none   $all,power-raised=5064/3200 "$verdict"
run t2-at-edge      't2\n'     none   $all,power=5000/2600,power-raised=5000/3200 "$verdict"
run t2-current      't2\n'     none   $all,power-raised=4800/3208 "$verdict"
run t2-rise         't2\n'     none   $all,power-raised=5064/1656 "$verdict"
run t2-voltage      't2\n'     none   $all,power-raised=4744/1016 "$verdict"
run t2-heat         't2\n'     none   $all,heat-raised=70000 "$verdict"
run t2-sensor       't2\n'     none   $all,ina-absent-raised "$verdict"
run t2-wrong        't2\n'     none   $all,load-wrong "$verdict"
run t2-work         't2\n'     none   $all,power-at-work=5064/3200 "$verdict"
run t2-stop-w       't2\n'     none   $all,power-raised=5400/4640 "$verdict"
run t2-stop-a       't2\n'     none   $all,power-raised=5000/4800 "$verdict"
run t2-stop-heat    't2\n'     none   $all,heat-raised=85000 "$verdict"
run t2-refuse       't2\n'     none   $all,floor-refuse "$verdict"
run t2-other        't2\n'     none   $all,floor-other "$verdict"
run t2-not-held     't2\n'     none   $all,floor-not-held "$verdict"
run t2-back-silent  't2\n'     none   $all,floor-back-silent "$verdict"
run t2-fall-silent  't2\n'     none   $all,power-raised=5064/3200,floor-back-silent "$verdict"
run t2-silent       't2\n'     none   $all,floor-silent "$verdict"
run t2-late         't2\n'     none   $all,floor-late "$verdict"
run t2-no-target    't2\n'     none   $all,memory-no-target "$verdict"
run t2-no-floor     't2\n'     none   $all,rate-no-floor "$verdict"
run t2-old          't2\n'     none   $all,rate-old-firmware "$verdict"
run t2-no-sensor    't2\n'     none   $all,ina-absent "$verdict"
run t2-config       't2\n'     none   $all,ina-config "$verdict"
run t2-high-before  't2\n'     none   $all,power=5064/3200 "$verdict"
run t2-then-gpu     't2\n'     '2'    $all,power-raised=5064/3200 'the GPU stays untouched|GPU step'
run t2-work-gpu     't2\n'     '2'    $all,power-at-work=5064/3200 "$verdict"

# Stage T3: the CPU's rate number.
run t3-good         't3\n'     none   $all "$verdict"
run t3-old          't3\n'     none   $all,rate-old-firmware "$verdict"
run t3-narrow       't3\n'     none   $all,cpu-narrow "$verdict"
run t3-odd          't3\n'     none   $all,cpu-odd "$verdict"
run t3-fast         't3\n'     none   $all,cpu-fast "$verdict"
run t3-wide         't3\n'     none   $all,cpu-wide "$verdict"
run t3-stuck        't3\n'     none   $all,cpu-stuck "$verdict"
run t3-slow         't3\n'     none   $all,cpu-slow "$verdict"
run t3-second-core  't3\n'     none   $all,cpu-second-core "$verdict"
run t3-power        't3\n'     none   $all,power-raised=5064/3200 "$verdict"
run t3-stop-heat    't3\n'     none   $all,heat-raised=85000 "$verdict"
run t3-work         't3\n'     none   $all,power-at-work=4744/1016 "$verdict"
run t3-two-fall     't3\n'     none   $all,cpu-second-core,power-at-work=5064/3200 "$verdict"
run t3-off-4        't3\n'     none   $all,cpu-counters=960 "$verdict"
run t3-off-6        't3\n'     none   $all,cpu-counters=940 "$verdict"
run t3-other-cluster 't3\n'    none   $all,cpu-other-cluster "$verdict"
run t2-end          't2\n'     none   $all,power-at-end=5064/3200 "$verdict"

# Stage T4: the one strap, and then the GPU's core clock.
run t4-no-step      't4\n'     none   $all "$verdict"
run t4-units        't4\n'     '2'    $all "$verdict"
run t4-power-on     't4 612\n' '2'    $on 'GPU step 2 of 2 done|FAILED' 3
run t5-power-on     't5\n'     '2'    $on 'GPU step 2 of 2 done|FAILED' 3
run t4-power-later  't4 612\n' '2'    $all,gpu-power-on-later "$verdict"
run t4-408-recorded 't4 408\n' '2'    $to_t3,rate-recorded-t4,gpu-power-off "$verdict"
run t4-408          't4 408\n' '2'    $all "$verdict"
run t4-612          't4 612\n' '2'    $all "$verdict"
run t4-refuse       't4 408\n' '2'    $all,strap-refuse "$verdict"
run t4-unknown      't4 408\n' '2'    $all,strap-unknown "$verdict"
run t4-ignored      't4 408\n' '2'    $all,strap-ignored "$verdict"
run t4-one          't4 408\n' '2'    $all,strap-one "$verdict"
run t4-old          't4 408\n' '2'    $all,rate-old-firmware "$verdict"
run t4-round-up     't4 612\n' '2'    $all,rate-round-up "$verdict"
run t4-round-up-612 't4 612\n' '2'    $all,rate-round-up-612 "$verdict"
run t4-rate-refuse  't4 408\n' '2'    $all,rate-refuse "$verdict"
run t4-refuse-612   't4 612\n' '2'    $all,rate-refuse-612 "$verdict"
run t4-other        't4 408\n' '2'    $all,rate-other "$verdict"
run t4-read-other   't4 408\n' '2'    $all,rate-read-other "$verdict"
run t4-back-silent  't4 408\n' '2'    $all,rate-back-silent "$verdict"
run t4-power        't4 612\n' '2'    $all,power-gpu-raised=5064/3200 "$verdict"
run t4-stop-w       't4 612\n' '2'    $all,power-gpu-raised=5400/4640 "$verdict"
run t4-no-sensor    't4 408\n' '2'    $all,ina-absent "$verdict"

# Stage T5: all three in one boot.
run t5-good         't5\n'     '2'    $all "$verdict"
run t5-no-step      't5\n'     none   $all "$verdict"
run t5-second-core  't5\n'     '2'    $all,cpu-second-core "$verdict"
run t5-floor-refuse 't5\n'     '2'    $all,floor-refuse "$verdict"
run t5-cpu-stuck    't5\n'     '2'    $all,cpu-stuck "$verdict"
run t5-strap-refuse 't5\n'     '2'    $all,strap-refuse "$verdict"
run t5-ignored      't5\n'     '2'    $all,strap-ignored "$verdict"
run t5-refuse-612   't5\n'     '2'    $all,rate-refuse-612 "$verdict"
run t5-power-gpu    't5\n'     '2'    $all,power-gpu-raised=5064/3200 "$verdict"
run t5-work         't5\n'     '2'    $all,power-at-work=5064/3200 "$verdict"
run t5-back-silent  't5\n'     '2'    $all,power-gpu-raised=5064/3200,floor-back-silent "$verdict"
if [ -n "$with_model" ]; then
    answer='Highest temperature'
    quiet=llm-tiny,rate-recorded-all,gpu-power-off
    answers=yes run answer-alone none    none llm-tiny,rate-trace "$answer"
    answers=yes run answer-t0    't0\n'  none llm-tiny "$answer"
    answers=yes run answer-bus   't1\n'  none llm-tiny,bus-error-look-1 'No answer|Highest temperature'
    answers=yes run answer-bus-work 't1\n' none llm-tiny,bus-error-work 'Highest temperature'
    answers=yes run answer-t1    't1\n'  none llm-tiny "$answer"
    answers=yes run answer-t2    't2\n'  none $quiet "$verdict"
    answers=yes run answer-t3    't3\n'  none $quiet "$verdict"
    answers=yes run answer-t5    't5\n'  '2'  $quiet "$verdict"
    answers=yes run answer-after 't2\n'  none $quiet,power-raised=5064/3200 'No answer|Highest temperature'
    answers=yes run answer-work  't3\n'  none $quiet,power-at-work=5064/3200 "$verdict"
fi
wait

# What stage T0 asks, in its order. Clock commands: 1 rate, 6 state, 14 all
# info, 3 round rate, 16 highest rate at the lowest voltage.
t0_requests='22: 0x1000029
22: 0x6000029
22: 0xe000029
22: 0x1000130
22: 0x6000130
22: 0xe000130
22: 0x100001f
22: 0x600001f
22: 0xe00001f
22: 0x6000031
22: 0x3000029 0x0 0x18519600 0x0
22: 0x3000029 0x0 0x1e65fb80 0x0
22: 0x3000029 0x0 0x247a6100 0x0
22: 0x10000029
22: 0x1000001f
31:
23: 0x53
83: 0x1 0x2
83: 0x1 0x3
67: 0x0
84:
27: 0x4 0x8
23: 0x44'
bus_reset='20: 0x3 0x1d'
# Its clock is asked for (command 7) whatever the answer about its state.
t1_requests="22: 0x6000031
22: 0x7000031
22: 0x1000031
$bus_reset"
# What every stage that changes a rate asks first: T0's block and T1's sensor.
first="$t0_requests
$t1_requests"
# The memory's floor: message 83, command 2, client 2 (the CPU's
# cluster 0), no other figure, the floor of 2133000 in kHz (unit 1); and the same
# with a floor of 0, which takes it back. The memory's rate is read before
# and after each.
floor='83: 0x2 0x2 0x0 0x0 0x208c08 0x1'
no_floor='83: 0x2 0x2 0x0 0x0 0x0 0x1'
memory_rate='22: 0x100001f'
hold="$memory_rate
$floor
$memory_rate"
release="$no_floor
$memory_rate"
# The state of the GPU's power domain is asked for (message 66, command 2)
# before a stage with the strap changes anything, and again right before
# the strap: message 68, command 1, id 3, value 0xC.
state='66: 0x2 0x23 0x0'
strap="$state
68: 0x1 0x3 0xc"
# The GPU's steps 1 and 2, as in a boot without a stage. Its power is asked
# for by "66: 0x1 0x23 0x1".
gpu_steps='66: 0x2 0x23 0x0
22: 0x6000130
22: 0x1000130
22: 0x6000029
22: 0x1000029
22: 0x60000ec
22: 0x10000ec
22: 0x6000028
22: 0x1000028
22: 0x600001f
22: 0x100001f
22: 0x3000029 0x0 0x123d3080 0x0
66: 0x1 0x23 0x1
22: 0x7000130
22: 0x7000028
22: 0x2000029 0x0 0x123d3080 0x0
22: 0x1000029
22: 0x7000029
22: 0x1000029'
gpc_rate='22: 0x1000029'
round_408='22: 0x3000029 0x0 0x18519600 0x0'
set_408='22: 0x2000029 0x0 0x18519600 0x0'
round_612='22: 0x3000029 0x0 0x247a6100 0x0'
set_612='22: 0x2000029 0x0 0x247a6100 0x0'
set_306='22: 0x2000029 0x0 0x123d3080 0x0'
to_408="$gpc_rate
$round_408
$set_408
$gpc_rate"
to_612="$round_612
$set_612
$gpc_rate"
to_306="$set_306
$gpc_rate"
no_set='!bpmp <- 22: 0x2000029'
no_raise='!bpmp <- 22: 0x2000029 0x0 0x(18519600|247A6100)'
no_floor_sent='!bpmp <- 83: 0x2'
no_strap='!bpmp <- 68'
no_write='!rate register <-'
no_power='!bpmp <- 66: 0x1'
no_rate='!^\[rate\]'
no_stage='!\[rate\] stage'
no_error='!\[test\] ERROR'


# Without the file: nothing of the stages is said or asked.
expect no-file "$beat" "$no_rate" '!\[test\] A stand-in answers for the bus'
requests no-file ''
expect gpu-alone 'GPU step 2 of 2 done' "$no_rate" '!units in force'
requests gpu-alone "$gpu_steps"

expect t0 'Stage t0, from' 'stage t0: questions and reads only' \
    'clock 41 rate: 918000000 Hz' 'clock 41 state: ' \
    'clock 41 info: name gpc0clk, parent 102, 2 parents, flags 0x0; change of its rate or parent denied: no; change of state denied: no' \
    'clock 304 rate: 918000000 Hz' 'clock 304 info: name gpusysclk' \
    'clock 31 rate: 204000000 Hz' 'clock 31 state: on' \
    'clock 31 info: name emc, parent 15, 1 parents, flags 0xc0000000; change of its rate or parent denied: yes; change of state denied: yes' \
    'clock 49 state: on' \
    'clock 41 round rate for 408 MHz: 408000000 Hz, exactly' \
    'clock 41 round rate for 510 MHz: 612000000 Hz, another rate' \
    'clock 41 round rate for 612 MHz: 612000000 Hz, exactly' \
    'clock 41 highest rate at the lowest voltage: 306000000 Hz' \
    'clock 31 highest rate at the lowest voltage: 204000000 Hz' \
    'memory table \(message 31\): 3 rates' 'memory table: 204000 kHz, a change to it takes 100000 ns' \
    'memory table: 665600 kHz' 'memory table: 2133000 kHz, a change to it takes 80000 ns' \
    'message 83: known' 'message 83, command 2: known' 'message 83, command 3: known' \
    'CPU cluster 0 limits \(message 67\): reference 38400000 Hz, input divider 3, post divider 1, N from 9 to 155, Linux.s step 6; so 115200 to 1984000 kHz' \
    'CPU: N for 1420800 kHz would be 111: within the limits' \
    'over-current alarm 0: slows the chip: no; fired 0 times' \
    'over-current alarm 1: slows the chip: yes; fired 5 times' \
    'over-current alarm 23: slows the chip: no; fired 0 times' \
    'cut-off temperature of zone 8: 105.0 C' 'message 68: known' \
    'CPU: rate register reads 0x4b, N = 75, which is 960000 kHz' \
    'CPU: rate from its two counters: 9(59|60)[0-9]{3} kHz' \
    'pin of the clock line: 0x440, set for the bus: yes' \
    'pin of the data line: 0x440, set for the bus: yes' "$t0_done" \
    "$no_set" '!clock 49 switched on' '!reset 29' '!A stand-in answers for the bus' \
    "$no_strap" "$no_floor_sent" "$no_write"
requests t0 "$t0_requests"

# A firmware that does not know a message says so in the first word of its
# answer, without an error: "not known", and nothing else changes.
expect t0-old 'clock 41 rate: 918000000 Hz' 'memory table \(message 31\): not known' \
    'message 83: not known' 'message 83, command 2: not known' 'message 83, command 3: not known' \
    'CPU cluster 0 limits' 'cut-off temperature of zone 8: 105.0 C' 'message 68: not known' \
    'CPU: rate from its two counters' "$t0_done" "$no_set"
requests t0-old "$t0_requests"
expect t0-no-floor 'message 83: known' 'message 83, command 2: not known' \
    'message 83, command 3: known' "$t0_done"
requests t0-no-floor "$t0_requests"
[ "$(grep -ac '^\[rate\]' "$logs/t0.log")" = "$(grep -ac '^\[rate\]' "$logs/t0-no-floor.log")" ] ||
    fail t0-no-floor "another number of lines than with a firmware that knows the command"

# After the block the GPU's step 2 as ever, and the two masks with it.
expect t0-gpu "$t0_done" 'units in force, TPCs of GPC 0 off: mask 0x0, so 0 off' \
    'units in force, FBPs off: mask 0x2, so 1 off' 'GPU step 2 of 2 done' '!FAILED'

# A file that names no stage, two, one that no image holds, a rate that is
# not on the stage's list or above the target, a full-performance line, or a
# stage whose stage before is not recorded: nothing is asked for.
waits='the full-performance stages wait for a reading of Linux in its 25W mode on this board, which is not recorded'
unlisted='the rate is not on the stage.s list'
unrecorded='the stage before it is not recorded as passed on the board'
# What a kernel for the board says of T3 to T5, even if
# the repository recorded all of them.
not_held='this image does not hold that stage: no stage runs, and nothing is asked for'
for case in two-stages:'two stages are named, so neither is run' \
            comment-only:'names no stage: no stage runs' \
            no-such-stage:'the line names no stage' \
            line-t2-rate:"stage t2: $unlisted" \
            line-t3-rate:"stage t3: $unlisted" \
            line-t4-306:"stage t4: $unlisted" \
            line-t4-510:"stage t4: $unlisted" \
            line-t4-918:'stage t4: the rate is above the target, which is what Linux ran at' \
            line-t4-1173:'1173 MHz is never asked for' \
            line-t5-rate:"stage t5: $unlisted" \
            line-f0:'the line names no stage' \
            line-f1:"stage f1: $waits" \
            line-f2:"stage f2: $waits" \
            line-f2-918:"stage f2: $waits" \
            line-f4:'1173 MHz is never asked for' \
            line-f5:"stage f5: $waits" \
            board-t3:"stage t3: $not_held" \
            board-t4:"stage t4: $not_held" \
            board-t4-408:"stage t4: $not_held" \
            board-t4-612:"stage t4: $not_held" \
            board-t5:"stage t5: $not_held" \
            t2-not-recorded:"stage t2: $unrecorded" \
            t3-not-recorded:"stage t3: $unrecorded" \
            t4-not-recorded:"stage t4: $unrecorded" \
            t4-408-not-recorded:"stage t4: $unrecorded" \
            t4-612-not-recorded:"stage t4: $unrecorded" \
            t5-not-recorded:"stage t5: $unrecorded"; do
    expect "${case%%:*}" "${case#*:}" "$beat" "$no_stage" '!Stage .*, from'
    requests "${case%%:*}" ''
done
# After a line that was refused the GPU's steps run as without the file: four
# units, 306 MHz, no strap.
expect line-then-gpu 'stage t4: the rate is above the target' 'GPU step 2 of 2 done' \
    "$no_stage" "$no_strap" '!units in force' "$no_raise"
requests line-then-gpu "$gpu_steps"

# T1: the sensor is read, nothing of it is written, register 15 is never read.
sensor='sensor: configuration 0x7127, critical limit of VDD_IN 0x7ff8, warning limit 0x7ff8; a limit is set in the sensor: no; all as after power on: yes'
unwritten='sensor registers named: 0 7 8 1 2 3 4 5 6; one written: no; register 15 read: no'
expect t1 'Stage t1, from' 'pin of the clock line: 0x440, set for the bus: yes' \
    'clock 49 state: on' 'clock 49, of the sensor.s bus controller, on: done' 'clock 49 rate: 136000000 Hz' 'the bus would run at 100000 Hz' \
    'reset 29 put on and taken off' 'A stand-in answers for the bus controller' "$sensor" \
    'sensor: VDD_IN: 5.064 V, 1.016 A, 5.145 W' 'sensor: VDD_CPU_GPU_CV: 0.800 V, 0.480 A, 0.384 W' \
    'sensor: VDD_SOC: 1.000 V, 0.240 A, 0.240 W' \
    'the limits table: above 16.000 W or 3.200 A, below 4.750 V, 70.0 C or more, two failed looks in a row, or none for half a second. STOP at 25.000 W, 4.800 A or 85.0 C' \
    "$t1_looks" "$unwritten" \
    'VDD_IN: 5.064 V, 1.016 A, 5.145 W; 40.2 C' 'VDD_IN: 5.064 V, 1.016 A, 5.145 W; 40.2 C' \
    'VDD_IN: 5.064 V, 1.016 A, 5.145 W; 40.2 C' \
    '!outside the limits' '!STOP,' '!not read again' "$no_set"
requests t1 "$t1_requests"
expect t1-clock-off 'clock 49 state: not asked on by this side' 'clock 49 switched on' 'clock 49 rate' "$sensor" "$t1_looks"
# As a kernel for the board judges the file: t0 as ever, and t1 offered by the
# repository's own record of t0, with the requests of t1 and no others.
expect board-t0 'Stage t0, from' "$t0_done" "$no_set" "$no_strap" "$no_floor_sent" "$no_write"
requests board-t0 "$t0_requests"
expect board-t1 'Stage t1, from' "$sensor" "$t1_looks" "$no_set" "$no_strap" "$no_floor_sent" "$no_write"
requests board-t1 "$t1_requests"
requests t1-clock-off "$t1_requests"
expect t1-pins 'pin of the data line: 0x450, set for the bus: no' \
    'stage t1 ends: the pins of the sensor.s bus are not set for it' \
    '!A stand-in answers for the bus' '!VDD_IN:'
requests t1-pins ''
expect t1-fast 'clock 49 rate: 800000000 Hz' 'the bus would run at 588235 Hz' \
    'the sensor is read at 360000 Hz at most' \
    'stage t1 ends: the bus controller.s clock gives no bus, or one faster than that' \
    '!A stand-in answers for the bus' '!reset 29' '!VDD_IN:'
# Without its clock the controller is not touched: no reset, no register, and
# nothing else is asked for after it. The boot goes on, without a sensor.
no_clock='stage t1 ends: the power controller did not do what the sensor.s bus needs'
expect t1-clock-refused 'clock 49, of the sensor.s bus controller, on: refused, error -22' "$no_clock" \
    'heartbeat' '!A stand-in answers for the bus' '!reset 29' '!VDD_IN:' '!no work is accepted'
expect t1-clock-silent 'clock 49, of the sensor.s bus controller, on: no answer' "$no_clock" \
    'heartbeat' '!A stand-in answers for the bus' '!reset 29' '!VDD_IN:' '!no work is accepted'
for name in t1-clock-refused t1-clock-silent; do
    requests $name "$(head -n 2 <<< "$t1_requests")"
done
expect t1-absent 'sensor: nobody answered at the sensor.s address' \
    'stage t1 ends: the sensor does not answer' 'one written: no; register 15 read: no' '!VDD_IN:'
expect t1-busy 'sensor: the bus stays busy' 'stage t1 ends: the sensor does not answer' '!VDD_IN:'
expect t1-lost 'sensor: the bus was lost to somebody else' 'stage t1 ends' '!VDD_IN:'
expect t1-empty 'sensor: the message ended without data' 'stage t1 ends' '!VDD_IN:'
expect t1-deaf 'bus controller: the controller did not take its set-up' \
    'stage t1 ends: the bus controller could not be set up' '!VDD_IN:'
# After the one message that went wrong the controller is reset once more:
# the second "20".
requests t1-absent "$t1_requests
$bus_reset"
requests t1-empty "$t1_requests
$bus_reset"
# A bus error pending at the CPU: no value is believed, no further register
# is read, and the stage says that it is not complete.
pending='a bus error \(SError\) is pending at the CPU'
expect t0-bus-error 'bus error \(SError\) pending at the CPU: no' 'CPU: rate register reads 0x4b' \
    'pin of the clock line: not read: a bus error' 'pin of the data line: not read: a bus error' \
    "stage t0 ends: $pending.*The block is NOT complete" "!$t0_done" '!set for the bus: yes'
expect t0-bus-before 'bus error \(SError\) pending at the CPU: yes' 'message 68: known' \
    'CPU: rate register not read: a bus error' "stage t0 ends: $pending" "!$t0_done" '!rate register reads'
requests t0-bus-before "$t0_requests"
expect t1-bus-error 'pin of the clock line: not read: a bus error' 'stage t1 ends: the pins' \
    '!A stand-in answers for the bus' '!reset 29' '!VDD_IN:'
requests t1-bus-error ''
expect t1-bus-looks "$t1_looks" "stage t1 ends: $pending.*The sensor is not read again in this boot" \
    'no work is accepted for the rest of this boot' 'heartbeat'
requests t1-bus-looks "$t1_requests"
# After a bus error the boot does not go on to the GPU, or to an answer: its
# power is never asked for.
no_work='no work is accepted for the rest of this boot'
untouched='the GPU stays untouched: a stage fell back or stopped in this boot'
expect t0-bus-gpu "stage t0 ends: $pending" "$no_work" "$untouched" '!GPU step [0-9]'
requests t0-bus-gpu "$t0_requests"
expect t1-bus-gpu "$t1_looks" "stage t1 ends: $pending" "$no_work" "$untouched" '!GPU step [0-9]'
requests t1-bus-gpu "$t1_requests"
expect t1-bus-pins-gpu 'stage t1 ends: the pins' "$no_work" "$untouched" '!GPU step [0-9]'
requests t1-bus-pins-gpu ''
expect t1-bus-work-gpu "$t1_looks" 'GPU step 1' "stage t1 ends: $pending" "$no_work" '!GPU step 2 of 2 done'
if grep -aqi '^\[test\] bpmp <- 66: 0x1 ' "$logs/t1-bus-work-gpu.log"; then
    fail t1-bus-work-gpu "the GPU's power was asked for"
fi
# Ten failed looks in a row, each with one reset of the controller, and then
# none for the rest of the boot. Without a bus error the boot goes on.
expect t1-silent "$t1_looks" 'outside the limits table, two looks in a row failed' \
    'the sensor is not read again in this boot: 10 looks in a row failed. Resets of its bus controller after a message that went wrong: 10$' \
    'heartbeat' "!$no_work" '!STOP,'
requests t1-silent "$t1_requests$(printf "\n$bus_reset%.0s" 1 2 3 4 5 6 7 8 9 10)"
if sed '1,/the sensor is not read again/d' "$logs/t1-silent.log" | grep -aq 'VDD_IN'; then
    fail t1-silent 'the sensor was read after it was given up'
fi
expect t1-config 'configuration 0x7327, .*all as after power on: no' \
    'NOTE: the sensor is not set up as after power on: a look may show an old value' "$t1_looks"
expect t1-at-edge "$t1_looks" 'VDD_IN: 5.000 V, 3.200 A, 16.000 W; 40.2 C' 'heartbeat' \
    '!outside the limits' '!STOP,' "!$no_work"
power="power at the module's input"
current="current at the module's input"
still='No rate is raised, so none is taken back; the stage is not within its limits'
expect t1-high-w "$t1_looks" "outside the limits table, $power: 5.008 V, 3.200 A, 16.025 W; 40.2 C. $still" '!STOP,'
expect t1-high-a "$t1_looks" "outside the limits table, $current: 4.984 V, 3.208 A, 15.988 W; 40.2 C. $still" '!STOP,'
expect t1-high "$t1_looks" "outside the limits table, $power and $current: 5.000 V, 3.208 A, 16.040 W; 40.2 C. $still" '!STOP,'
# It stays outside, and that is told once.
for name in t1-high-w t1-high-a t1-high; do
    if [ "$(grep -ac 'the limits table[, ]' <(grep -a 'outside\|again after' "$logs/$name.log"))" -ne 1 ]; then
        fail $name 'the one leaving is not told exactly once'
    fi
done
untouched='the GPU stays untouched: a stage fell back or stopped in this boot'
expect t1-stop-a "$t1_looks" "STOP, $current: 5.000 V, 4.800 A, 24.000 W; 40.2 C. No further answer or launch in this boot" \
    "outside the limits table, $power and $current: 5.000 V" "$untouched" '!GPU step [0-9]'
expect t1-stop-heat "$t1_looks" 'STOP, temperature: 5.064 V, 1.016 A, 5.145 W; 85.0 C. No further answer or launch in this boot' \
    "$untouched" '!GPU step [0-9]'
expect t1-stop "$t1_looks" 'STOP, power at the module.s input: 5.400 V, 4.640 A, 25.056 W; 40.2 C. No further answer or launch in this boot; the fan is at full speed. Cut the power, unless the board has switched itself off' \
    'the GPU stays untouched: a stage fell back or stopped in this boot' '!GPU step [0-9]'

# What every stage that changes a rate shows first, and what its end says.
begins() { # <stage>
    echo "Stage $1, from"
    echo "stage $1: first what stages t0 and t1 read, in this boot"
    echo "$t0_done"
    echo "$sensor"
    echo 'VDD_IN: 5.064 V, 1.016 A, 5.145 W; 40.2 C'
}
goes_on='the boot goes on with what was changed, with looks'
cut='No further answer or launch in this boot. Cut the power'
fan_full='fan: at full speed'
passed() { echo "stage $1: passed, and every rate before is back"; }
fell() { echo "stage $1: not passed: it fell back"; }
stopped() { echo "stage $1: not passed: it stopped"; }
short() { echo "stage $1: not passed: it did not get to what the line asks for"; }
# It gave a floor back that nothing confirms: that comes before "short".
unsure() { echo "stage $1: not passed: nothing shows that the rate before is back. Cut the power"; }
quiet=('!(CPU|clock): the last rate read' '!FALL BACK' '!STOP,' '!No further answer or launch' "$no_error" '!outside the limits')

# Stage T2: the memory is held at 2133 MHz by a floor, and the floor is taken
# back. The memory's rate before may be any that the power controller chose.
m_before='memory: rate before: 204000000 Hz'
m_base='memory: held 204000000 Hz: at most 5.064 V, 1.016 A, 5.145 W, in [0-9]+ looks'
m_floor='\[test\] memory floor now 2133000 kHz'
m_asked='memory: asked for 2133000000 Hz: 2133000000 Hz'
m_seen='memory: rate seen after it: 2133000000 Hz'
m_held='memory: held 2133000000 Hz: at most 5.064 V, 1.016 A, 5.145 W'
m_at='memory: held at 2133000000 Hz, within the limits'
m_free='\[test\] memory floor now 0 kHz'
m_back_held='memory: asked for the rate before; seen after it: 2133000000 Hz'
m_back='memory: asked for the rate before; seen after it: 204000000 Hz'
m_given='memory: GIVEN BACK, seen at 204000000 Hz [1-9][0-9]{3} ms after the request'
m_unsure='memory: NOT CONFIRMED that it is given back: a reading right after the request proves nothing. Only a power cut ends it for certain'
m_kept='memory: the last rate read while it was held: 2133000000 Hz, as in all [0-9]+ readings'
m_up=("$m_before" 'memory: load at the rate before, with looks' "$m_base" "$m_floor" "$m_asked" "$m_seen")
mapfile -t t2_begins < <(begins t2)
expect t2-good "${t2_begins[@]}" "${m_up[@]}" 'VDD_IN: 5.064 V, 1.016 A, 5.145 W; 40.2 C' \
    "$m_held" "$m_at" "stage t2: $goes_on" "$unwritten" "$m_kept" "$m_free" "$m_back" "$m_given" "$(passed t2)" \
    "${quiet[@]}" "$no_set" "$no_strap" "$no_write" '!the strap'
requests t2-good "$first
$hold
$release"
writes t2-good ''
# As a kernel for the board judges the file: offered by the repository's own
# record, with the same requests and no others.
expect board-t2 "${t2_begins[@]}" "${m_up[@]}" "$m_held" "$m_at" "$m_kept" "$m_free" "$m_back" "$m_given" \
    "$(passed t2)" "${quiet[@]}" "$no_set" "$no_strap" "$no_write"
requests board-t2 "$first
$hold
$release"
floor_is_watched t2-good
floor_is_watched t2-gpu
# The same with nothing but the repository's own record.
expect t2-recorded "$m_at" "$m_back" "$m_given" "$(passed t2)" "${quiet[@]}"
expect t2-moves 'memory: rate before: 665600000 Hz' 'memory: held 665600000 Hz: at most' \
    "$m_asked" "$m_seen" "$m_at" 'memory: asked for the rate before; seen after it: 665600000 Hz' \
    'memory: GIVEN BACK, seen at 665600000 Hz' "$(passed t2)" "${quiet[@]}"
requests t2-moves "$first
$hold
$release"
# The GPU's step 2 runs while the memory is held, and sees its rate.
expect t2-gpu "$m_at" "stage t2: $goes_on" 'clock memory: 2133000000 Hz' 'GPU step 2 of 2 done' \
    "$m_free" "$m_back" "$m_given" "$(passed t2)" "${quiet[@]}" "$no_strap" "$no_raise" '!units in force'
requests t2-gpu "$first
$hold
$gpu_steps
$release"
# Each row of the table, with the floor taken back and the rate read.
row2() { # <name> <what serial says of the cause> [requests of the looks]
    expect "$1" "${m_up[@]}" "memory: FALL BACK, $2" "$fan_full" "$m_free" "$m_back" "$m_unsure" "$cut" \
        "$(fell t2)" '!GIVEN BACK' '!STOP,' '!memory: held 2133000000' "$no_error"
    requests "$1" "$first
$hold
${3:+$3
}$release"
}
row2 t2-power   'power at the module.s input: 5.064 V, 3.200 A, 16.204 W'
row2 t2-current 'current at the module.s input: 4.800 V, 3.208 A, 15.398 W'
row2 t2-rise    'rise of power against the step before: 5.064 V, 1.656 A, 8.385 W'
row2 t2-voltage 'voltage at the module.s input: 4.744 V, 1.016 A, 4.819 W'
row2 t2-heat    'temperature: 5.064 V, 1.016 A, 5.145 W; 70.0 C'
# Each of the two looks that failed has the controller reset.
row2 t2-sensor  'two looks in a row failed: unknown; 40.2 C' "$bus_reset
$bus_reset"
row2 t2-wrong   'a wrong result: a compared result differs'
# Exactly at a limit is within it: 16.000 W, 3.200 A, and 3 W more than before.
expect t2-at-edge 'memory: held 204000000 Hz: at most 5.000 V, 2.600 A, 13.000 W' "$m_seen" \
    'memory: held 2133000000 Hz: at most 5.000 V, 3.200 A, 16.000 W' "$m_back" "$(passed t2)" '!FALL BACK'
# Outside the table once the stage has raised its rate and the boot's work
# has begun: back as well, and the work that was to follow does not start.
expect t2-work "$m_at" "stage t2: $goes_on" 'memory: FALL BACK, power at the module.s input: 5.064 V, 3.200 A' \
    "$m_free" "$m_back" "$cut" "$(fell t2)"
requests t2-work "$first
$hold
$release"
expect t2-work-gpu "$m_at" "stage t2: $goes_on" 'memory: FALL BACK, power at the module.s input' \
    "$m_free" "$m_back" "$cut" "$(fell t2)" "$no_power" '!GPU step 2'
# The power controller refuses the floor: not asked twice. Or it reports
# another rate, or the memory does not show the rate afterwards.
expect t2-refuse "$m_base" 'memory: asked for 2133000000 Hz: refused, error -22' \
    'memory: FALL BACK, the request was not done: refused, error -22' "$m_back" "$cut" "$(fell t2)" \
    '!rate seen after it'
requests t2-refuse "$first
$memory_rate
$floor
$release"
expect t2-other "$m_base" 'memory: asked for 2133000000 Hz: 665600000 Hz' \
    'memory: FALL BACK, the rate reported is 665600000 Hz, and 2133000000 Hz was promised' \
    "$m_free" "$m_back" "$cut" "$(fell t2)"
# The request is done and its answer does not come, or too late: nobody knows
# that the floor is held, and it is taken back all the same.
for name in t2-silent t2-late; do
    expect $name "$m_base" 'memory floor now held, and nobody is told' \
        'memory: asked for 2133000000 Hz: no answer' \
        'memory: FALL BACK, the request was not done: ' "$m_free" "$m_back" "$cut" "$(fell t2)" '!STOP,'
done
expect t2-not-held "$m_asked" 'memory: rate seen after it: 665600000 Hz' \
    'memory: FALL BACK, the rate reported is 665600000 Hz, and 2133000000 Hz was promised' \
    "$m_free" "$m_back" "$cut" "$(fell t2)"
# The stop rows, and a taking back that gets no answer.
expect t2-stop-w "$m_seen" "$m_back" 'memory: STOP, power at the module.s input: 5.400 V, 4.640 A, 25.056 W' \
    "$fan_full" "$cut" "$(stopped t2)"
expect t2-stop-a "$m_seen" "$m_back" 'memory: STOP, current at the module.s input: 5.000 V, 4.800 A, 24.000 W' "$cut" "$(stopped t2)"
expect t2-stop-heat "$m_seen" "$m_back" 'memory: STOP, temperature: .*; 85.0 C' "$cut" "$(stopped t2)"
silent='memory: asked for the rate before; seen after it: no answer, timeout'
unanswered='memory: STOP, the request for the rate before was not answered or not held'
expect t2-back-silent "$m_at" "$silent" "$unanswered" "$cut" "$(stopped t2)"
expect t2-fall-silent "$m_seen" 'memory: FALL BACK, power at the module.s input' "$silent" "$unanswered" \
    "$cut" "$(stopped t2)"
# "Given back" comes from a later reading and never from the one right after
# the request. If the floor stays, the stage has not passed.
expect t2-kept "$m_at" "$m_kept" 'memory floor kept, and nobody is told' "$m_back_held" \
    'memory: NOT CONFIRMED that it is given back. The last later reading: 2133000000 Hz. Only a power cut ends it for certain' \
    "$(unsure t2)" \
    "!$m_free" '!GIVEN BACK' '!stage t2: passed' "$no_error"
expect t2-slow "$m_at" "$m_free" "$m_back_held" \
    'memory: GIVEN BACK, seen at 204000000 Hz [3-4][0-9]{3} ms after the request' "$(passed t2)" "${quiet[@]}"
# The rate moves after the first look at it: back within about a second.
for case in t2-later-low:665600000 t2-later-high:3199000000; do
    expect ${case%%:*} "$m_seen" \
        "memory: FALL BACK, the rate reported is ${case#*:} Hz, and 2133000000 Hz was promised" \
        "$fan_full" "$m_free" "$m_back" "$m_unsure" "$cut" "$(fell t2)" "!$m_held" "!$m_at" "$no_error"
done
expect t2-work-low "$m_at" "stage t2: $goes_on" \
    'memory: FALL BACK, the rate reported is 665600000 Hz, and 2133000000 Hz was promised' \
    "$m_free" "$m_back" "$m_unsure" "$cut" "$(fell t2)" "$no_error"
# The load before the floor is told with the rate that it ended at.
expect t2-climbs "$m_before" 'memory: held 2133000000 Hz: at most' "$m_asked" "$m_held" "$m_back" "$m_given" \
    "$(passed t2)" '!memory: held 204000000' "${quiet[@]}"
# Trouble before the floor: it is not asked for, and no work follows.
for case in t2-bus-before:"$pending" t2-lost-before:'two looks in a row failed'; do
    expect ${case%%:*} 'memory: load at the rate before, with looks' "memory: FALL BACK, ${case#*:}" "$cut" \
        "$untouched" '!memory floor now 2133000' "!$m_asked" '!GPU step [0-9]' "$no_power"
done
# What this boot read does not permit the stage: nothing is asked for.
unchanged=("$no_floor_sent" "$no_strap" "$no_write" "$no_set" '!rate before')
expect t2-no-target 'memory table \(message 31\): 2 rates' \
    'stage t2 ends: the memory.s table holds no 2133 MHz: the target is not reachable, and no other rate takes its place. Nothing is asked for' \
    "${unchanged[@]}"
requests t2-no-target "$first"
expect t2-no-floor 'message 83, command 2: not known' \
    'stage t2 ends: the power controller does not know the memory.s floor request. Nothing is asked for' "${unchanged[@]}"
requests t2-no-floor "$first"
expect t2-old 'message 83: not known' \
    'stage t2 ends: the power controller does not know the memory.s floor request' "${unchanged[@]}"
requests t2-old "$first"
expect t2-no-sensor 'stage t2 ends: the sensor does not answer. Without the sensor no rate is raised, and nothing is asked for' \
    "${unchanged[@]}"
requests t2-no-sensor "$first
$bus_reset"
expect t2-config 'all as after power on: no' 'the sensor is not set up as after power on' \
    'stage t2 ends: ' "${unchanged[@]}"
requests t2-config "$first"
expect t2-high-before 'VDD_IN: 5.064 V, 3.200 A, 16.204 W' \
    'stage t2 ends: the module.s power sensor was not read within its limits in this boot, as stage T1 reads it. Nothing is asked for' \
    "${unchanged[@]}"
requests t2-high-before "$first"
# After a fall back no launch runs in the boot.
expect t2-then-gpu "$cut" 'the GPU stays untouched: a stage fell back or stopped in this boot' \
    "$(fell t2)" '!GPU step [0-9]' "$no_power"

# Stage T3: the working core's rate number, computed from the power
# controller's answer, and the number read before written back.
c_before='CPU: rate before: 960000000 Hz'
c_base='CPU: held 960000000 Hz: at most 5.064 V, 1.016 A, 5.145 W'
c_round='CPU: what a request for 1420800000 Hz would give: 1420800000 Hz'
c_write='>> \[rate\] writing N = 111 to the rate register of core 0 at 0xe002000'
c_asked='CPU: asked for 1420800000 Hz: 1420800000 Hz'
c_counted='CPU: rate from its two counters: 14(19|20|21)[0-9]{3} kHz'
c_seen='CPU: rate seen after it: 1420800000 Hz'
c_held='CPU: held 1420800000 Hz: at most 5.064 V, 1.016 A, 5.145 W'
c_at='CPU: held at 1420800000 Hz, within the limits'
c_old='>> \[rate\] writing N = 75 to the rate register of core 0 at 0xe002000'
c_back='CPU: asked for the rate before; seen after it: 960000000 Hz'
c_up=("$c_before" "$c_base" "$c_round" "$c_write" "$c_asked" "$c_counted" "$c_seen")
one_core='0 111
0 75'
mapfile -t t3_begins < <(begins t3)
expect t3-good "${t3_begins[@]}" 'CPU: rate register of core 0 reads 0x4b, N = 75, which is 960000 kHz' \
    "${c_up[@]}" "$c_held" "$c_at" "stage t3: $goes_on" "$c_old" \
    'CPU: rate from its two counters: 9(59|60)[0-9]{3} kHz' "$c_back" "$(passed t3)" \
    "${quiet[@]}" "$no_set" "$no_strap" "$no_floor_sent" '!not confirmed'
requests t3-good "$first"
writes t3-good "$one_core"
# The stage needs neither the memory's messages nor the strap's.
expect t3-old 'message 68: not known' "$c_at" "$c_back" "$(passed t3)" "${quiet[@]}"
writes t3-old "$one_core"
# A number outside the firmware's range, a target that no number gives, a
# boot that left the CPU faster, a register that holds more than a number:
# nothing is written.
no_number='stage t3 ends: the CPU.s readings give no rate number that may be written. Nothing is asked for'
inexact='CPU: no rate number within the firmware.s limits and on a step that Linux uses gives exactly 1420800 kHz: nothing may be written'
expect t3-narrow 'N from 9 to 105' "$inexact" "$no_number" "${unchanged[@]}"
expect t3-odd 'reference 38000000 Hz' "$inexact" "$no_number" "${unchanged[@]}"
expect t3-fast 'CPU: the boot left N = 117, which is 1497600 kHz: at or above the target. Lowering it is not built and waits for owner decision 12: nothing may be written' \
    "$no_number" "${unchanged[@]}"
expect t3-wide 'CPU: the rate register holds more than a rate number' "$no_number" "${unchanged[@]}"
for name in t3-narrow t3-odd t3-fast t3-wide; do
    writes $name ''
    requests $name "$first"
done
# The register does not take the number, or the counters do not follow it.
expect t3-stuck "$c_round" "$c_write" 'CPU: asked for 1420800000 Hz: 960000000 Hz' \
    'CPU: FALL BACK, the rate reported is 960000000 Hz, and 1420800000 Hz was promised' \
    "$c_old" "$c_back" "$cut" "$(fell t3)" '!CPU: held 1420800000'
writes t3-stuck "$one_core"
expect t3-slow "$c_asked" 'CPU: rate from its two counters: 9(59|60)[0-9]{3} kHz' \
    'CPU: the counters show another rate than the number gives: the rate is not confirmed' \
    'CPU: FALL BACK, the rate reported is 9(59|60)[0-9]{3}000 Hz, and 1420800000 Hz was promised' \
    "$c_old" "$c_back" "$cut" "$(fell t3)" '!CPU: held 1420800000'
writes t3-slow "$one_core"
# A second core that starts gets the number before it computes, and both get
# their old number back: at the stage's end, and after a fall back.
two_cores='0 111
1 111
0 75
1 75'
second=('CPU: core 1 starts while the CPU is at the target: its rate number is written before it computes'
        '>> \[rate\] writing N = 111 to the rate register of core 1 at 0xe002008'
        'CPU: rate register of core 1 reads 0x6f, N = 111, which is 1420800 kHz' "$c_counted")
expect t3-second-core "$c_held" "${second[@]}" "$c_old" \
    '>> \[rate\] writing N = 75 to the rate register of core 1 at 0xe002008' "$c_back" "$(passed t3)" "${quiet[@]}"
writes t3-second-core "$two_cores"
expect t3-two-fall "$c_held" "${second[@]}" 'CPU: FALL BACK, power at the module.s input' "$c_old" \
    '>> \[rate\] writing N = 75 to the rate register of core 1 at 0xe002008' "$c_back" "$cut" "$(fell t3)"
writes t3-two-fall "$two_cores"
expect t3-power "${c_up[@]}" 'CPU: FALL BACK, power at the module.s input: 5.064 V, 3.200 A, 16.204 W' \
    "$fan_full" "$c_old" "$c_back" "$cut" "$(fell t3)" '!CPU: held 1420800000'
writes t3-power "$one_core"
expect t3-stop-heat "$c_seen" "$c_old" "$c_back" 'CPU: STOP, temperature: .*; 85.0 C' "$cut" "$(stopped t3)"
writes t3-stop-heat "$one_core"
expect t3-work "$c_at" "stage t3: $goes_on" 'CPU: FALL BACK, voltage at the module.s input: 4.744 V, 1.016 A' \
    "$c_old" "$c_back" "$cut" "$(fell t3)"
writes t3-work "$one_core"
# The counters must agree with the number within 5 %: 4 % off is the rate,
# 6 % off is not.
expect t3-off-4 "$c_asked" 'CPU: rate from its two counters: 136[0-9]{4} kHz' "$c_seen" "$c_at" \
    "$c_back" "$(passed t3)" "${quiet[@]}" '!not confirmed'
writes t3-off-4 "$one_core"
expect t3-off-6 "$c_asked" 'CPU: rate from its two counters: 133[0-9]{4} kHz' \
    'CPU: the counters show another rate than the number gives: the rate is not confirmed' \
    'CPU: FALL BACK, the rate reported is 133[0-9]{4}000 Hz, and 1420800000 Hz was promised' \
    "$c_old" "$c_back" "$cut" "$(fell t3)" '!CPU: held 1420800000'
writes t3-off-6 "$one_core"
# The limits are cluster 0's: for a working core of another cluster no rate
# is computed from them, and nothing is written.
expect t3-other-cluster \
    'CPU: the working core is in cluster 1, and the limits were asked for cluster 0: its rate is not computed from them' \
    'CPU: the working core is in cluster 1, and the limits were asked for cluster 0: nothing may be written' \
    'stage t3 ends: the CPU.s readings give no rate number that may be written. Nothing is asked for' \
    "$no_write" "$no_error"
# Outside the table only when the boot's work is over: the one look before
# the rates go back sees it.
expect t2-end "$m_at" "stage t2: $goes_on" \
    'memory: FALL BACK, power at the module.s input: 5.064 V, 3.200 A, 16.204 W' "$m_free" "$m_back" "$cut" \
    'stage t2: the last look of the boot.s work was outside the limits' "$(fell t2)"
requests t2-end "$first
$hold
$release"

# Stage T4: the one strap before the GPU's power is asked for, what the GPU
# then shows, and its core clock in steps.
asks=('GPU power domain, as it was last asked to be: off \(answer 0\). This kernel has not asked for it yet'
      '>> \[rate\] asking the power controller for the strap: TPCs 2 and 3 of the GPU off \(message 68, id 3, value 0xc\)')
taken=("${asks[@]}" '\[test\] strap taken: TPCs 2 and 3 off' 'strap: taken. What the GPU shows is read in its step 2')
shows=('ask the power controller to switch the GPU.s power on'
       'units in force, TPCs of GPC 0 off: mask 0xc, so 2 off' 'units in force, FBPs off: mask 0x2, so 1 off'
       'GPU step 2 of 2 done'
       'the GPU shows two TPCs, 0 and 1 \(mask 0xc off\), as asked for; FBPs off: mask 0x2')
stays='the strap is not taken back: it stays until the power is cut. The next start must be a cold one without the stage line, and must show four units again'
g_before='GPU core clock: rate before: 306000000 Hz'
g_base='GPU core clock: held 306000000 Hz: at most 5.064 V, 1.016 A, 5.145 W'
g_round='GPU core clock: what a request for 408000000 Hz would give: 408000000 Hz'
g_asked='GPU core clock: asked for 408000000 Hz: 408000000 Hz'
g_seen='GPU core clock: rate seen after it: 408000000 Hz'
g_held='GPU core clock: held 408000000 Hz: at most 5.064 V, 1.016 A, 5.145 W'
g_408=("$g_before" "$g_base" "$g_round" "$g_asked" "$g_seen")
g_612=('GPU core clock: what a request for 612000000 Hz would give: 612000000 Hz'
       'GPU core clock: asked for 612000000 Hz: 612000000 Hz'
       'GPU core clock: rate seen after it: 612000000 Hz'
       'GPU core clock: held 612000000 Hz: at most 5.064 V, 1.016 A, 5.145 W'
       'GPU core clock: held at 612000000 Hz, within the limits')
g_back='GPU core clock: asked for the rate before; seen after it: 306000000 Hz'
mapfile -t t4_begins < <(begins t4)
# Without the GPU's step 2 nobody sees what the strap did.
expect t4-no-step "${t4_begins[@]}" \
    'stage t4 ends: .gpu.step.txt does not permit the GPU.s step 2, so nobody would see what the strap did' \
    "$no_strap" "$no_error" "$no_power" "$no_set"
requests t4-no-step "$first"
# The GPU's power reads "on" before the kernel asks for it, as on the board:
# the stage ends before anything is changed, and the boot goes on as without
# the line, with four units at 306 MHz.
for name in t4-power-on t5-power-on; do
    expect $name 'GPU power domain, as it was last asked to be: on \(answer 1\)' \
        "stage ${name%%-*} ends: the strap may go only before the GPU.s power is on, and the power controller does not say that it is off" \
        'units in force, TPCs of GPC 0 off: mask 0x0, so 0 off' 'GPU step 2 of 2 done' \
        "$no_strap" '!strap taken' '!strap: ' "$no_floor_sent" "$no_write" "$no_raise" '!GPU core clock' "$no_error"
    requests $name "$first
$state
$gpu_steps"
done
# "Off" at the first question and "on" right before the strap: the strap is
# not sent, the GPU is not started, and no clock is raised.
expect t4-power-later 'GPU power domain, as it was last asked to be: off \(answer 0\)' \
    'GPU power domain, as it was last asked to be: on \(answer 1\)' \
    'strap: not sent. It may go only before the GPU.s power is on' \
    'The GPU is not started in this boot: stage t4 did not get its strap' \
    'stage t4: not passed' "$no_strap" '!strap taken' '!strap: taken' "$no_power" '!GPU core clock' "$no_error"
requests t4-power-later "$first
$state
$state"
# With `t4` on record and no more, `t4 408` is offered and runs.
expect t4-408-recorded "${taken[@]}" "${shows[@]}" "${g_408[@]}" "$g_held" "$(passed t4)" "$stays"
# Two units at 306 MHz: the line without a rate.
expect t4-units "${t4_begins[@]}" "${taken[@]}" "stage t4: $goes_on" "${shows[@]}" \
    'two units at 306 MHz: this line raises no clock' \
    'stage t4: two units shown at 306 MHz. The GPU.s start with two units is not built, so nothing ran on them' \
    "$stays" "${quiet[@]}" "$no_raise" "$no_floor_sent" "$no_write" '!GPU core clock'
requests t4-units "$first
$state
$strap
$gpu_steps"
expect t4-408 "${taken[@]}" "${shows[@]}" "${g_408[@]}" "$g_held" \
    'GPU core clock: held at 408000000 Hz, within the limits' "$g_back" "$(passed t4)" "$stays" \
    "${quiet[@]}" '!GPU core clock: .*612000000'
requests t4-408 "$first
$state
$strap
$gpu_steps
$to_408
$to_306"
expect t4-612 "${taken[@]}" "${shows[@]}" "${g_408[@]}" "$g_held" "${g_612[@]}" "$g_back" \
    "$(passed t4)" "$stays" "${quiet[@]}"
requests t4-612 "$first
$state
$strap
$gpu_steps
$to_408
$to_612
$to_306"
# The power controller does not take the strap: the GPU is not started.
for case in t4-refuse:'strap: refused, error -13' t4-unknown:'strap: not known'; do
    name=${case%%:*}
    expect $name "${asks[@]}" "${case#*:}. The GPU is not started in this boot" \
        "The GPU is not started in this boot: stage t4 did not get its strap" "$(short t4)" \
        "$no_power" '!GPU step [0-9]' '!strap taken' '!the strap is not taken back' "$no_set"
    requests $name "$first
$state
$strap"
done
# The strap is taken and the GPU does not show two units: it is not used,
# and no clock is raised.
expect t4-ignored "${taken[@]}" 'units in force, TPCs of GPC 0 off: mask 0x0, so 0 off' 'GPU step 2 of 2 done' \
    'the GPU shows 4 TPCs \(mask 0x0 off\), not the two that were asked for: it is not used in this boot, and no clock is raised' \
    "$(short t4)" "$stays" "$no_raise" '!GPU core clock'
requests t4-ignored "$first
$state
$strap
$gpu_steps"
expect t4-one "${taken[@]}" 'units in force, TPCs of GPC 0 off: mask 0x8, so 1 off' \
    'the GPU shows 3 TPCs \(mask 0x8 off\), not the two that were asked for' "$(short t4)" "$stays" \
    "$no_raise" '!GPU core clock'
# A firmware that does not know the strap, or no sensor: the stage does not
# begin, and nothing is sent.
expect t4-old 'message 68: not known' \
    'stage t4 ends: the power controller does not know the strap message. Nothing is asked for' \
    "$no_strap" "$no_raise"
expect t4-no-sensor 'stage t4 ends: the sensor does not answer. Without the sensor no rate is raised' \
    "$no_strap" "$no_raise"
# The clock's steps. A rounding answer above the step: the step is not
# asked for, and the stage is not at its rate.
expect t4-round-up "$g_before" "$g_base" 'GPU core clock: what a request for 408000000 Hz would give: 612000000 Hz' \
    'GPU core clock: the step to 408000000 Hz is not asked for: it would be rounded to another rate' \
    'GPU core clock: not raised; nothing was asked for' "$(short t4)" "$stays" "$no_raise" '!FALL BACK'
requests t4-round-up "$first
$state
$strap
$gpu_steps
$gpc_rate
$round_408"
expect t4-round-up-612 "${g_408[@]}" "$g_held" \
    'GPU core clock: what a request for 612000000 Hz would give: 918000000 Hz' \
    'GPU core clock: the step to 612000000 Hz is not asked for' \
    'GPU core clock: held at 408000000 Hz, within the limits' "$g_back" \
    'stage t4: ended with the GPU.s core clock held at 408000000 Hz at most, below the 612000000 Hz of the line: not at the target. Every rate before is back' \
    "$stays" '!FALL BACK' '!passed'
requests t4-round-up-612 "$first
$state
$strap
$gpu_steps
$to_408
$round_612
$to_306"
# A refusal is not asked twice; a rate that was not promised falls back.
refused='GPU core clock: FALL BACK, the request was not done: refused, error -22'
expect t4-rate-refuse "$g_round" 'GPU core clock: asked for 408000000 Hz: refused, error -22' "$refused" \
    "$g_back" "$cut" "$(fell t4)" "$stays" '!rate seen after it'
requests t4-rate-refuse "$first
$state
$strap
$gpu_steps
$gpc_rate
$round_408
$set_408
$to_306"
expect t4-refuse-612 "${g_408[@]}" "$g_held" 'GPU core clock: asked for 612000000 Hz: refused, error -22' \
    "$refused" "$g_back" "$cut" "$(fell t4)"
requests t4-refuse-612 "$first
$state
$strap
$gpu_steps
$to_408
$round_612
$set_612
$to_306"
expect t4-other "$g_round" 'GPU core clock: asked for 408000000 Hz: 400000000 Hz' \
    'GPU core clock: FALL BACK, the rate reported is 400000000 Hz, and 408000000 Hz was promised' \
    "$g_back" "$cut" "$(fell t4)"
expect t4-read-other "$g_asked" 'GPU core clock: rate seen after it: 402000000 Hz' \
    'GPU core clock: FALL BACK, the rate reported is 402000000 Hz, and 408000000 Hz was promised' \
    "$g_back" "$cut" "$(fell t4)"
expect t4-back-silent "$g_held" 'GPU core clock: asked for the rate before; seen after it: no answer, timeout' \
    'GPU core clock: STOP, the request for the rate before was not answered or not held' "$cut" "$(stopped t4)"
expect t4-power "${g_408[@]}" 'GPU core clock: FALL BACK, power at the module.s input: 5.064 V, 3.200 A, 16.204 W' \
    "$fan_full" "$g_back" "$cut" "$(fell t4)" "$stays" '!held 408000000' '!GPU core clock: .*612000000'
requests t4-power "$first
$state
$strap
$gpu_steps
$to_408
$to_306"
expect t4-stop-w "$g_seen" "$g_back" 'GPU core clock: STOP, power at the module.s input: 5.400 V, 4.640 A, 25.056 W' \
    "$cut" "$(stopped t4)"

# Stage T5: the memory, then the CPU, then the strap; the GPU's clock after
# its step 2; and back in the opposite order.
mapfile -t t5_begins < <(begins t5)
all_back=("$g_back" "$c_old" "$c_back" "$m_free" "$m_back")
expect t5-good "${t5_begins[@]}" "${m_up[@]}" "$m_held" "$m_at" "${c_up[@]}" "$c_held" "$c_at" \
    "${taken[@]}" "stage t5: $goes_on" "${shows[@]}" "${g_408[@]}" "$g_held" "${g_612[@]}" \
    "${all_back[@]}" "$m_given" "$(passed t5)" "$stays" "${quiet[@]}"
requests t5-good "$first
$state
$hold
$strap
$gpu_steps
$to_408
$to_612
$to_306
$release"
writes t5-good "$one_core"
expect t5-second-core "$c_held" "${second[@]}" "$c_at" "${taken[@]}" "${g_612[@]}" "$g_back" "$c_old" \
    '>> \[rate\] writing N = 75 to the rate register of core 1 at 0xe002008' "$c_back" "$m_back" "$(passed t5)"
writes t5-second-core "$two_cores"
expect t5-no-step \
    'stage t5 ends: .gpu.step.txt does not permit the GPU.s step 2, so nobody would see what the strap did' \
    "$no_strap" "$no_floor_sent" "$no_write" "$no_power" "$no_set"
# One part does not get there: what was raised before it goes back, and the
# parts after it are not begun.
expect t5-floor-refuse 'memory: asked for 2133000000 Hz: refused, error -22' "$m_back" "$cut" \
    'the GPU stays untouched: a stage fell back or stopped in this boot' "$(fell t5)" \
    "$no_write" "$no_strap" "$no_power" "$no_set"
expect t5-cpu-stuck "$m_at" 'CPU: FALL BACK, the rate reported is 960000000 Hz' "$c_old" "$c_back" "$cut" \
    "$m_free" "$m_back" 'the GPU stays untouched' "$(fell t5)" "$no_strap" "$no_power" "$no_set"
writes t5-cpu-stuck "$one_core"
expect t5-strap-refuse "$m_at" "$c_at" "${asks[@]}" 'strap: refused, error -13. The GPU is not started in this boot' \
    "$c_old" "$c_back" "$m_free" "$m_back" "$m_unsure" 'the GPU stays untouched|The GPU is not started' "$(unsure t5)" \
    "$no_power" "$no_set" '!the strap is not taken back'
expect t5-ignored "${taken[@]}" 'the GPU shows 4 TPCs \(mask 0x0 off\), not the two that were asked for' \
    "$c_old" "$c_back" "$m_free" "$m_back" "$m_unsure" "$(unsure t5)" "$stays" "$no_raise"
expect t5-refuse-612 "$g_held" 'GPU core clock: asked for 612000000 Hz: refused, error -22' "$refused" \
    "${all_back[@]}" "$(fell t5)" "$stays"
requests t5-refuse-612 "$first
$state
$hold
$strap
$gpu_steps
$to_408
$round_612
$set_612
$to_306
$release"
expect t5-power-gpu "$m_at" "$c_at" "${g_408[@]}" 'GPU core clock: FALL BACK, power at the module.s input' \
    "$g_back" "$cut" "$c_old" "$c_back" "$m_free" "$m_back" "$(fell t5)" "$stays" '!GPU core clock: .*612000000'
writes t5-power-gpu "$one_core"
# Outside the table while the GPU's steps run at the raised rates: all back,
# and the GPU's power is not asked for.
expect t5-work "${taken[@]}" "stage t5: $goes_on" 'CPU: FALL BACK, power at the module.s input' \
    "$c_old" "$c_back" "$cut" "$m_free" "$m_back" "$(fell t5)" "$stays" "$no_power" "$no_raise" \
    '!GPU step 2: power'
expect t5-back-silent 'GPU core clock: FALL BACK' "$g_back" "$c_back" \
    'memory: asked for the rate before; seen after it: no answer, timeout' "$unanswered" "$cut" "$(stopped t5)"
# The strap never came after the GPU's power was asked for, and never with
# another id or value: the stand-in would have said so.
if grep -al '\[test\] ERROR' "$logs"/*.log | grep -q .; then
    fail all "the stand-in saw a request that must not be sent: $(grep -al '\[test\] ERROR' "$logs"/*.log | tr '\n' ' ')"
else
    echo "PASS all: no request that the stand-in refuses as never to be sent"
fi

if [ -n "$with_model" ]; then
    measured='\[rate\] power: VDD_IN at most 5.064 V, 1.016 A, 5.145 W, in [0-9]+ looks of which 0 failed'
    expect answer-alone 'Highest temperature' "$no_rate"
    expect answer-t0 "$t0_done" 'Highest temperature' '\[rate\] power: not measured'
    expect answer-t1 "$t1_looks" 'Highest temperature' "$measured, the longest gap [0-9]+ ms, 0 resets of the bus controller so far"
    expect answer-bus "$t1_looks" "$no_work" 'No answer: a stage fell back or stopped in this boot' \
        '!Answer tokens' '!Prompt tokens'
    # The bus error comes in the middle of the answer: it ends there.
    expect answer-bus-work "$t1_looks" 'Prompt tokens' "stage t1 ends: $pending" "$no_work" 'Answer ended early: stopped' \
        '!Answer tokens'
    # The answer runs at the raised rate, and the rate goes back after it.
    expect answer-t2 "$m_at" "stage t2: $goes_on" 'Answer tokens: \[5, 58, 28, 27, 27, 27, 27, 27\]' \
        'Highest temperature' "$measured" "$m_free" "$m_back" "$m_given" "$(passed t2)" "${quiet[@]}"
    expect answer-t3 "$c_at" "stage t3: $goes_on" 'Answer tokens: \[5, 58, 28, 27, 27, 27, 27, 27\]' \
        "$measured" "$c_old" "$c_back" "$(passed t3)" "${quiet[@]}"
    expect answer-t5 "$m_at" "$c_at" "${taken[@]}" 'Answer tokens: \[5, 58, 28, 27, 27, 27, 27, 27\]' \
        "$measured" "${shows[@]}" "${g_612[@]}" "${all_back[@]}" "$(passed t5)" "${quiet[@]}"
    expect answer-after 'memory: FALL BACK' "$m_back" "$cut" \
        'No answer: a stage fell back or stopped in this boot' "$(fell t2)" '!Answer tokens' '!Prompt tokens'
    expect answer-work "$c_at" 'CPU: FALL BACK, power at the module.s input' "$c_old" "$c_back" "$cut" \
        "$(fell t3)" '!Answer tokens'
fi

aavmf_summary || echo firmware >> "$failures"
if [ -s "$failures" ]; then
    echo "FAIL: $(wc -l < "$failures") checks, logs in $logs"
    exit 1
fi
echo "PASS: stages T0 to T5 against the stand-ins, $(find "$logs" -name '*.log' | wc -l) boots"
