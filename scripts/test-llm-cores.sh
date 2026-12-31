#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# test-llm-cores.sh — have the kernel answer a prompt in QEMU on one core and
# then on several, and compare (OpenSpec orin-baremetal-llm-cpu-v1, task 5.3;
# orin-llm-speed-v1, stage S5).
#
# Usage: test-llm-cores.sh tiny <smallaios-uefi-virt-test.efi> <model directory> [log directory] [boot...]
#        test-llm-cores.sh real <smallaios-uefi-virt-test.efi> <model directory> [log directory] [cores...]
#
# `tiny` takes the model of onnx-rt/tests/fixtures/granite-tiny, with a
# SHA256SUMS, and an image built with `--features cooling-test,llm,more-cores`.
# Every boot is one machine: so many cores, entered at EL2 or EL1, a line
# `cores N` in \gpu\stages.txt or none, and at most one thing that goes wrong.
# With names of boots after the log directory, only those run.
# `real` takes Granite 4.0 350M, made by make-model-dir.py, and an image built
# with `--features uefi-virt-test,llm,more-cores`; one boot for each number of
# cores (1 2 4 8 if none is named), one at a time, a few minutes each. Every
# boot has a line `cores N`, the one on one core too, so each prints the sum
# of its logits, and all sums must be one.
#
# JOBS (default 3) boots run at once. A machine with several cores gets one
# host thread (`-accel tcg,thread=single`): an idle core spins in QEMU, and
# eight of them would keep eight host threads busy. THREAD=multi gives each
# core a thread of its own; then use JOBS=1.
# Needs qemu-system-aarch64, the AAVMF firmware, mtools, dtc and python3.

set -uo pipefail

[ $# -ge 3 ] || { sed -n '/^# Usage/,/^$/p' "$0"; exit 2; }
kind=$1
efi=$2
model=$3
logs=${4:-llm-cores-logs}
shift $(($# < 4 ? $# : 4))
only=" $* "
jobs=${JOBS:-3}
thread=${THREAD:-single}
fixtures=$(dirname "$0")/../onnx-rt/tests/fixtures
[ -f "$efi" ] && [ -f "$model/SHA256SUMS" ] || { echo "FAIL: $efi or a list in $model is missing"; exit 1; }
mkdir -p "$logs"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

wanted() { [ "$only" = "  " ] || [ "${only#* "$1" }" != "$only" ]; }

# tree <cores> <on|off>   The device tree of that machine, as text.
tree() {
    local dts=$work/virt-$1-$2.dts
    if [ ! -s "$dts" ]; then
        qemu-system-aarch64 -M "virt,gic-version=3,acpi=off,virtualization=$2,dumpdtb=$dts.dtb" \
            -cpu cortex-a72 -smp "$1" -m 3G -display none -nic none >/dev/null 2>&1
        dtc -q -I dtb -O dts "$dts.dtb" > "$dts"
    fi
    echo "$dts"
}

# boot <name> <cores of the machine> <on|off: entered at EL2 or EL1>
#      <line of the stage file, or ""> <time limit in seconds>
#      [temperatures; without them the machine is no Orin] [more flags]
#      [sed script for the device tree]
# Ends two heartbeats after "Highest temperature", or 3 s after a fatal error.
boot() {
    local name=$1 smp=$2 el2=$3 stage=$4 limit=$5 temperatures=${6:-} more=${7:-} change=${8:-}
    wanted "$name" || return 0
    local d=$work/$name log=$logs/$name.log
    mkdir -p "$d"
    cp "$(tree "$smp" "$el2")" "$d/test.dts"
    if [ -n "$temperatures" ]; then
        sed -i 's/compatible = "linux,dummy-virt";/compatible = "linux,dummy-virt", "nvidia,tegra234";/' "$d/test.dts"
    fi
    [ -z "$change" ] || sed -i -E "$change" "$d/test.dts"
    if [ "$kind" = tiny ]; then
        sed -i '$d' "$d/test.dts"
        printf 'smallaios-test { flags = "llm-tiny", "smp-all"%s; temperatures = "%s"; speeds = "5000"; };\n};\n' \
            "${more:+, \"${more//,/\", \"}\"}" "${temperatures//,/\", \"}" >> "$d/test.dts"
    fi
    dtc -q -I dts -O dtb "$d/test.dts" > "$d/test.dtb" || { echo "FAIL $name: the device tree does not compile"; touch "$work/failed"; return; }
    truncate -s $(($(du -sLm "$model" | cut -f1) + 100))M "$d/img"
    mformat -F -v SMALLAIOS -i "$d/img" ::
    mmd -i "$d/img" ::/EFI ::/EFI/BOOT
    mcopy -i "$d/img" "$efi" ::/EFI/BOOT/BOOTAA64.EFI
    mcopy -s -i "$d/img" "$model" ::/model
    if [ -n "$stage" ]; then
        printf '# stages of this stick\r\n%s\r\n' "$stage" > "$d/stages.txt"
        mmd -i "$d/img" ::/gpu
        mcopy -i "$d/img" "$d/stages.txt" ::/gpu/stages.txt
    fi
    cp /usr/share/AAVMF/AAVMF_VARS.fd "$d/vars"
    local accel=()
    [ "$smp" = 1 ] || accel=(-accel "tcg,thread=$thread")
    local try
    for try in 1 2 3; do
        : > "$log"
        timeout "$limit" qemu-system-aarch64 -M "virt,gic-version=3,acpi=off,virtualization=$el2" \
            -cpu cortex-a72 -smp "$smp" "${accel[@]}" -m 3G \
            -display none -nic none -monitor none -dtb "$d/test.dtb" \
            -drive if=pflash,format=raw,readonly=on,file=/usr/share/AAVMF/AAVMF_CODE.fd \
            -drive if=pflash,format=raw,file="$d/vars" \
            -drive if=none,format=raw,file="$d/img",id=hd0 \
            -device virtio-blk-pci,drive=hd0 -serial "file:$log" >"$d/err" 2>&1 &
        local qemu=$! fatal=0
        while kill -0 "$qemu" 2>/dev/null; do
            sleep 0.2
            ! tail -n "+$(grep -anF -m1 -- 'Highest temperature' "$log" | cut -d: -f1 | grep . || echo 999999)" "$log" |
                grep -a 'heartbeat' | sed -n 2p | grep -q . || kill "$qemu" 2>/dev/null
            if grep -aqE 'other cores stopped|^\[exc\] halted|PANIC' "$log"; then
                fatal=$((fatal + 1))
                [ "$fatal" -lt 15 ] || kill "$qemu" 2>/dev/null
            fi
        done
        wait "$qemu" 2>/dev/null
        # A boot in which our kernel printed nothing is the test set-up's
        # fault under load. Only such a boot is repeated, and it is said.
        if grep -aq 'SmallAIOS' "$log"; then
            break
        fi
        echo "NOTE $name: boot $try showed nothing of our kernel; repeated"
        cp "$log" "$logs/$name.silent-$try.log"
    done
    cat "$d/err" >> "$log"
    sed -i 's/\r$//' "$log"
}

fail() { echo "FAIL $1: $2"; touch "$work/failed"; }

# has <name> <pattern>...   Lines with these are in the log, in this order.
# A pattern starting with "!" must not be anywhere.
has() {
    local name=$1 from=1 line p
    wanted "$name" || return 1
    shift
    for p in "$@"; do
        if [ "${p#!}" != "$p" ]; then
            ! grep -aqE -- "${p#!}" "$logs/$name.log" || { fail "$name" "found '${p#!}'"; return 1; }
            continue
        fi
        line=$(tail -n "+$from" "$logs/$name.log" | grep -anE -m1 -- "$p" | cut -d: -f1)
        [ -n "$line" ] || { fail "$name" "no '$p' after line $from"; return 1; }
        from=$((from + line))
    done
    echo "PASS $name"
}

# answers <name> <reference.json> <cores that compute, 1 for the first
#         answer alone, or 1+sum if the stage file says `cores 1`> <ms>
# The first answer is the reference's: prompt, tokens and text. With more
# cores the second one has the same tokens, both sums of the logits are equal,
# and the kernel found every logit equal. Every product that is large enough
# was shared, $products of them, and exactly so many cores wrote rows of them
# as the answer says it was worked out on. Every line of the console is whole,
# and the monitor was never away for more than <ms>.
answers() {
    wanted "$1" || return 0
    python3 -I - "$logs/$1.log" "$2" "$3" "$4" "$products" <<'PY' || fail "$1" "not the reference answer on every core"
import json, re, sys
log = open(sys.argv[1], encoding="utf-8", errors="replace").read()
reference = json.load(open(sys.argv[2]))
reference = reference.get("chat", reference)
cores, _, with_sum = sys.argv[3].partition("+")
cores, limit, products = int(cores), int(sys.argv[4]), int(sys.argv[5])
def numbers(what):
    return json.loads(re.search(rf"^\[llm\]  {what}: (\[.*\])$", log, re.M).group(1))
def text(part):
    lines = re.findall(r"^\[llm\] ([|>]) (.*)$", part, re.M)
    return "".join(("\n" if i and mark == "|" else "") + t for i, (mark, t) in enumerate(lines))
expected = reference["generated_ids"]
if "End of answer: the model ended it" in log:
    expected = expected[:-1]
assert numbers("Prompt tokens") == reference["prompt_ids"], "prompt"
assert numbers("Answer tokens") == expected, "tokens"
produced, whole = log.split("[llm]  End of answer")
assert text(produced) == reference["generated_text"], ("produced", text(produced))
assert text(whole) == reference["generated_text"], ("whole", text(whole))
rates = re.findall(r"^\[llm\]  Answer: \d+ tokens, (\d+) steps in (\d+) ms, (\S+) tokens/s, on (.*)$", log, re.M)
assert rates[0][3] == "1 core", rates
assert int(rates[0][0]) == len(reference["generated_ids"]) - 1, "steps"
longest = re.search(r"Longest time between two checks: (\d+) ms while loading, (\d+) ms while", log).groups()
assert all(0 < int(ms) <= limit for ms in longest), ("longest", longest)
started = log[log.index("[llm]  Tokenizer read"):]
for line in started.splitlines():
    assert re.match(r"$|\[(llm|tick|temp|fan|test|scrn|smp)\]|qemu-system", line), ("broken line", line)
sums = re.findall(r"^\[llm\]  Logits sha256 on (\d+) cores?: ([0-9a-f]{64})$", log, re.M)
if cores == 1:
    assert len(rates) == 1, rates
    assert "bits of the answer" not in log and "Products shared" not in log
    if with_sum:
        assert [n for n, _ in sums] == ["1"] and log.count("sha256") == 1, sums
        print(f"  sha256 {sums[0][1]}")
    else:
        assert "sha256" not in log
else:
    assert len(rates) == 2 and rates[1][3].startswith(f"{cores} cores"), rates
    assert numbers(f"Answer tokens on {cores} cores") == expected, "tokens on all cores"
    assert [n for n, _ in sums] == ["1", str(cores)] and sums[0][1] == sums[1][1], sums
    positions = int(re.search(r"^\[llm\]  Logits: (\d+) positions have the bits of the answer on 1 core$", log, re.M).group(1))
    assert positions == min(8, len(expected) + 1), positions
    # Not "some were shared": all of them, and by all the cores.
    shared = re.search(r"^\[llm\]  Products shared with other cores: (\d+) of (\d+) that are large enough$", log, re.M).groups()
    assert shared == (str(products), str(products)), ("products shared", shared, products)
    rows = re.search(r"^\[smp\]  Rows of shared products by core: (.*)$", log, re.M).group(1)
    rows = {int(core): int(count) for core, count in (entry.split(": ") for entry in rows.split(", "))}
    assert rows[0] > 0 and sum(1 for count in rows.values() if count > 0) == cores, ("rows by core", rows)
    assert "were to compute" not in log
    away = int(re.search(rf"^\[llm\]  Longest time between two checks on {cores} cores: (\d+) ms$", log, re.M).group(1))
    assert 0 < away <= limit, ("longest on all cores", away)
    assert "WRONG" not in log
    print(f"  sha256 {sums[1][1]}")
print("  " + "\n  ".join(l for l in log.splitlines() if re.match(r"\[llm\]  (Prompt( on \d+ cores)?: \d|Answer: |Longest|Products)|\[smp\]  (Core|\d+ cores|Most|Rows|No further)", l)))
PY
}

# Runs at most $jobs boots at once.
running=0
start() {
    boot "$@" &
    running=$((running + 1))
    if [ "$running" -ge "$jobs" ]; then
        wait -n
        running=$((running - 1))
    fi
}

if [ "$kind" = real ]; then
    [ "$only" != "  " ] || only=" 1 2 4 8 "
    reference=$fixtures/granite-4.0-350m/reference.json
    # So many of Granite 4.0 350M's products for the recorded question have
    # 2^20 multiply-adds or more.
    products=1296
    expected=0
    for n in $only; do
        boot "$n" "$n" on "cores $n" "${LIMIT:-2400}"
        has "$n" 'Model in memory' 'End of answer: the model ended it' 'Highest temperature: not known' 'heartbeat' '!WRONG|FATAL|PANIC'
        if [ "$n" = 1 ]; then
            answers 1 "$reference" 1+sum 10000
            expected=$((expected + 1))
        else
            answers "$n" "$reference" "$n" 10000
            expected=$((expected + 2))
        fi
    done
    # One sum from the boot on one core, two from each other boot: its answer
    # on one core and the one on all of them.
    sums=$(for n in $only; do grep -ahoE 'Logits sha256 on [0-9]+ cores?: [0-9a-f]{64}' "$logs/$n.log"; done | awk '{ print $NF }' | sort | uniq -c)
    echo "Sums of logits in the boots on$only cores: $sums"
    [ "$(echo "$sums" | wc -l)" = 1 ] && [ "$(echo "$sums" | awk '{ print $1 }')" = "$expected" ] ||
        fail real "not one sum of logits, $expected times"
    [ ! -e "$work/failed" ] || exit 1
    echo "PASS: the reference answer from the real model, on$only cores"
    exit
fi

tiny=$fixtures/granite-tiny/reference.json
orin=40250
# The tiny model's products for its question. With `smp-all` each is shared.
products=148
# One core, and nothing asked for: today's boot, also when the machine has more.
start one       1 on  ""        90
start one-of-8  8 on  ""        120
start alone     1 on  "cores 4" 90
# One core asked for by name: the same boot, and the sum of its logits.
start asked-one 1 on  "cores 1" 90
# Entered at EL2, as on the Orin, and at EL1.
start el2-2     2 on  "cores 2" 120
start el2-4     4 on  "cores 4" 150 "$orin"
start el2-8     8 on  "cores 8" 240
start el1-2     2 off "cores 2" 120
start el1-8     8 off "cores 8" 240
start more      4 on  "cores 8" 150
start fewer     8 on  "cores 3" 150
# What the device tree and the firmware may say. Not what `/psci` says: QEMU
# writes that node itself, whatever tree it is given, so its refusals are
# tested on the host (kernel/src/cores/psci.rs).
start refused   4 on  "cores 8" 150 "" "" 's/^(\s*)cpu@1 \{/\1cpu@9 { reg = <0x09>; enable-method = "psci"; compatible = "arm,cortex-a72"; device_type = "cpu"; };\n\1cpu@1 {/'
start not-a-number 4 on "cores many" 90
# A core that does not start, comes late, or is another kind of core.
start lost      4 on  "cores 4" 150 "" smp-lost@2
start late      4 on  "cores 4" 150 "" smp-late@2
start rounding  4 on  "cores 4" 150 "" smp-fpcr@2
start lost-all  2 on  "cores 2" 120 "" smp-lost@1
# A worker that fails. With the Orin's stand-in the fan has the last word.
start fault     4 on  "cores 4" 120 "$orin" smp-fault@1
start fault-el1 4 off "cores 4" 120 "" smp-fault@3
start fault-el2 4 on  "cores 4" 120 "" smp-hvc@1
start panic     4 on  "cores 4" 120 "" smp-panic@2
start stack     4 on  "cores 4" 120 "" smp-stack@1
start slow      4 on  "cores 4" 150 "" smp-slow@1
start stuck     4 on  "cores 4" 120 "$orin" smp-stuck@1
start first     4 on  "cores 4" 120 "$orin" brk@shared
# A worker that fails while it has no job, with no other worker to notice it
# in: between two products, which `llm-slow` holds 20 ms apart, and after the
# answer. And one that asks the heap.
start idle-fault 2 on "cores 2" 120 "" smp-idle-fault@1,llm-slow
start end-fault 2 on  "cores 2" 120 "" smp-end-fault@1
start alloc     4 on  "cores 4" 120 "" smp-alloc@2
# Heat while the cores compute: `cores` holds the list until they have worked
# out a product. In `hot` one core then waits before its part, so that the
# order to stop comes in the middle of a product.
start hot       4 on  "cores 4" 150 "$orin,cores,96000" smp-slow@1
start hot-between 4 on "cores 4" 150 "$orin,cores,96000" llm-slow
start warm      4 on  "cores 4" 150 "$orin,cores,86000,86000,86000,$orin" llm-slow
wait

none='!\[smp\]|sha256|WRONG|FATAL|PANIC'
has one 'prompt.txt: none' 'End of answer' 'Highest temperature: not known' 'heartbeat' "$none" && answers one "$tiny" 1 1000
has one-of-8 'End of answer' 'Highest temperature: not known' 'heartbeat' "$none" && answers one-of-8 "$tiny" 1 1000
has alone 'End of answer' 'Asked for 4 cores\. Device tree: 1 core\. The answer stays on 1 core' 'Highest temperature' 'heartbeat' \
    '!Core [0-9]|sha256|WRONG|FATAL|PANIC' && answers alone "$tiny" 1 1000
has asked-one 'End of answer' '\[llm\]  Logits sha256 on 1 core: [0-9a-f]{64}$' 'Highest temperature: not known' 'heartbeat' \
    '!\[smp\]|WRONG|FATAL|PANIC' && answers asked-one "$tiny" 1+sum 1000

# equal <name> <cores of the machine> <cores that compute> <smc|hvc> <level>
equal() {
    local name=$1 listed=$2 n=$3 method=$4 level=$5 core lines=()
    for core in $(seq 1 $((n - 1))); do
        lines+=("\[smp\]  Core $core \(0x$core\) runs after [0-9]+ ms, entered at EL$level$")
    done
    has "$name" 'End of answer' "\[smp\]  Asked for [0-9] cores\. Device tree: $listed cores, PSCI 1\.[0-9] by $method$" \
        "${lines[@]}" "\[smp\]  $n cores compute: 0(, [1-7])+\. Rows are shared from 0 products on$" \
        "Answer: .* tokens/s, on $n cores$" 'Logits: [0-9]+ positions have the bits of the answer on 1 core' \
        'Highest temperature' "\[smp\]  $((n - 1)) cores? retired$" \
        '\[smp\]  Most stack used by a worker: [1-8] KiB of 64 KiB' 'heartbeat' '!WRONG|FATAL|PANIC|NOT STARTED|LEFT OUT' && answers "$name" "$tiny" "$n" 1000
}
equal el2-2 2 2 smc 2
equal el2-4 4 4 smc 2
equal el2-8 8 8 smc 2
equal el1-2 2 2 hvc 1
equal el1-8 8 8 hvc 1
equal more  4 4 smc 2
equal fewer 8 3 smc 2
# All of these computed the same answer, and so did the boot that was asked
# for one core: one sum of logits in all of them, on 1, 2, 3, 4 and 8 cores.
if [ "$only" = "  " ]; then
    sums=$(grep -ahoE 'Logits sha256 on [0-9]+ cores?: [0-9a-f]{64}' "$logs"/{asked-one,el2-2,el2-4,el2-8,el1-2,el1-8,more,fewer}.log | awk '{ print $NF }' | sort | uniq -c)
    [ "$(echo "$sums" | wc -l)" = 1 ] && [ "$(echo "$sums" | awk '{ print $1 }')" = 15 ] ||
        fail sums "not one sum of logits in eight boots: $sums"
fi

has refused 'Device tree: 5 cores' 'Core 1 \(0x9\) NOT STARTED: the firmware answered -2, invalid parameters\. Left out' \
    'Core 2 \(0x1\) runs' 'Core 4 \(0x3\) runs' '\[smp\]  4 cores compute: 0, 2, 3, 4\.' 'on 4 cores$' \
    'Highest temperature' 'heartbeat' '!WRONG|FATAL|PANIC' && answers refused "$tiny" 4 1000
stays='!Core [0-9]|sha256|WRONG|FATAL|PANIC|Asked for'
has not-a-number 'stages\.txt: its line "cores" is not a number from 1 to 8\. One core' 'End of answer' 'heartbeat' "$stays" &&
    answers not-a-number "$tiny" 1 1000

has lost 'Core 1 \(0x1\) runs' 'Core 2 \(0x2\) NOT STARTED: nothing from it in 2000 ms\. Left out' 'Core 3 \(0x3\) runs' \
    '\[smp\]  3 cores compute: 0, 1, 3\.' 'on 3 cores$' '\[smp\]  2 cores retired' 'heartbeat' '!WRONG|FATAL|PANIC' &&
    answers lost "$tiny" 3 1000
# It comes after 3 s, finds that nobody waits, and is never heard of.
has late 'Core 2 \(0x2\) NOT STARTED: nothing from it in 2000 ms\. Left out' '\[smp\]  3 cores compute: 0, 1, 3\.' \
    'on 3 cores$' 'Highest temperature' '\[smp\]  2 cores retired' 'heartbeat' '!WRONG|FATAL|PANIC|Core 2 .*runs' &&
    answers late "$tiny" 3 1000
has rounding 'Core 2 \(0x2\) LEFT OUT: FPCR 0xc00000 is not core 0.s 0x0' '\[smp\]  3 cores compute: 0, 1, 3\.' \
    'on 3 cores$' '\[smp\]  3 cores retired' 'heartbeat' '!WRONG|FATAL|PANIC' && answers rounding "$tiny" 3 1000
# Nobody came: it is said, and the boot is the one on one core.
has lost-all 'End of answer' 'Core 1 \(0x1\) NOT STARTED: nothing from it in 2000 ms\. Left out' \
    '\[smp\]  No further core computes\. The answer stays on 1 core$' 'Highest temperature' 'heartbeat' \
    '!sha256|WRONG|FATAL|PANIC|cores compute|retired' && answers lost-all "$tiny" 1 1000

# After a fatal error nothing goes on: no answer on more cores, no heartbeat.
dead='!Answer tokens on|bits of the answer|cores? retired'
quiet() { # <name>   No heartbeat after the fatal line.
    wanted "$1" || return 0
    ! sed -n '/FATAL/,$p' "$logs/$1.log" | grep -aq heartbeat || fail "$1" "a heartbeat after the fatal error"
}
has fault 'End of answer' '\[smp\]  4 cores compute' \
    '\[smp\]  FATAL: core 1 \(0x1\) faulted at EL1, slot 4: esr=0x96[0-9a-f]+ \(data-abort\) elr=0x[0-9a-f]+ far=0x800000000000 spsr=0x[0-9a-f]+ lr=0x[0-9a-f]+ sp=0x[0-9a-f]+$' \
    '\[smp\]  The answer is not used\. 3 of 3 other cores stopped' 'Full speed, and nothing else runs' "$dead" && quiet fault
has fault-el1 '\[smp\]  FATAL: core 3 \(0x3\) faulted at EL1, slot 4: .*far=0x800000000000' \
    '\[smp\]  The answer is not used\. 3 of 3 other cores stopped' "$dead" && quiet fault-el1
has fault-el2 '\[smp\]  FATAL: core 1 \(0x1\) faulted at EL2, slot 8: esr=0x5a00005a \(hvc\)' \
    '\[smp\]  The answer is not used\. 3 of 3 other cores stopped' "$dead" && quiet fault-el2
has panic '\[smp\]  FATAL: core 2 \(0x2\) panicked at arch.aarch64.src.cores\.rs:[0-9]+$' \
    '\[smp\]  The answer is not used\. 3 of 3 other cores stopped' "$dead" && quiet panic
has stack '\[smp\]  FATAL: core 1 \(0x1\) has used its stack down to the last 16 KiB' \
    '\[smp\]  The answer is not used\. 3 of 3 other cores stopped' "$dead" && quiet stack
# The slow one listens: no fatal error, no answer, and the kernel goes on.
has slow '\[smp\]  4 cores compute' \
    '\[smp\]  Core 1 \(0x1\) overran 2000 ms and stopped after 0 rows of [a-z_.0-9]+\. No more rows are shared in this boot' \
    '\[llm\]  No answer: .*core 1 overran' 'Highest temperature' '\[smp\]  3 cores retired' 'heartbeat' \
    '!FATAL|PANIC|WRONG|bits of the answer'
if wanted slow; then
    grep -aoE 'heartbeat [0-9]+' "$logs/slow.log" | awk '{ if ($2 > last + 2) gap = 1; last = $2 } END { exit gap }' ||
        fail slow "heartbeats are missing while it waited for the slow core"
fi
has stuck '\[smp\]  FATAL: core 1 \(0x1\) did not stop within 2[0-9]{3} ms: 0 rows of [a-z_.0-9]+$' \
    '\[smp\]  The answer is not used\. 2 of 3 other cores stopped' 'Full speed, and nothing else runs' "$dead" && quiet stuck
has first '\[smp\]  4 cores compute' '\[exc\] FATAL slot=4 .*\(brk\)' '\[smp\]  3 of 3 other cores stopped' \
    'Full speed, and nothing else runs' "$dead" '!The answer is not used'
# With one worker there is no product any more that it could be missed in.
has idle-fault 'End of answer' '\[smp\]  2 cores compute' \
    '\[smp\]  FATAL: core 1 \(0x1\) faulted at EL1, slot 4: .*far=0x800000000000' \
    '\[smp\]  The answer is not used\. 1 of 1 other cores stopped' "$dead" && quiet idle-fault
# The answer was there already. The core is not counted as one that left.
has end-fault 'on 2 cores$' 'bits of the answer on 1 core' 'Highest temperature' \
    '\[smp\]  FATAL: core 1 \(0x1\) faulted at EL1, slot 4: .*far=0x800000000000' \
    '\[smp\]  The answer is not used\. 1 of 1 other cores stopped' '!cores? retired' && quiet end-fault
has alloc '\[smp\]  4 cores compute' '\[smp\]  FATAL: core 2 \(0x2\) panicked at kernel.src.mem.global\.rs:[0-9]+$' \
    '\[smp\]  The answer is not used\. 3 of 3 other cores stopped' "$dead" && quiet alloc

has hot 'End of answer' '\[smp\]  4 cores compute' 'WARNING: all work stops, too-hot' \
    '\[smp\]  All work stops: 3 cores idle after [0-9]+ us' 'Answer ended early: stopped, too-hot' \
    'Highest temperature: 96\.0 C' '\[smp\]  3 cores retired' 'heartbeat .*work=too-hot' '!FATAL|PANIC|WRONG|bits of the answer'
has warm 'End of answer' '\[smp\]  4 cores compute' 'WARNING: no new work, too-hot' \
    '\[smp\]  No new work, too-hot: the rest of this answer on 1 core' \
    'Answer: .* tokens/s, on 4 cores until step [0-9]+, then on 1 core$' \
    'Logits: [0-9]+ positions have the bits of the answer on 1 core' 'Highest temperature: 86\.0 C' 'heartbeat' \
    '!FATAL|PANIC|WRONG'
# Between two products nobody has a part, so there is nothing to say about cores.
has hot-between 'End of answer' '\[smp\]  4 cores compute' 'WARNING: all work stops, too-hot' \
    'Answer ended early: stopped, too-hot' 'Highest temperature: 96\.0 C' '\[smp\]  3 cores retired' \
    'heartbeat .*work=too-hot' '!FATAL|PANIC|WRONG|bits of the answer'
if wanted warm; then
    one=$(grep -ac 'the rest of this answer on 1 core' "$logs/warm.log")
    [ "$one" = 1 ] || fail warm "said $one times that the answer goes on alone"
fi

[ ! -e "$work/failed" ] || exit 1
echo "PASS: language model on more cores"
