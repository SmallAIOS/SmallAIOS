#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# test-orin-rates.sh — boot the kernel in QEMU with stand-ins for the Orin's
# power controller, its CPU rate registers and its power sensor, and check
# the stages of OpenSpec orin-llm-speed-v1 that are built so far: T0 (reads
# only), T1 (the module's power sensor), and the rules by which a later stage
# raises a rate and takes it back (the stage `drill`, which exists in test
# builds only). One thing goes wrong per boot.
#
# Usage: test-orin-rates.sh <smallaios-uefi-virt-test.efi> [log directory] [the same with a language model]
#
# The image must be built with `--features rates-test,boot-screen,model-files`,
# and the other one with `llm` instead of the last of these; without the
# second there are no boots in which the tiny Granite model answers. What goes
# wrong is chosen by flags in the device tree, see
# arch/aarch64/src/rates_test.rs. Needs qemu-system-aarch64, the AAVMF
# firmware, mtools and dtc. Runs JOBS boots at a time (default: half the
# processors). Each takes up to a minute.

set -uo pipefail

[ $# -ge 1 ] || { sed -n '/^# Usage/,/^$/p' "$0"; exit 2; }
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
    if [ "$got" = "$wanted" ]; then
        echo "PASS $name: requests, word for word"
    else
        fail "$name" "requests differ"
        diff <(echo "$wanted") <(echo "$got") | head -20
    fi
}

run() {
    while [ "$(jobs -rp | wc -l)" -ge "$jobs" ]; do wait -n; done
    boot "$@" &
}

beat='heartbeat 3 '
t0_done='stage t0: the block is complete'
t1_looks='stage t1: VDD_IN is looked at'
ends='stage (t1|drill) ends:|No further answer'
drill='drill 408\n'
verdict='stage drill: '
t1=rate-trace,rate-recorded-t0

run no-file         none       none   rate-trace "$beat"
run t0              't0\n'     none   rate-trace "$t0_done"
run t0-old          't0\n'     none   rate-trace,rate-old-firmware "$t0_done"
run t0-no-floor     't0\n'     none   rate-trace,rate-no-floor "$t0_done"
run t0-gpu          't0\r\n'   '2'    none 'GPU step 2 of 2 done|FAILED' 3
run gpu-alone       none       '2'    rate-trace 'GPU step 2 of 2 done|FAILED' 3
run two-stages      't0\nt1\n' none   rate-trace "$beat"
run comment-only    '# t0\n\n' none   rate-trace "$beat"
run no-such-stage   'full\n'   none   rate-trace "$beat"
run not-held        't2 2133\n' none  rate-trace,rate-recorded-t0 "$beat"
run above-target    'drill 918\n' none rate-trace "$beat"
run never           'drill 1173\n' none rate-trace "$beat"
run not-listed      'drill 510\n' none rate-trace "$beat"
run no-rate         'drill\n'  none   rate-trace "$beat"
run t1-not-recorded 't1\n'     none   rate-trace "$beat"
run t1              't1\n'     none   $t1 "$t1_looks" 4
run t1-clock-off    't1\n'     none   $t1,i2c-clock-off "$t1_looks"
run t1-pins         't1\n'     none   $t1,pins-unset "$ends"
run t1-fast         't1\n'     none   $t1,i2c-clock-fast "$ends"
run t1-absent       't1\n'     none   $t1,ina-absent "$ends"
run t1-busy         't1\n'     none   $t1,ina-busy "$ends"
run t1-lost         't1\n'     none   $t1,ina-lost "$ends"
run t1-empty        't1\n'     none   $t1,ina-empty "$ends"
run t1-deaf         't1\n'     none   $t1,ina-deaf "$ends"
run t1-high         't1\n'     none   $t1,power=5064/2400 'outside the limits table'
run t1-stop         't1\n'     '2'    $t1,power=5400/4640 'the GPU stays untouched|GPU step'
run drill-good      "$drill"   none   rate-trace "$verdict"
run drill-power     "$drill"   none   rate-trace,power-raised=5064/2400 "$verdict"
run drill-at-edge   "$drill"   none   rate-trace,power=5000/1904,power-raised=5000/2400 "$verdict"
run drill-current   "$drill"   none   rate-trace,power-raised=4800/2456 "$verdict"
run drill-rise      "$drill"   none   rate-trace,power-raised=5064/1656 "$verdict"
run drill-voltage   "$drill"   none   rate-trace,power-raised=4744/1016 "$verdict"
run drill-heat      "$drill"   none   rate-trace,heat-raised=70000 "$verdict"
run drill-sensor    "$drill"   none   rate-trace,ina-absent-raised "$verdict"
run drill-refuse    "$drill"   none   rate-trace,rate-refuse "$verdict"
run drill-other     "$drill"   none   rate-trace,rate-other "$verdict"
run drill-read      "$drill"   none   rate-trace,rate-read-other "$verdict"
run drill-round-up  "$drill"   none   rate-trace,rate-round-up "$verdict"
run drill-wrong     "$drill"   none   rate-trace,load-wrong "$verdict"
run drill-silent    "$drill"   none   rate-trace,power-raised=5064/2400,rate-back-silent "$verdict"
run drill-stop-w    "$drill"   none   rate-trace,power-raised=5400/4640 "$verdict"
run drill-stop-a    "$drill"   none   rate-trace,power-raised=5000/4800 "$verdict"
run drill-stop-heat "$drill"   none   rate-trace,heat-raised=85000 "$verdict"
run drill-no-sensor "$drill"   none   rate-trace,ina-absent "$ends"
run drill-then-gpu  "$drill"   '2'    rate-trace,power-raised=5064/2400 'the GPU stays untouched|GPU step'
if [ -n "$with_model" ]; then
    answer='Highest temperature'
    answers=yes run answer-alone none      none llm-tiny,rate-trace "$answer"
    answers=yes run answer-t0    't0\n'    none llm-tiny "$answer"
    answers=yes run answer-t1    't1\n'    none llm-tiny,rate-recorded-t0 "$answer"
    answers=yes run answer-after "$drill"  none llm-tiny,power-raised=5064/2400 'No answer|Highest temperature'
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
t1_requests='22: 0x6000031
22: 0x1000031
20: 0x3 0x1d'
set_408='22: 0x2000029 0x0 0x18519600 0x0'
set_306='22: 0x2000029 0x0 0x123d3080 0x0'
raise="22: 0x1000029
22: 0x3000029 0x0 0x18519600 0x0
$set_408"
back="$set_306
22: 0x1000029"
no_set='!bpmp <- 22: 0x2000029'
no_rate='!^\[rate\]'
no_stage='!\[rate\] stage'

# Without the file: nothing of the stages is said or asked.
expect no-file "$beat" "$no_rate" '!\[test\] A stand-in answers for the bus'
requests no-file ''
expect gpu-alone 'GPU step 2 of 2 done' "$no_rate" '!units in force'

expect t0 'Stage t0, from' 'stage t0: questions and reads only' \
    'clock 41 rate: 918000000 Hz' 'clock 41 state: ' \
    'clock 41 info: name gpc0clk, parent 102, 2 parents, flags 0x0; rate change of the parent denied: no; change of state denied: no' \
    'clock 304 rate: 918000000 Hz' 'clock 304 info: name gpusysclk' \
    'clock 31 rate: 204000000 Hz' 'clock 31 state: on' \
    'clock 31 info: name emc, parent 15, 1 parents, flags 0xc0000000; rate change of the parent denied: yes; change of state denied: yes' \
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
    "$no_set" '!clock 49 switched on' '!reset 29' '!A stand-in answers for the bus' '!bpmp <- 68'
requests t0 "$t0_requests"

# A firmware that does not know a message: "not known", and nothing else changes.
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

# A file that names no stage, two, one that this image does not hold, or a
# rate that is not on the list: nothing is asked for.
for case in two-stages:'two stages are named, so neither is run' \
            comment-only:'names no stage: no stage runs' \
            no-such-stage:'the line names no stage' \
            not-held:'stage t2: this image does not hold that stage' \
            above-target:'stage drill: the rate is above the target' \
            never:'1173 MHz is never asked for' \
            not-listed:'stage drill: the rate is not on the stage.s list' \
            no-rate:'stage drill: the stage needs the rate' \
            t1-not-recorded:'stage t1: the stage before it is not recorded as passed on the board'; do
    expect "${case%%:*}" "${case#*:}" "$beat" "$no_stage" '!Stage .*, from'
    requests "${case%%:*}" ''
done

# T1: the sensor is read, nothing of it is written, register 15 is never read.
sensor='sensor: configuration 0x7127, critical limit of VDD_IN 0x7ff8, warning limit 0x7ff8; a limit is set in the sensor: no; all as after power on: yes'
unwritten='sensor registers named: 0 7 8 1 2 3 4 5 6; one written: no; register 15 read: no'
expect t1 'Stage t1, from' 'pin of the clock line: 0x440, set for the bus: yes' \
    'clock 49 state: on' 'clock 49 rate: 136000000 Hz' 'the bus would run at 100000 Hz' \
    'reset 29 put on and taken off' 'A stand-in answers for the bus controller' "$sensor" \
    'sensor: VDD_IN: 5.064 V, 1.016 A, 5.145 W' 'sensor: VDD_CPU_GPU_CV: 0.800 V, 0.480 A, 0.384 W' \
    'sensor: VDD_SOC: 1.000 V, 0.240 A, 0.240 W' "$t1_looks" "$unwritten" \
    'VDD_IN: 5.064 V, 1.016 A, 5.145 W; 40.2 C' 'VDD_IN: 5.064 V, 1.016 A, 5.145 W; 40.2 C' \
    'VDD_IN: 5.064 V, 1.016 A, 5.145 W; 40.2 C' \
    '!clock 49 switched on' '!outside the limits' '!STOP' "$no_set"
requests t1 "$t1_requests"
expect t1-clock-off 'clock 49 state: off' 'clock 49 switched on' 'clock 49 rate' "$sensor" "$t1_looks"
requests t1-clock-off "22: 0x6000031
22: 0x7000031
22: 0x1000031
20: 0x3 0x1d"
expect t1-pins 'pin of the data line: 0x450, set for the bus: no' \
    'stage t1 ends: the pins of the sensor.s bus are not set for it' \
    '!A stand-in answers for the bus' '!VDD_IN:'
requests t1-pins ''
expect t1-fast 'clock 49 rate: 800000000 Hz' 'the bus would run at 588235 Hz' \
    'stage t1 ends: the bus controller.s clock gives no bus, or one faster than 400000 Hz' \
    '!A stand-in answers for the bus' '!reset 29' '!VDD_IN:'
expect t1-absent 'sensor: nobody answered at the sensor.s address' \
    'stage t1 ends: the sensor does not answer' 'one written: no; register 15 read: no' '!VDD_IN:'
expect t1-busy 'sensor: the bus stays busy' 'stage t1 ends: the sensor does not answer' '!VDD_IN:'
expect t1-lost 'sensor: the bus was lost to somebody else' 'stage t1 ends' '!VDD_IN:'
expect t1-empty 'sensor: the message ended without data' 'stage t1 ends' '!VDD_IN:'
expect t1-deaf 'bus controller: the controller did not take its set-up' \
    'stage t1 ends: the bus controller could not be set up' '!VDD_IN:'
expect t1-high "$t1_looks" 'outside the limits table, power at the module.s input: 5.064 V, 2.400 A, 12.153 W' '!STOP'
expect t1-stop "$t1_looks" 'STOP, power at the module.s input: 5.400 V, 4.640 A, 25.056 W; 40.2 C. No further answer or launch in this boot; the fan is at full speed. Cut the power' \
    'the GPU stays untouched: a stage fell back or stopped in this boot' '!GPU step'

# The drill: one rate raised in a listed step and taken back.
before='rate before the stage: 306000000 Hz'
held_306='held 306000000 Hz: at most 5.064 V, 1.016 A, 5.145 W, in [0-9]+ looks'
rounded='round rate for 408000000 Hz: 408000000 Hz'
asked='asked for 408000000 Hz: 408000000 Hz'
seen='rate read after it: 408000000 Hz'
is_back='asked for the rate before; read after it: 306000000 Hz'
cut='No further answer or launch in this boot. Cut the power'
fell='stage drill: not passed: it fell back'
stopped='stage drill: not passed: it stopped'
expect drill-good 'Stage drill, from' "$sensor" "$before" 'load at the rate before' "$held_306" \
    "$rounded" "$asked" "$seen" 'VDD_IN: 5.064 V, 1.016 A, 5.145 W; 40.2 C' \
    'held 408000000 Hz: at most 5.064 V, 1.016 A, 5.145 W' "$is_back" \
    'stage drill: passed, and the rate before is back' "$unwritten" \
    '!FALL BACK' '!STOP' '!Cut the power' '!ERROR' '!outside the limits'
requests drill-good "$t1_requests
$raise
22: 0x1000029
$back"
# Each row of the table, with the rate before asked for again and read back.
row() { # <name> <what serial says of the cause>
    expect "$1" "$before" "$held_306" "$rounded" "$asked" "$seen" "FALL BACK, $2" \
        'fan: at full speed' "$is_back" "$cut" "$fell" '!STOP' '!held 408000000' '!ERROR'
    requests "$1" "$t1_requests
$raise
22: 0x1000029
$back"
}
row drill-power   'power at the module.s input: 5.064 V, 2.400 A, 12.153 W'
row drill-current 'current at the module.s input: 4.800 V, 2.456 A, 11.788 W'
row drill-rise    'rise of power against the step before: 5.064 V, 1.656 A, 8.385 W'
row drill-voltage 'voltage at the module.s input: 4.744 V, 1.016 A, 4.819 W'
row drill-heat    'temperature: 5.064 V, 1.016 A, 5.145 W; 70.0 C'
row drill-sensor  'two looks in a row failed, or none came in time: unknown; 40.2 C'
row drill-wrong   'a wrong result: a compared result differs'
# Exactly at a limit is within it: 12.000 W and 2.400 A.
expect drill-at-edge 'held 306000000 Hz: at most 5.000 V, 1.904 A, 9.520 W' "$seen" \
    'held 408000000 Hz: at most 5.000 V, 2.400 A, 12.000 W' "$is_back" 'stage drill: passed' '!FALL BACK'
# The power controller refuses: not asked twice. Or it gives another rate.
expect drill-refuse "$rounded" 'asked for 408000000 Hz: refused, error -22' \
    'FALL BACK, the power controller: refused, error -22' "$is_back" "$cut" "$fell" '!rate read after it'
requests drill-refuse "$t1_requests
$raise
$back"
expect drill-other "$rounded" 'asked for 408000000 Hz: 400000000 Hz' \
    'FALL BACK, the power controller reports 400000000 Hz, and 408000000 Hz was promised' \
    "$is_back" "$cut" "$fell"
expect drill-read "$asked" 'rate read after it: 402000000 Hz' \
    'FALL BACK, the power controller reports 402000000 Hz, and 408000000 Hz was promised' \
    "$is_back" "$cut" "$fell"
# A rounding answer above the step: the step is not asked for.
expect drill-round-up "$before" "$held_306" 'round rate for 408000000 Hz: 612000000 Hz' \
    'step to 408000000 Hz is not asked for' 'stage drill: not raised; nothing was asked for' \
    "$no_set" '!FALL BACK' '!asked for 408000000'
# The stop rows, and a fall back that gets no answer.
expect drill-stop-w "$seen" 'asked for the rate before; read after it: 306000000 Hz' \
    'STOP, power at the module.s input: 5.400 V, 4.640 A, 25.056 W' 'fan: at full speed' "$cut" "$stopped"
expect drill-stop-a "$seen" "$is_back" 'STOP, current at the module.s input: 5.000 V, 4.800 A, 24.000 W' "$cut" "$stopped"
expect drill-stop-heat "$seen" "$is_back" 'STOP, temperature: .*; 85.0 C' "$cut" "$stopped"
expect drill-silent "$seen" 'FALL BACK, power at the module.s input' \
    'asked for the rate before; read after it: no answer, timeout' \
    'STOP, the request for the rate before was not answered or not held' "$cut" "$stopped"
# Without the sensor no rate is raised.
expect drill-no-sensor 'stage drill ends: the sensor does not answer. Without the sensor no rate is raised' \
    "$no_set" '!rate before the stage'
# After a fall back no launch runs in the boot.
expect drill-then-gpu "$fell" 'the GPU stays untouched: a stage fell back or stopped in this boot' '!GPU step'

if [ -n "$with_model" ]; then
    expect answer-alone 'Highest temperature' "$no_rate"
    expect answer-t0 "$t0_done" 'Highest temperature' '\[rate\] power: not measured'
    expect answer-t1 "$t1_looks" 'Highest temperature' \
        '\[rate\] power: VDD_IN at most 5.064 V, 1.016 A, 5.145 W, in [0-9]+ looks of which 0 failed'
    expect answer-after "$fell" 'No answer: a stage fell back or stopped in this boot' '!Highest temperature'
fi

aavmf_summary || echo firmware >> "$failures"
if [ -s "$failures" ]; then
    echo "FAIL: $(wc -l < "$failures") checks, logs in $logs"
    exit 1
fi
echo "PASS: stages T0 and T1 and the drill, $(find "$logs" -name '*.log' | wc -l) boots"
