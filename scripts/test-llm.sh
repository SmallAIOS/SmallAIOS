#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# test-llm.sh — have the kernel answer a prompt in QEMU, and compare tokens
# and text with the recorded ones of the reference implementation (OpenSpec
# orin-baremetal-llm-cpu-v1).
#
# Usage: test-llm.sh tiny <smallaios-uefi-virt-test.efi> <model directory> [log directory]
#        test-llm.sh real <smallaios-uefi-virt-test.efi> <model directory> [log directory]
#
# `tiny` takes the model of onnx-rt/tests/fixtures/granite-tiny, with a
# SHA256SUMS, and an image built with `--features cooling-test,llm`. It also
# makes a pretend chip too hot before and during the answer, and gives the
# kernel models it cannot run. `real` takes Granite 4.0 350M, made by
# make-model-dir.py, and an image built with `--features uefi-virt-test,llm`;
# it takes a few minutes, because QEMU is slow.
# Needs qemu-system-aarch64, the AAVMF firmware, mtools, dtc and python3.

set -uo pipefail

[ $# -ge 3 ] || { sed -n '/^# Usage/,/^$/p' "$0"; exit 2; }
kind=$1
efi=$2
model=$3
logs=${4:-llm-logs}
fixtures=$(dirname "$0")/../onnx-rt/tests/fixtures
[ -f "$efi" ] && [ -f "$model/SHA256SUMS" ] || { echo "FAIL: $efi or a list in $model is missing"; exit 1; }
mkdir -p "$logs"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
machine=virt,gic-version=3,acpi=off,virtualization=on
qemu-system-aarch64 -M "$machine,dumpdtb=$work/virt.dtb" -cpu cortex-a72 -m 3G \
    -display none -nic none >/dev/null 2>&1
dtc -q -I dtb -O dts "$work/virt.dtb" > "$work/virt.dts"

# boot <name> <model directory> <time limit in seconds> <text that ends the
#      boot> [temperatures; without them the machine is no Orin] [more flags]
boot() {
    local name=$1 from=$2 limit=$3 until=$4 temperatures=${5:-} more=${6:-}
    local d=$work/$name log=$logs/$name.log
    mkdir -p "$d"
    cp "$work/virt.dts" "$d/test.dts"
    if [ -n "$temperatures" ]; then
        sed -i 's/compatible = "linux,dummy-virt";/compatible = "linux,dummy-virt", "nvidia,tegra234";/' "$d/test.dts"
    fi
    if [ "$kind" = tiny ]; then
        sed -i '$d' "$d/test.dts"
        printf 'smallaios-test { flags = "llm-tiny"%s; temperatures = "%s"; speeds = "5000"; };\n};\n' \
            "${more:+, \"$more\"}" "${temperatures//,/\", \"}" >> "$d/test.dts"
    fi
    dtc -q -I dts -O dtb "$d/test.dts" > "$d/test.dtb"
    truncate -s $(($(du -sLm "$from" | cut -f1) + 100))M "$d/img"
    mformat -F -v SMALLAIOS -i "$d/img" ::
    mmd -i "$d/img" ::/EFI ::/EFI/BOOT
    mcopy -i "$d/img" "$efi" ::/EFI/BOOT/BOOTAA64.EFI
    mcopy -s -i "$d/img" "$from" ::/model
    cp /usr/share/AAVMF/AAVMF_VARS.fd "$d/vars"
    : > "$log"
    timeout "$limit" qemu-system-aarch64 -M "$machine" -cpu cortex-a72 -m 3G \
        -display none -nic none -monitor none -dtb "$d/test.dtb" \
        -drive if=pflash,format=raw,readonly=on,file=/usr/share/AAVMF/AAVMF_CODE.fd \
        -drive if=pflash,format=raw,file="$d/vars" \
        -drive if=none,format=raw,file="$d/img",id=hd0 \
        -device virtio-blk-pci,drive=hd0 -serial "file:$log" >"$d/err" 2>&1 &
    local qemu=$!
    while kill -0 "$qemu" 2>/dev/null; do
        sleep 0.2
        # Two more heartbeats show that the kernel goes on.
        ! tail -n "+$(grep -anF -m1 -- "$until" "$log" | cut -d: -f1 | grep . || echo 999999)" "$log" |
            grep -a 'heartbeat' | sed -n 2p | grep -q . || kill "$qemu" 2>/dev/null
    done
    wait "$qemu" 2>/dev/null
    cat "$d/err" >> "$log"
    sed -i 's/\r$//' "$log"
}

fail() { echo "FAIL $1: $2"; touch "$work/failed"; }

# has <name> <pattern>...   Lines with these are in the log, in this order.
# A pattern starting with "!" must not be anywhere.
has() {
    local name=$1 from=1 line p
    shift
    for p in "$@"; do
        if [ "${p#!}" != "$p" ]; then
            ! grep -aqE -- "${p#!}" "$logs/$name.log" || { fail "$name" "found '${p#!}'"; return; }
            continue
        fi
        line=$(tail -n "+$from" "$logs/$name.log" | grep -anE -m1 -- "$p" | cut -d: -f1)
        [ -n "$line" ] || { fail "$name" "no '$p' after line $from"; return; }
        from=$((from + line))
    done
    echo "PASS $name"
}

# same <name> <reference.json>   Prompt, tokens and text are the reference's,
# the text both as it was produced and in one piece, and every line of the
# console is whole.
same() {
    python3 -I - "$logs/$1.log" "$2" <<'PY' || fail "$1" "not the reference answer"
import json, re, sys
log = open(sys.argv[1], encoding="utf-8", errors="replace").read()
reference = json.load(open(sys.argv[2]))
reference = reference.get("chat", reference)
def numbers(what):
    return json.loads(re.search(rf"^\[llm\]  {what}: (\[.*\])$", log, re.M).group(1))
def text(part):
    lines = re.findall(r"^\[llm\] ([|>]) (.*)$", part, re.M)
    return "".join(("\n" if i and mark == "|" else "") + t for i, (mark, t) in enumerate(lines))
expected = reference["generated_ids"]
ended = "End of answer: the model ended it" in log
if ended:
    expected = expected[:-1]
assert numbers("Prompt tokens") == reference["prompt_ids"], "prompt"
assert numbers("Answer tokens") == expected, "tokens"
produced, whole = log.split("[llm]  End of answer")
assert text(produced) == reference["generated_text"], ("produced", text(produced))
assert text(whole) == reference["generated_text"], ("whole", text(whole))
steps, ms = map(int, re.search(r"Answer: \d+ tokens, (\d+) steps in (\d+) ms", log).groups())
assert steps == len(reference["generated_ids"]) - 1, "steps"
started = log[log.index("[llm]  Tokenizer read"):]
for line in started.splitlines():
    assert re.match(r"$|\[(llm|tick|temp|fan|test|scrn)\]|qemu-system", line), ("broken line", line)
print("  " + "\n  ".join(l for l in log.splitlines() if re.match(r"\[llm\]  (Tok|Heap|Prompt: \d|Answer: |Long|Most|High)", l)))
PY
}

if [ "$kind" = real ]; then
    boot real "$model" 900 'Highest temperature'
    has real 'Model in memory' 'Prompt: What is' 'End of answer: the model ended it' 'Highest temperature: not known' 'heartbeat'
    same real "$fixtures/granite-4.0-350m/reference.json"
    # Heartbeats go on during the answer: none is missing.
    grep -aoE 'heartbeat [0-9]+' "$logs/real.log" | awk '{ if ($2 > last + 2) gap = 1; last = $2 } END { exit gap }' ||
        fail real "heartbeats are missing"
    [ ! -e "$work/failed" ] || exit 1
    echo "PASS: the reference answer from the real model"
    exit
fi

copy() { rm -rf "$work/from-$1"; cp -rL "$model" "$work/from-$1"; }
sums() { (cd "$work/from-$1" && sha256sum config.json tokenizer.json model.safetensors > "$2" && mv "$2" SHA256SUMS); }
change() { copy "$1" && python3 -I - "$work/from-$1/$2" "$3" "$4" <<'PY' && sums "$1" "$work/sums-$1"
import sys
path, old, new = sys.argv[1:]
text = open(path).read()
assert text.count(old) >= 1, old
open(path, "w").write(text.replace(old, new))
PY
}
change other config.json GraniteForCausalLM SomethingElse
change broken tokenizer.json '"model"' '"modell"'
# Spaces after the end are still JSON, and need memory like the rest.
copy huge && head -c 100000000 /dev/zero | tr '\0' ' ' >> "$work/from-huge/tokenizer.json" && sums huge "$work/sums-huge"

end='Highest temperature'
boot plain  "$model" 60 "$end" &
boot orin   "$model" 60 "$end" 40250 llm-slow &
boot warm   "$model" 60 "$end" 86000 &
boot nobody "$model" 60 "$end" refuse &
wait
boot other  "$work/from-other" 60 "$end" &
boot broken "$work/from-broken" 60 "$end" &
boot huge   "$work/from-huge" 60 "$end" &
boot hot    "$model" 60 "$end" 40250,40250,40250,96000 llm-slow &
wait

tiny=$fixtures/granite-tiny/reference.json
has plain 'End of answer' 'Highest temperature: not known' 'heartbeat' && same plain "$tiny"
has orin 'Work is accepted' 'End of answer' 'Highest temperature: 40\.2 C' 'heartbeat .*work=accepted' && same orin "$tiny"
grep -aqE '^\[llm\] > ' "$logs/orin.log" || fail orin "no heartbeat in the middle of the answer"
has warm 'WARNING: no new work, too-hot' 'No answer: refused, too-hot' 'heartbeat' '!\[llm\] \|'
has nobody 'No answer: refused, temperature-unknown' 'heartbeat' '!\[llm\] \|'
has other "No answer: .*architecture 'SomethingElse'" 'heartbeat' '!PANIC'
has broken "No answer: .*model" 'heartbeat' '!PANIC'
has huge 'No answer: needs [0-9]+ MiB of heap, [0-9]+ MiB are free' 'heartbeat' '!PANIC'
# `llm-slow` gives this one time to get hot, and `orin` time for heartbeats in
# the middle of the answer.
has hot 'Work is accepted' 'WARNING: all work stops, too-hot' 'Answer ended early: stopped, too-hot' \
    'Highest temperature: 96\.0 C' 'heartbeat .*work=too-hot' '!End of answer'

[ ! -e "$work/failed" ] || exit 1
echo "PASS: language model, 8 boots"
