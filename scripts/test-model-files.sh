#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# test-model-files.sh — boot the kernel in QEMU with good and bad model
# directories (OpenSpec orin-baremetal-llm-cpu-v1). A good model must be in
# memory, undamaged and apart from the heap. With a bad one, the kernel must
# name the reason and boot as it does without a model.
#
# Usage: test-model-files.sh <smallaios-uefi-virt-test.efi> <model directory> [log directory]
#
# The image must be built with `--features uefi-virt-test,model-files`; the
# directory needs a SHA256SUMS. A small model is enough.
# Needs qemu-system-aarch64, the AAVMF firmware, mtools and python3.

set -uo pipefail

[ $# -ge 2 ] || { sed -n '/^# Usage/,/^$/p' "$0"; exit 2; }
efi=$1
model=$2
logs=${3:-model-files-logs}
[ -f "$efi" ] && [ -f "$model/SHA256SUMS" ] || { echo "FAIL: $efi or a list in $model is missing"; exit 1; }
mkdir -p "$logs"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
. "$(dirname "$0")/aavmf-boot.sh"
aavmf_retries=$work/firmware-retries

# Make the directory entry of a file on a FAT image claim another size.
cat > "$work/claim.py" <<'PY'
import sys
path, name, size = sys.argv[1], sys.argv[2].encode(), int(sys.argv[3])
with open(path, "r+b") as f:
    data = f.read()
    at = data.find(name)
    assert at >= 0 and data.find(name, at + 1) < 0, "not exactly one entry"
    f.seek(at + 28)
    f.write(size.to_bytes(4, "little"))
PY

# boot <name> <memory> <directory, or "none"> [command that changes the image]
boot_once() {
    local name=$1 memory=$2 from=$3
    shift 3
    local d=$work/$name log=$logs/$name.log
    mkdir -p "$d"
    truncate -s 128M "$d/img"
    mformat -F -v SMALLAIOS -i "$d/img" ::
    mmd -i "$d/img" ::/EFI ::/EFI/BOOT
    mcopy -i "$d/img" "$efi" ::/EFI/BOOT/BOOTAA64.EFI
    [ "$from" = none ] || mcopy -s -i "$d/img" "$from" ::/model
    [ $# = 0 ] || "$@" "$d/img" || { echo "FAIL $name: could not prepare the image"; touch "$work/failed"; }
    cp /usr/share/AAVMF/AAVMF_VARS.fd "$d/vars"
    : > "$log"
    timeout 60 qemu-system-aarch64 -M virt,gic-version=3,acpi=off,virtualization=on \
        -cpu cortex-a72 -m "$memory" -display none -nic none \
        -drive if=pflash,format=raw,readonly=on,file=/usr/share/AAVMF/AAVMF_CODE.fd \
        -drive if=pflash,format=raw,file="$d/vars" \
        -drive if=none,format=raw,file="$d/img",id=hd0 \
        -device virtio-blk-pci,drive=hd0 -serial "file:$log" >"$d/err" 2>&1 &
    local qemu=$!
    while kill -0 "$qemu" 2>/dev/null; do
        sleep 0.2
        ! grep -aqF 'heartbeat 2 ' "$log" || kill "$qemu" 2>/dev/null
    done
    wait "$qemu" 2>/dev/null
    cat "$d/err" >> "$log"
    sed -i 's/\r$//' "$log"
}
# A boot in which the firmware never got to our image is repeated.
boot() { aavmf_boot "$1" "$logs/$1.log" boot_once "$@"; }

fail() { echo "FAIL $1: $2"; touch "$work/failed"; }

# check <name> <pattern>   One result about the model, before leaving UEFI,
# and a heartbeat after it.
check() {
    local log=$logs/$1.log
    grep -aqE 'heartbeat 2 ' "$log" || fail "$1" "did not reach the second heartbeat"
    local results
    results=$(sed '/Calling Exit/q' "$log" | grep -aE '^\[model\] (Model in|No )')
    if [ "$(wc -l <<<"$results")" = 1 ] && grep -aqE -- "$2" <<<"$results"; then
        echo "PASS $1: $results"
    else
        fail "$1" "expected '$2', got '$results'"
    fi
}

# With 32 MiB more in the weights, memory that is not given back, and a heap
# that lies over a file, show in the numbers below.
cp -rL "$model" "$work/padded"
model=$work/padded
head -c $((32 * 1024 * 1024)) /dev/zero >> "$model/model.safetensors"
# They come first, so that a file missing after them costs that memory.
(cd "$model" && sha256sum model.safetensors config.json tokenizer.json > "$work/sums")
mv "$work/sums" "$model/SHA256SUMS"

copy() { rm -rf "$work/from-$1"; cp -rL "$model" "$work/from-$1"; }
weights=model.safetensors
size=$(stat -Lc %s "$model/$weights")
claim() { python3 -I "$work/claim.py" "$3" "$1" "$2"; }

copy damaged
python3 -I - "$work/from-damaged/$weights" <<'PY'
import sys
with open(sys.argv[1], "r+b") as f:
    f.seek(-1, 2); b = f.read(1)[0]; f.seek(-1, 2); f.write(bytes([b ^ 1]))
PY
copy short && truncate -s -1 "$work/from-short/$weights"
last=$(sed -n '$s/^[0-9a-f]* [ *]//p' "$model/SHA256SUMS")
copy missing && rm "$work/from-missing/$last"
copy unlisted && rm "$work/from-unlisted/SHA256SUMS"
copy badlist && echo "../../EFI/BOOT/BOOTAA64.EFI" >> "$work/from-badlist/SHA256SUMS"
copy extra && echo "not for the kernel" > "$work/from-extra/LICENSE"
# Two entries of one name are what `claim.py` cannot tell apart, so the file
# gets a name that fits a FAT entry without a long one.
for c in liar huge; do
    copy $c
    mv "$work/from-$c/$weights" "$work/from-$c/WEIGHTS.BIN"
    sed -i "s/$weights/WEIGHTS.BIN/" "$work/from-$c/SHA256SUMS"
done

boot good     1G   "$model" &
boot extra    1G   "$work/from-extra" &
boot large    6G   "$model" &
boot none     1G   none &
boot damaged  1G   "$work/from-damaged" &
boot short    1G   "$work/from-short" &
wait
boot missing  1G   "$work/from-missing" &
boot unlisted 1G   "$work/from-unlisted" &
boot badlist  1G   "$work/from-badlist" &
boot liar     1G   "$work/from-liar" claim 'WEIGHTS BIN' $((size + 1000000)) &
boot huge     1G   "$work/from-huge" claim 'WEIGHTS BIN' 4000000000 &
boot noheap   256M "$model" &
wait

count=$(grep -c . "$model/SHA256SUMS")
for name in good extra large; do
    check $name "Model in memory: $count files, [0-9]+ bytes, [0-9]+ ms"
done
check none     "No directory 'model' on this volume; boot goes on without a model"
check damaged  "No model: $weights: damaged, the checksum differs"
check short    "No model: $weights: damaged, the checksum differs"
check missing  "No model: $last: opening failed, status=0x800000000000000E"
check unlisted "No model: SHA256SUMS: opening failed, status=0x800000000000000E"
check badlist  "No model: SHA256SUMS: a line is too short"
check liar     "No model: WEIGHTS.BIN: (ends before its stated size|reading failed)"
check huge     "No model: WEIGHTS.BIN: UEFI has no room for 4000000000 bytes"
check noheap   "No model: it leaves less than 256 MiB for the heap"

# What a failed model took is free again: as much memory as without one.
free() { sed -nE 's/^\[mem\] .* ([0-9]+) MiB usable.*/\1/p' "$logs/$1.log"; }
for name in damaged short missing unlisted badlist liar huge; do
    [ -n "$(free $name)" ] && [ "$(free $name)" -ge $(($(free none) - 1)) ] ||
        fail $name "$(free $name) MiB free, $(free none) without a model"
done

# The heap overlaps no file, and is as large as it can be.
for name in good large; do
    python3 -I - "$logs/$name.log" $((size)) <<'PY' || fail $name "the heap overlaps the model"
import re, sys
log = open(sys.argv[1], errors="replace").read()
mib, base = re.search(r"\[heap\] Initialized: (\d+) MiB at 0x(\w+)", log).groups()
start, end = int(base, 16), int(base, 16) + int(mib) * 2**20
at = [int(a, 16) for a in re.findall(r"checksum right.* at 0x(\w+)", log)]
lengths = [int(n) for n in re.findall(r"^\[model\] \S+: (\d+) bytes$", log, re.M)]
assert at and len(at) == len(lengths)
sys.exit(any(a < end and start < a + n for a, n in zip(at, lengths)))
PY
done
grep -aqE '^\[heap\] Initialized: 1024 MiB' "$logs/large.log" || fail large "the heap is not the 1 GiB it can be"

aavmf_summary || touch "$work/failed"
[ ! -e "$work/failed" ] || exit 1
echo "PASS: model files, 12 boots"
