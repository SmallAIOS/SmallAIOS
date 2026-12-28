#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# test-orin-gpu.sh — boot the kernel in QEMU with a pretend Orin GPU, and
# check that it does what the step file permits and stops where it should
# (OpenSpec orin-ga10b-compute-v1, steps 1 and 2). The hardware-independent
# part has its own tests in arch/nvidia/src/tegra234; this is about the real
# page tables, the real file system, the temperature monitor and the console.
#
# Usage: test-orin-gpu.sh <smallaios-uefi-virt-test.efi> [log directory]
#
# The image must be built with `--features cooling-test,orin-gpu`. What goes
# wrong is chosen by flags in the device tree, see arch/aarch64/src/gpu_test.rs.
# Needs qemu-system-aarch64, the AAVMF firmware, mtools and dtc. Runs JOBS
# boots at a time (default: half the processors). Each takes up to a minute.

set -uo pipefail

[ $# -ge 1 ] || { sed -n '/^# Usage/,/^$/p' "$0"; exit 2; }
efi=$1
logs=${2:-gpu-logs}
jobs=${JOBS:-$(( ($(nproc) + 1) / 2 ))}
[ -f "$efi" ] || { echo "FAIL: no $efi"; exit 1; }
mkdir -p "$logs"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
machine=virt,gic-version=3,acpi=off,virtualization=on
failures=$work/failures
: > "$failures"
fail() { echo "FAIL $1: $2" | tee -a "$failures"; }

img=$work/boot.img
dd if=/dev/zero of="$img" bs=1M count=64 status=none
mformat -F -v SMALLAIOS -i "$img" ::
mmd -i "$img" ::/EFI ::/EFI/BOOT
mcopy -i "$img" "$efi" ::/EFI/BOOT/BOOTAA64.EFI
qemu-system-aarch64 -M "$machine,dumpdtb=$work/virt.dtb" -cpu cortex-a72 -m 1G \
    -display none -nic none >/dev/null 2>&1
dtc -q -I dtb -O dts "$work/virt.dtb" > "$work/virt.dts"

good_node='gpu@17000000 { compatible = "nvidia,ga10b"; reg = <0x0 0x17000000 0x0 0x1000000 0x0 0x18000000 0x0 0x1000000>; };'

# boot <name> <content of the step file, "none" or "directory">
#      <GPU node, "good" or "none"> <flags[:temperatures]>
#      <pattern that ends the run> [seconds to go on after it, default 3]
boot() {
    local name=$1 step=$2 node=$3 flags=$4 until=$5 linger=${6:-3}
    local d=$work/$name log=$logs/$name.log temperatures=40250
    mkdir -p "$d"
    [ "$node" != good ] || node=$good_node
    [ "$node" != none ] || node=
    [ "$flags" = "${flags#*:}" ] || temperatures=${flags#*:}
    flags=${flags%%:*}
    sed 's/compatible = "linux,dummy-virt";/compatible = "linux,dummy-virt", "nvidia,tegra234";/
         $d' "$work/virt.dts" > "$d/test.dts"
    printf '%s\nsmallaios-test { flags = "%s"; temperatures = "%s"; };\n};\n' \
        "$node" "${flags//,/\", \"}" "${temperatures//,/\", \"}" >> "$d/test.dts"
    dtc -q -I dts -O dtb "$d/test.dts" > "$d/test.dtb" || fail "$name" "bad device tree"
    cp /usr/share/AAVMF/AAVMF_VARS.fd "$d/vars"
    cp "$img" "$d/img"
    case $step in
        none) ;;
        directory) mmd -i "$d/img" ::/gpu ::/gpu/step.txt ;;
        *)  printf "$step" > "$d/step.txt"
            mmd -i "$d/img" ::/gpu && mcopy -i "$d/img" "$d/step.txt" ::/gpu/step.txt ;;
    esac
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
    # `timeout` gives 124 when it had to end QEMU, and 0 when that ended itself.
    wait "$qemu" 2>/dev/null && [ "$ended" = timeout ] && ended=switched-off
    printf '\n[host] %s\n' "$ended" >> "$log"
    cat "$d/err" >> "$log"
    sed -i 's/\r$//' "$log"
}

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

run() {
    while [ "$(jobs -rp | wc -l)" -ge "$jobs" ]; do wait -n; done
    boot "$@" &
}

beat='heartbeat 3 '
ended='GPU step . of . (FAILED|done$)'
failed='FAILED'
done2='GPU step 2 of 2 done'
two='2\r\n'

run no-file       none       good none "$beat"
run zero          '0'        good none "$beat"
run empty         ''         good none "$beat"
run letters       '2x'       good none "$beat"
run negative      '\x2d1'    good none "$beat"
run too-high      '99'       good none "$beat"
run too-long      '2                    ' good none "$beat"
run directory     directory  good none "$beat"
run one           '1'        good none 'step 1 of 1' 
run good          "$two"     good none "$done2" 5
run no-node       "$two"     none none "$failed"
run disabled      "$two"     "${good_node/compatible/status = \"disabled\"; compatible}" none "$failed"
run elsewhere     "$two"     'gpu@18000000 { compatible = "nvidia,ga10b"; reg = <0x0 0x18000000 0x0 0x1000000>; };' none "$failed"
run window-empty  "$two"     good gpu-window-empty "$done2"
run window-partial "$two"    good gpu-window-partial "$failed"
run ask-silent    "$two"     good gpu-silent@state "$failed"
for what in power gpusys gpc rate; do
    run refuse-$what "$two"  good gpu-refuse@$what "$failed"
    run silent-$what "$two"  good gpu-silent@$what "$failed"
done
run refuse-fuse   "$two"     good gpu-refuse@fuse "$done2"
run rate-needs-on "$two"     good gpu-rate-needs-on "$done2"
run fast          "$two"     good gpu-fast "$failed"
run chip          "$two"     good gpu-chip "$failed"
run badf          "$two"     good gpu-badf "$failed"
run ones          "$two"     good gpu-ones "$failed"
run ring-stuck    "$two"     good gpu-ring-stuck "$failed"
run ring-fails    "$two"     good gpu-ring-fails "$failed"
run no-wpr        "$two"     good gpu-no-wpr "$failed"
run wpr-heap      "$two"     good gpu-wpr-heap "$failed"
# Work is refused from the start; and it is told to stop in the countdown.
run hot           "$two"     good none:90000 'Not started'
run gets-hot      "$two"     good none:40000,40000,40000,40000,40000,40000,96000 "$failed"
# Too warm for new work, or no temperature, in the countdown only. The second
# goes on until 30 s without one have passed: without GPU power that stops
# work, and the board stays on.
cool=40000,40000,40000,40000,40000,40000,40000
run gets-warm     "$two"     good none:$cool,90000 "$failed"
run lost          "$two"     good none:$cool,refuse 'heartbeat 42 '
# With GPU power it switches the board off.
run mute          "$two"     good gpu-mute 'nothing ends this run'
run blind         "$two"     good gpu-blind 'nothing ends this run'
run no-units      "$two"     good gpu-no-units "$done2"
wait

untouched='!(GPU step|GPU power|ask the power controller)'
never='!GPU REGISTER WITHOUT|PANIC|FATAL'
expect no-file   'No .gpu.step.txt: step limit 0, the GPU stays untouched' "$beat" "$untouched" "$never"
expect zero      'Step limit 0, the GPU stays untouched' "$beat" "$untouched" "$never"
expect empty     'it is empty: step limit 0, the GPU stays untouched' "$beat" "$untouched" "$never"
expect letters   'not one decimal number: step limit 0' "$beat" "$untouched" "$never"
expect negative  'not one decimal number: step limit 0' "$beat" "$untouched" "$never"
expect too-high  'it says 99, and this image knows steps up to 2: step limit 0' "$beat" "$untouched" "$never"
expect too-long  'longer than 16 bytes: step limit 0' "$beat" "$untouched" "$never"
expect directory 'step.txt: .*: step limit 0, the GPU stays untouched' "$beat" "$untouched" "$never"
expect one       'Step limit 1' 'power: state 1' 'step 1 of 1 done' 'heartbeat' '!power-up|>> .gpu.  (read|write|map|ask)' "$never"

reads='>> .gpu.  read'
expect good      'Step limit 2, from' 'Work is accepted' 'gpu node ok: 0x17000000, 16 MiB' 'window: ' \
    'step 1 of 2 done' '>> .gpu.  GPU power-up in 20 s. Cut the power now to stop' 'heartbeat' \
    'GPU power-up in 10 s' 'heartbeat' 'GPU power-up in 1 s' "switch the GPU's power on" 'GPUSYS clock on' \
    'FUSE clock on' 'map the register window' "$reads 0x000000" 'chip 17b' "$reads 0x820434" 'secure 0x1' \
    'clock GPC 0: off, set to 306000000 Hz' 'GPC clock switched on at 306000000 Hz' \
    'clock GPC 0: on, 306000000 Hz' '>> .gpu.  write 0xb81610' '>> .gpu.  write 0x12004c' 'register ring up' \
    'wpr1 0x47f000000 to 0x47f7e0000, size 0x7e0000' 'apart from all memory' 'gpcs 1, tpcs 4' "$done2" \
    'heartbeat .*temp_c=40.2 fan=full rotation=turning .*work=accepted' 'heartbeat' "$never" '!FAILED'
for name in no-node disabled elsewhere window-partial ask-silent; do
    expect $name 'GPU step 1 of 2 FAILED' 'No further GPU access in this boot. The board runs on' \
        'heartbeat .*work=accepted' '!power-up|>> .gpu.  (read|write|map|ask)' "$never"
done
expect no-node        'no nvidia,ga10b in the device tree'
expect disabled       'has it disabled'
expect elsewhere      'has it at 0x18000000, 0x1000000 bytes; this driver knows 0x17000000'
expect ask-silent     'no answer to the request .*timeout'
expect window-empty   'window: unmapped' 'window: 8 entries added' 'every page of the window was read' "$done2" "$never"
expect window-partial 'partly mapped window: 5 of 8 mapped before, same after, answer: part of the window is mapped' \
    'FAILED: register window: part of the window is mapped'
after=("No further GPU access in this boot" 'heartbeat .*work=accepted' "$never")
for name in power gpusys; do
    expect refuse-$name 'step 2 of 2 FAILED: the power controller refused .*error -22' "${after[@]}" "!$reads" '!map the'
    expect silent-$name 'step 2 of 2 FAILED: no answer .*timeout' "${after[@]}" "!$reads" '!map the'
done
for name in gpc rate; do
    expect refuse-$name "$reads 0x820c1c" 'step 2 of 2 FAILED: the power controller refused' "${after[@]}" '!>> .gpu.  write'
    expect silent-$name "$reads 0x820c1c" 'step 2 of 2 FAILED: no answer .*timeout' "${after[@]}" '!>> .gpu.  write'
done
expect rate-needs-on 'rate refused while off, error -22. OLD ORDER' 'GPC clock switched on at 918000000 Hz' \
    'clock GPC 0: on, 306000000 Hz' "$done2" "$never"
expect refuse-rate 'rate refused while off' 'GPC clock switched on'
expect silent-rate '!GPC clock switched on'
expect refuse-fuse 'FUSE clock refused, error -22. Going on' "$done2" "$never"
expect fast        'FAILED: the GPC 0 clock runs at 918000000 Hz' "${after[@]}" '!>> .gpu.  write'
expect chip        'FAILED: unexpected chip, identity 0xb7a000a1' "${after[@]}" "!$reads 0x82"
expect badf        'FAILED: fuse source isolation at 0x820410 does not answer, it reads 0xbadf1201' "${after[@]}"
expect ones        'FAILED: fuse source isolation at 0x820410 does not answer, it reads 0xffffffff' "${after[@]}"
expect ring-stuck  'FAILED: the register ring did not finish: .*reads 0x4, wanted 0; error status 0x1' "${after[@]}"
expect ring-fails  'FAILED: the register ring did not connect' "${after[@]}"
expect no-wpr      'FAILED: no protected memory .*signed loader cannot work' "${after[@]}"
expect wpr-heap    'FAILED: the protected memory .*too close to memory in use, free memory with the heap' "${after[@]}"
expect hot         'Not started, the GPU stays untouched: no work is accepted, the chip is too hot' "$untouched" "$never"
expect gets-hot    'power-up in 20 s' 'all work stops, too-hot' 'step 2 of 2 FAILED: told to stop: the chip is too hot' \
    'heartbeat' "!$reads" "!switch the GPU's power on" "$never"
closed=("!$reads" "!switch the GPU's power on" '!all work stops' "$never")
expect gets-warm   'power-up in 20 s' 'no new work, too-hot' 'power-up in 1 s' \
    'step 2 of 2 FAILED: no new work is accepted: the chip is too hot' 'heartbeat' "${closed[@]}"
expect lost        'power-up in 20 s' 'no new work, temperature-unknown' 'power-up in 1 s' \
    "step 2 of 2 FAILED: no new work is accepted: the chip's temperature is not known" \
    'all work stops, temperature-unknown' 'heartbeat 42 .*temp_c=unknown' 'stopped-by-test' \
    "!$reads" "!switch the GPU's power on" '!CRITICAL|\[power\]' "$never"
# The last reading is from second 20 or 21.
off=('heartbeat 48 .*temp_c=unknown' 'CRITICAL: temperature-unknown' 'Switching off: the temperature was unknown' \
    'PSCI SYSTEM_OFF' '\[host\] switched-off' '!heartbeat 5[4-9]' "$never")
expect mute        "switch the GPU's power on" 'step 2 of 2 FAILED: no answer .*timeout' \
    'no new work, temperature-unknown' "${off[@]}" "!$reads"
expect blind       "switch the GPU's power on" "$done2" 'no new work, temperature-unknown' "${off[@]}"
expect no-units    'wpr1 0x47f000000' 'apart from all memory' \
    'gpcs 1, tpcs unknown: no answer, the register reads 0xbadf1201' "$done2" "$never" '!FAILED'

if [ -s "$failures" ]; then
    echo "FAIL: $(wc -l < "$failures") checks, logs in $logs"
    exit 1
fi
echo "PASS: GPU steps 1 and 2, $(find "$logs" -name '*.log' | wc -l) boots"
