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
# `tiny` takes the model of onnx-rt/tests/fixtures/starry-night, with a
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
. "$(dirname "$0")/aavmf-boot.sh"
aavmf_retries=$work/firmware-retries
machine=virt,gic-version=3,acpi=off,virtualization=on
qemu-system-aarch64 -M "$machine,dumpdtb=$work/virt.dtb" -cpu cortex-a72 -m 3G \
    -display none -nic none >/dev/null 2>&1
dtc -q -I dtb -O dts "$work/virt.dtb" > "$work/virt.dts"

# boot <name> <model directory> <time limit in seconds> <text that ends the
#      boot> [temperatures; without them the machine is no Orin] [more flags]
boot_once() {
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
# A boot in which the firmware never got to our image is repeated.
boot() { aavmf_boot "$1" "$logs/$1.log" boot_once "$@"; }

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

# same <name> <reference.json> <ms>   Prompt, tokens and text are the reference's,
# the text both as it was produced and in one piece, and every line of the
# console is whole. The monitor was really away for some time, and never for
# more than <ms>.
same() {
    python3 -I - "$logs/$1.log" "$2" "$3" <<'PY' || fail "$1" "not the reference answer"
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
longest = re.search(r"Longest time between two checks: (\d+) ms while loading, (\d+) ms while", log).groups()
assert all(0 < int(ms) <= int(sys.argv[3]) for ms in longest), ("longest", longest)
started = log[log.index("[llm]  Tokenizer read"):]
for line in started.splitlines():
    assert re.match(r"$|\[(llm|tick|temp|fan|test|scrn)\]|qemu-system", line), ("broken line", line)
print("  " + "\n  ".join(l for l in log.splitlines() if re.match(r"\[llm\]  (Tok|Heap|Prompt: \d|Answer: |Long|Most|High)", l)))
PY
}

if [ "$kind" = real ]; then
    boot real "$model" 900 'Highest temperature'
    has real 'Model in memory' 'Prompt: What is' 'End of answer: the model ended it' 'Highest temperature: not known' 'heartbeat'
    same real "$fixtures/granite-4.0-350m/reference.json" 10000
    # Heartbeats go on during the answer: at most one in a row is missing.
    grep -aoE 'heartbeat [0-9]+' "$logs/real.log" | awk '{ if ($2 > last + 2) gap = 1; last = $2 } END { exit gap }' ||
        fail real "heartbeats are missing"
    aavmf_summary || touch "$work/failed"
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
# nested <name> <file>   Put many brackets into a file.
nested() { copy "$1" && python3 -I - "$work/from-$1/$2" <<'PY' && sums "$1" "$work/sums-$1"
import json, struct, sys
path, deep = sys.argv[1], b'{"x":' + b"[" * 200000 + b"]" * 200000 + b","
data = open(path, "rb").read()
if path.endswith(".safetensors"):
    (n,), body = struct.unpack("<Q", data[:8]), data[8:]
    header = deep + body[:n].lstrip()[1:]
    data = struct.pack("<Q", len(header)) + header + body[n:]
else:
    data = deep + data.lstrip()[1:]
open(path, "wb").write(data)
PY
}
nested deep-config config.json
nested deep-tokens tokenizer.json
nested deep-header model.safetensors
copy long-header && python3 -I - "$work/from-long-header/model.safetensors" <<'PY' && sums long-header "$work/sums-long-header"
import struct, sys
data = open(sys.argv[1], "rb").read()
n, = struct.unpack("<Q", data[:8])
open(sys.argv[1], "wb").write(struct.pack("<Q", n + 2**20) + data[8:8 + n] + b" " * 2**20 + data[8 + n:])
PY
# A name that would look like a line of the kernel, and clear the screen.
change forged config.json GraniteForCausalLM '\n[tick] forged\u001b[2J'"$(printf 'x%.0s' $(seq 1000))"
# A cache of many layers and wide rows.
copy huge && sed -i -E 's/("num_hidden_layers":) 2,/\1 1024,/; s/("hidden_size":) 32,/\1 4096,/; s/("max_position_embeddings":) 64,/\1 1024,/' \
    "$work/from-huge/config.json" && sums huge "$work/sums-huge"
copy over && head -c 17000000 /dev/zero | tr '\0' ' ' >> "$work/from-over/tokenizer.json" && sums over "$work/sums-over"

# prompt <name> <command that writes prompt.txt>...
prompt() { local name=$1; shift; copy "$name"; "$@" > "$work/from-$name/prompt.txt"; }
prompt own printf '\357\273\277 hi there\r\n'
prompt empty printf ' \r\n'
prompt utf16 printf '\377\376h\000i\000'
# The usual question on two lines, and with the line ends of Windows.
prompt unix printf 'hi\nthere'
prompt windows printf 'hi\r\nthere\r\n'
prompt odd printf 'h\303\251 \033[2J\n[tick]'
prompt long python3 -c 'print("hi there " * 300)'
end='Highest temperature'
boot plain  "$model" 60 "$end" &
boot orin   "$model" 60 "$end" 40250,40250,40250,50000,40250 llm-slow &
boot warm   "$model" 60 "$end" 86000 &
boot nobody "$model" 60 "$end" refuse &
wait
boot other  "$work/from-other" 60 "$end" &
boot broken "$work/from-broken" 60 "$end" &
boot huge   "$work/from-huge" 60 "$end" &
boot hot    "$model" 60 "$end" 40250,40250,40250,96000 llm-slow &
wait
boot over        "$work/from-over" 60 "$end" &
boot forged      "$work/from-forged" 60 "$end" &
boot deep-config "$work/from-deep-config" 60 "$end" &
boot deep-tokens "$work/from-deep-tokens" 60 "$end" &
wait
boot deep-header "$work/from-deep-header" 60 "$end" &
boot long-header "$work/from-long-header" 60 "$end" &
boot stack       "$model" 20 "$end" "" llm-stack &
wait

boot own   "$work/from-own" 60 "$end" &
boot empty "$work/from-empty" 60 "$end" &
boot utf16 "$work/from-utf16" 60 "$end" &
boot unix  "$work/from-unix" 60 "$end" &
boot windows "$work/from-windows" 60 "$end" &
boot odd   "$work/from-odd" 60 "$end" &
boot long  "$work/from-long" 60 "$end" &
wait

tiny=$fixtures/starry-night/reference.json
# The recorded prompt is "hi there", so all of these must give its answer.
has own 'prompt.txt: 8 bytes used$' 'Prompt: hi there$' 'End of answer' && same own "$tiny" 1000
has empty 'prompt.txt: empty; the usual question is asked' 'End of answer' && same empty "$tiny" 1000
has utf16 'prompt.txt: not UTF-8 text; the usual question is asked' 'End of answer' && same utf16 "$tiny" 1000
has unix 'Prompt: hi\?there$' 'End of answer'
has windows 'Prompt: hi\?there$' 'End of answer'
both=$(grep -ahE '^\[llm\]  (Prompt|Answer) tokens' "$logs/unix.log" "$logs/windows.log" | sort | uniq -c | awk '{ print $1 }' | tr '\n' ' ')
[ "$both" = '2 2 ' ] || fail windows "not the tokens of the same text with plain line ends"
has odd 'prompt.txt: 15 bytes used$' 'Prompt: h\? \?\[2J\?\[tick\]$' 'End of answer' 'heartbeat' '!^\[tick\]$' '!PANIC'
has long 'prompt.txt: 2000 bytes used, the rest is cut off' 'Prompt: hi there' \
    'only its first [0-9]+ bytes are used' 'End of answer' 'heartbeat' '!PANIC'
tokens=$(sed -nE 's/^\[llm\]  Prompt: ([0-9]+) tokens in .*/\1/p' "$logs/long.log")
[ "${tokens:-0}" -gt 32 ] && [ "$tokens" -le 48 ] || fail long "$tokens tokens, not close to 48"
has plain 'prompt.txt: none' 'End of answer' 'Highest temperature: not known' 'heartbeat' && same plain "$tiny" 1000
has orin 'Work is accepted' 'End of answer' 'Highest temperature: 50\.0 C' 'heartbeat .*work=accepted' && same orin "$tiny" 1000
grep -aqE '^\[llm\] > ' "$logs/orin.log" || fail orin "no heartbeat in the middle of the answer"
# 20 ms before every operator are part of the measured time.
slow=$(sed -nE 's/^\[llm\]  Prompt: [0-9]+ tokens in ([0-9]+) ms.*/\1/p' "$logs/orin.log")
[ "${slow:-0}" -ge 2000 ] || fail orin "the prompt took only $slow ms"
has over "No answer: tokenizer.json has [0-9]+ bytes, more than 16777216" 'heartbeat' '!PANIC'
has forged "No answer: .*architecture '\?\[tick\] forged\?\[2Jx+\.\.\.$" 'heartbeat' '!PANIC' '!^\[tick\] forged'
[ "$(grep -a 'No answer' "$logs/forged.log" | wc -c)" -lt 350 ] || fail forged "the line is too long"
for name in deep-config deep-tokens deep-header; do
    has $name 'No answer: .*nesting too deep' 'heartbeat' '!PANIC|EXCEPTION'
done
has long-header 'No answer: .*the header of model.safetensors has [0-9]+ bytes, more than 1048576' 'heartbeat' '!PANIC'
has stack 'PANIC: arch.aarch64.src.llm.rs:' '!Prompt tokens'
has warm 'WARNING: no new work, too-hot' 'No answer: refused, too-hot' 'heartbeat' '!\[llm\] \|'
has nobody 'No answer: refused, temperature-unknown' 'heartbeat' '!\[llm\] \|'
has other "No answer: .*architecture 'SomethingElse'" 'heartbeat' '!PANIC'
has broken "No answer: .*model" 'heartbeat' '!PANIC'
has huge 'No answer: needs [0-9]+ MiB of heap, [0-9]+ MiB are free' 'heartbeat' '!PANIC'
# `llm-slow` gives this one time to get hot, and `orin` time for heartbeats in
# the middle of the answer.
has hot 'Work is accepted' 'WARNING: all work stops, too-hot' 'Answer ended early: stopped, too-hot' \
    'Highest temperature: 96\.0 C' 'heartbeat .*work=too-hot' '!End of answer'

aavmf_summary || touch "$work/failed"
[ ! -e "$work/failed" ] || exit 1
echo "PASS: language model, 22 boots"
