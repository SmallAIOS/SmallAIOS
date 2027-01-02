#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# test-orin-gpu.sh — boot the kernel in QEMU with a pretend Orin GPU, and
# check that it does what the step file permits and stops where it should
# (OpenSpec orin-ga10b-compute-v1, steps 1 to 10, with stand-ins for NVIDIA's
# firmware files and for our compiled kernels). The hardware-independent
# part has its own tests in arch/nvidia/src/tegra234; this is about the real
# page tables, the real file system, the temperature monitor and the console.
#
# Usage: test-orin-gpu.sh <smallaios-uefi-virt-test.efi> [log directory] [the same with a language model]
#
# The image must be built with `--features
# cooling-test,orin-gpu,boot-screen,model-files`, and the other one with `llm`
# instead of the last of these. Without the second there are no boots of step
# 10, in which the tiny Granite model of onnx-rt/tests/fixtures answers. What goes
# wrong is chosen by flags in the device tree, see arch/aarch64/src/gpu_test.rs.
# Needs qemu-system-aarch64, the AAVMF firmware, mtools, dtc and python3. Runs
# JOBS boots at a time (default: half the processors). Each takes up to a minute.
#
# With STAGES=1 in the environment only 27 boots are made, of steps 1 to 10
# beside the stages of `\gpu\stage.txt` (OpenSpec orin-llm-speed-v1). Both
# images must then be built with `rates-test` instead of `cooling-test,orin-gpu`,
# and the one with `llm` also with `launch-times`: it must tell where the time of
# the answer goes.

set -uo pipefail

[ $# -ge 1 ] || { sed -n '/^# Usage/,/^$/p' "$0"; exit 2; }
efi=$1
logs=${2:-gpu-logs}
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
mmd -i "$img" ::/EFI ::/EFI/BOOT
mcopy -i "$img" "$efi" ::/EFI/BOOT/BOOTAA64.EFI
qemu-system-aarch64 -M "$machine,dumpdtb=$work/virt.dtb" -cpu cortex-a72 -m 1G \
    -display none -nic none >/dev/null 2>&1
dtc -q -I dtb -O dts "$work/virt.dtb" > "$work/virt.dts"

# Stand-ins for the firmware, as in arch/aarch64/src/gpu_test_firmware.list,
# and a model that is only read.
stand_in() { yes "SmallAIOS stand-in for step $1" | head -c "$2"; }
one=NETC_img_prod_encrypted.bin
# The netlist file: the regions and sizes of NVIDIA's, from sources.md, with an
# invented content. Prints two lines, each with a number of writes and the sum
# over them, as gpu_test.rs prints them, too: of the lists of step 3, and of
# those of step 7 with the ports that they go through.
all_writes=$(python3 -I - "$work/netlist" <<'PY'
import struct, sys
SIZES = {
    0: 5632, 1: 35072, 2: 4096, 3: 20224, 4: 7480, 5: 6732, 7: 13608, 11: 684, 12: 492, 13: 240,
    14: 72, 15: 4, 16: 4, 17: 4, 18: 4, 20: 48, 21: 9372, 22: 3912, 23: 12492, 24: 96, 25: 96,
    26: 72, 28: 176, 29: 96, 30: 672, 31: 48, 32: 48, 34: 804, 35: 192, 36: 1836, 37: 1068, 38:
    96, 39: 1788, 40: 660, 41: 48, 42: 0, 43: 720, 44: 1440, 45: 0, 48: 1064, 49: 2960, 50: 600,
    51: 32, 52: 156, 53: 72, 54: 204, 55: 36, 57: 60, 58: 60
}
# For each list, in the order of the writes: where its writes go.
LISTS = {48: (0x404000, 128), 49: (0x405800, 192), 50: (0x40A200, 64), 51: (0x418900, 4)}
# The five lists of step 7. 0xe100 waits until the engine is idle.
ZEROS = [0x408004, 0x40800C, 0x408070, 0x4181DC, 0x418810, 0x418E24, 0x419004, 0x419034, 0x419848,
         0x419C2C, 0x419E00, 0x419E04]
registers = [(0x404800 + 4 * i, 0, 0xA0000000 | i) for i in range(561)]
for i, address in enumerate(ZEROS):
    registers[40 * (i + 1)] = (address, 0, 0)
bundles = [(i, i // 2 * 7) for i in range(934)] + [(0x100E100, 0)]
bundles[500] = (0xE100, 0)
each = [(0x200 + i, 1 + i // 4) for i in range(21)] + [(0xE100, 0)]
long = [(0x300 + i, 2 + i // 3, 3) for i in range(66)] + [(0xE100, 0, 0)]
methods = [(i << 16 | (0xC797, 0x902D, 0xC7C0)[i % 3], i // 5) for i in range(1701)]
CONTEXT = {5: registers, 4: bundles, 28: each, 34: long, 7: methods}
table = b""
content = b""
lists = {}
for region, size in SIZES.items():
    content += bytes(-len(content) % 8)
    table += struct.pack("<III", region, size, 8 + 12 * len(SIZES) + 4 + len(content))
    if region in LISTS:
        first, count = LISTS[region]
        lists[region] = [w for i in range(size // 8)
                         for w in (first + 4 * (i % count), region << 24 | 7919 * i)]
        content += struct.pack(f"<{size // 4}I", *lists[region])
    elif region in CONTEXT:
        words = [word for entry in CONTEXT[region] for word in entry]
        assert len(words) * 4 == size
        content += struct.pack(f"<{len(words)}I", *words)
    else:
        content += bytes(0x80 | i & 0x7F for i in range(size))
content += bytes(-len(content) % 8)
open(sys.argv[1], "wb").write(struct.pack("<II", 0, len(SIZES)) + table + bytes(4) + content)
def show(words):
    total = 0
    for word in words:
        total = (total ^ word) * 0x01000193 & 0xFFFFFFFF
    print(f"{len(words) // 2}, sum {total}")
show([word for region in LISTS for word in lists[region]])
# A value stays in its port until another one comes.
writes = [word for address, _, value in registers for word in (address, value)]
def through(ports, start, entries):
    last = None
    for address, *values in entries:
        if values != last:
            for port, value in zip(ports, values):
                writes.extend((port, value))
            last = values
        writes.extend((start, address))
BUNDLE = (0x400204, 0x40020C)
through(BUNDLE, 0x400200, bundles)
through(BUNDLE, 0x400200, [(address | sub << 20, value) for address, value in each[:-1]
                           for sub in range(64)] + each[-1:])
through(BUNDLE, 0x400200, long)
through((0x40448C,), 0x404488, [(address | 1 << 31, value) for address, value in methods])
show(writes)
PY
) || { echo "FAIL: no netlist"; exit 1; }
list_writes=${all_writes%%$'\n'*}
context_writes=${all_writes##*$'\n'}
# The ten files of step 4: names, sizes and headers of NVIDIA's, from sources.md,
# and an invented content.
mkdir "$work/files-acr"
python3 -I - "$work/files-acr" <<'PY' || { echo "FAIL: no files for step 4"; exit 1; }
import pathlib, struct, sys
def invented(seed, size):
    state, out = seed * 0x9E3779B1 & 0xFFFFFFFF | 1, bytearray()
    while len(out) < size:
        state = state * 1664525 + 1013904223 & 0xFFFFFFFF
        out.append(state >> 24 | 1)
    return out
def words(seed, size, at):
    file = invented(seed, size)
    for place, value in at.items():
        struct.pack_into("<I", file, place, value)
    return file
def signature(seed, program, version):
    file = words(seed, 2248, {0: 0x20001, 4: 2248, 8: program, 12: 1, 16: 512, 2168: 0,
                              2176: version, 2184: 1})
    for start in (404, 916, 1428, 1940):
        file[start:start + 128] = bytes(128)
    return file
def boot(seed, place):
    return words(seed, 272, {0: 0, 4: 256, 8: place, 12: place})
files = {
    "acr-gsp.manifest.encrypt.bin.out.bin.prod": invented(1, 2048),
    "acr-gsp.text.encrypt.bin.prod": invented(2, 28672),
    "acr-gsp.data.encrypt.bin.prod": invented(3, 9472),
    "gpmu_ucode_next_prod_image.bin": invented(4, 155648),
    "gpmu_ucode_next_prod_desc.bin": struct.pack("<19I", 4, 0x7000, 0xFF0, 0x7FF0, 0x10, 0x8000,
        0x1D568, 7, 0, 0x800, 0x800, 0x1E00, 0x2600, 0x4200, 1, 0, 0, 0, 0),
    "pmu_pkc_prod_sig.bin": signature(5, 13, 1),
    "fecs_encrypt_prod.bin": boot(6, 0x9E00),
    "fecs_pkc_sig_encrypt.bin": signature(7, 2, 0),
    "gpccs_encrypt_prod.bin": boot(8, 0x3800),
    "gpccs_pkc_sig_encrypt.bin": signature(9, 3, 0),
}
for name, file in files.items():
    (pathlib.Path(sys.argv[1]) / name).write_bytes(file)
PY
fw() { mkdir -p "$work/files-$1"; cp "$work/netlist" "$work/files-$1/$one"; }
for c in acr good extra changed short long missing; do fw $c; done
four=gpmu_ucode_next_prod_image.bin
for c in changed short missing; do cp -r "$work/files-acr" "$work/files-acr-$c"; done
printf 'X' | dd of="$work/files-acr-changed/$four" bs=1 seek=100000 conv=notrunc status=none
truncate -s -1 "$work/files-acr-short/$four"
rm "$work/files-acr-missing/$four"
stand_in 5 5000 > "$work/files-extra/$four"
stand_in 6 3000000 > "$work/files-extra/OTHER.BIN"
printf 'X' | dd of="$work/files-changed/$one" bs=1 seek=100000 conv=notrunc status=none
truncate -s -1 "$work/files-short/$one"
truncate -s +1 "$work/files-long/$one"
rm "$work/files-missing/$one"; stand_in 4 5000 > "$work/files-missing/$four"
mkdir "$work/model"
stand_in 7 3000000 > "$work/model/weights.bin"
stand_in 8 100 > "$work/model/config.json"
(cd "$work/model" && sha256sum weights.bin config.json > "$work/sums"; mv "$work/sums" SHA256SUMS)

# Our compiled kernels: an invented image of the shape that `just gpu-kernels`
# makes, and its manifest. gpu_test_launch.rs knows the first word of each code.
for c in good changed no-manifest long other old; do mkdir "$work/kernels-$c"; done
python3 -I - "$work" <<'PY' || { echo "FAIL: no kernels"; exit 1; }
import hashlib, pathlib, struct, sys
ADDRESS, NUMBER = (8, 0x21F500), (4, 0x11F000)
KERNELS = [("write_last", 1024, 8, 0x1A570001, [ADDRESS, NUMBER]),
           ("vector_add", 768, 12, 0x5ADD0001, [ADDRESS] * 3 + [NUMBER]),
           ("mv_panel", 3072, 37, 0x3A780001, [ADDRESS] * 3 + [NUMBER] * 2),
           ("pass_on", 256, 11, 0x9A550001, [ADDRESS, NUMBER])]
# The last one has a barrier and shared memory, as an image without any is
# refused: nobody has seen one.
SHARED = 4096
def words(*values):
    return struct.pack(f"<{len(values)}I", *values)
def attribute(number, *values):
    return bytes([4, number, 4 * len(values), 0]) + words(*values)
def image(kernels):
    count = len(kernels)
    bank, code = 9 + count, 9 + 2 * count
    strings, symbols = bytearray(1), bytearray(24)
    def symbol(name, kind, section, size=0):
        symbols.extend(struct.pack("<IHHQQ", len(strings), kind, section, 0, size))
        strings.extend(name.encode() + b"\0")
        return len(symbols) // 24 - 1
    banks = []
    for i, (name, *_) in enumerate(kernels):
        symbol(".text." + name, 3, code + i)
        banks.append(symbol(".nv.constant0." + name, 3, bank + i))
    first = len(symbols) // 24
    own = [symbol(k[0], 0x1012, code + i, k[1]) for i, k in enumerate(kernels)]
    info = b"".join(attribute(n, o, v) for k, o in zip(kernels, own)
                    for n, v in ((0x2F, k[2]), (0x11, 0), (0x12, 0)))
    # Name, kind, flags, link, info, alignment, bytes of an entry, content.
    parts = [[".shstrtab", 3, 0, 0, 0, 1, 0, None], [".strtab", 3, 0, 0, 0, 1, 0, strings],
             [".symtab", 2, 0, 2, first, 8, 24, symbols], [".debug_frame", 1, 0, 0, 0, 1, 0, b"Z" * 40],
             [".nv.info", 0x70000000, 0, 3, 0, 4, 0, info]]
    for i, (name, size, _, _, parameters) in enumerate(kernels):
        end, each = 0, []
        for n, (length, form) in enumerate(parameters):
            each.append(attribute(0x17, 0, end << 16 | n, form))
            end += length
        parts.append([".nv.info." + name, 0x70000000, 0x40, 3, code + i, 4, 0, b"".join([
            attribute(0x36, 2), attribute(0x37, 126), bytes([1, 0x35, 0, 0]),
            attribute(0x0A, banks[i], end << 16 | 0x160), bytes([3, 0x19, end, 0]), *each[::-1],
            bytes([3, 0x1B, 0xFF, 0]), attribute(0x1C, 16, size - 16),
            attribute(0x1E, 0) if name == "pass_on" else b""])])
    ends = [word for n in range(1, 5) for word in (0, 2**32 - n)]
    parts += [[".nv.callgraph", 0x70000001, 0, 3, 0, 4, 8, words(*ends)],
              [".nv.rel.action", 0x7000000B, 0, 0, 0, 8, 8, words(0x73, 0, 0x11000000, 0x36050025)],
              [".rel.debug_frame", 9, 0x40, 3, 4, 8, 16, b"\xa5" * 32]]
    for i, k in enumerate(kernels):
        parts.append([".nv.constant0." + k[0], 1, 0x42, 0, code + i, 4, 0,
                      bytes(0x160 + sum(length for length, _ in k[4]))])
    for i, (name, size, registers, mark, _) in enumerate(kernels):
        parts.append([".text." + name, 1, 6 | (name == "pass_on") << 20, 3, registers << 24 | own[i], 128, 0,
                      words(mark, *(0x9E3779B1 * n & 0xFFFFFFFF for n in range(1, size // 4)))])
    parts.append([".nv.shared.pass_on", 8, 0x43, 0, code + count - 1, 16, 0, b""])
    names, places = bytearray(1), []
    for part in parts:
        places.append(len(names))
        names += part[0].encode() + b"\0"
    parts[0][7] = names
    file, rows, loaded = bytearray(64), bytes(64), []
    for (name, kind, flags, link, about, align, entry, content), place in zip(parts, places):
        file += bytes(-len(file) % align)
        if name.startswith((".text.", ".nv.constant")):
            loaded += [len(file), len(file) + len(content)]
        size = SHARED if kind == 8 else len(content)
        shared = len(file)
        rows += struct.pack("<IIQQQQIIQQ", place, kind, flags, 0, len(file), size, link, about, align, entry)
        file += content
    file += bytes(-len(file) % 8)
    table = len(file)
    file += rows
    segments, start, length = len(file), min(loaded), max(loaded) - min(loaded)
    for kind, rights, at, size, memory in ((6, 5, segments, 224, 224), (1, 5, start, length, length),
                                           (1, 6, shared, 0, SHARED), (1, 5, segments, 224, 224)):
        file += struct.pack("<IIQQQQQQ", kind, rights, at, 0, 0, size, memory, 8)
    file[:64] = struct.pack("<4s5B7xHHIQQQIHHHHHH", b"\x7fELF", 2, 1, 1, 0x33, 7, 2, 0xBE, 0x7E, 0, segments,
                            table, 0x570557, 64, 56, 4, 64, len(parts) + 1, 1)
    return bytes(file)
def write(what, file, kernels, change=lambda file: file, manifest=True):
    here = pathlib.Path(sys.argv[1]) / f"kernels-{what}"
    digest = hashlib.sha256(file).hexdigest()
    (here / "kernels-sm_87.cubin").write_bytes(change(file))
    text = f"smallaios-gpu-kernels 1 sm_87\ntool rustc x\nptxas-options --opt-level=3\n" \
        f"source {digest} 5 src/lib.rs\nimage {digest} {len(file)} kernels-sm_87.cubin\n"
    text += "".join(f"kernel {k[0]} barriers={int(k[0] == 'pass_on')}\n" for k in kernels)
    if manifest:
        (here / "kernels-sm_87.manifest").write_text(text)
good = image(KERNELS)
write("good", good, KERNELS)
write("changed", good, KERNELS, lambda file: file[:2000] + bytes([file[2000] ^ 1]) + file[2001:])
write("no-manifest", good, KERNELS, manifest=False)
write("long", good, KERNELS, lambda file: file + bytes((1 << 20) + 1 - len(file)))
write("other", image(KERNELS[::3]), KERNELS[::3])
# That of step 8.
old = KERNELS[:2] + KERNELS[3:]
write("old", image(old), old)
PY

# The image and the files of the tiny language model.
if [ -n "$with_model" ]; then
    cp "$img" "$work/answers.img"
    mcopy -o -i "$work/answers.img" "$with_model" ::/EFI/BOOT/BOOTAA64.EFI
    mkdir "$work/tiny"
    cp "$tiny"/{config.json,tokenizer.json,model.safetensors} "$work/tiny/"
    (cd "$work/tiny" && sha256sum * > "$work/sums"; mv "$work/sums" SHA256SUMS)
    mcopy -s -i "$work/answers.img" "$work/tiny" ::/model
fi

good_node='gpu@17000000 { compatible = "nvidia,ga10b"; reg = <0x0 0x17000000 0x0 0x1000000 0x0 0x18000000 0x0 0x1000000>; };'

# boot <name> <content of the step file, "none" or "directory">
#      <GPU node, "good" or "none"> <flags[:temperatures]>
#      <pattern that ends the run> [seconds to go on after it, default 3]
# With variables: fw=<which firmware directory>, kernels=<which of our
# compiled kernels>, memory=<size>, model=yes, answers=yes for the image and the
# files of the tiny language model, answers=nothing for the image only,
# prompt=<content of prompt.txt beside that model>,
# stage=<content of stage.txt>, screen=yes, copy=, launch=, probe= and matrix=<content of copy.txt, launch.txt,
# probe.txt and matrix.txt>.
boot_once() {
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
    case ${answers:-} in
        '')  cp "$img" "$d/img" ;;
        yes) cp "$work/answers.img" "$d/img"
             if [ -n "${prompt:-}" ]; then
                 printf '%s' "$prompt" > "$d/prompt.txt"
                 mcopy -i "$d/img" "$d/prompt.txt" ::/model/prompt.txt
             fi ;;
        *)   cp "$img" "$d/img"
             mcopy -o -i "$d/img" "$with_model" ::/EFI/BOOT/BOOTAA64.EFI ;;
    esac
    case $step in
        none) ;;
        directory) mmd -i "$d/img" ::/gpu ::/gpu/step.txt ;;
        *)  printf "$step" > "$d/step.txt"
            mmd -i "$d/img" ::/gpu && mcopy -i "$d/img" "$d/step.txt" ::/gpu/step.txt ;;
    esac
    if [ -n "${fw:-}" ]; then
        [ "$step" != none ] || mmd -i "$d/img" ::/gpu
        mcopy -s -i "$d/img" "$work/files-$fw" ::/gpu/firmware
    fi
    [ -z "${kernels:-}" ] || mcopy -i "$d/img" "$work/kernels-$kernels"/* ::/gpu/
    for file in copy launch probe matrix stage; do
        [ -n "${!file+set}" ] || continue
        printf "${!file}" > "$d/$file.txt"
        mcopy -i "$d/img" "$d/$file.txt" "::/gpu/$file.txt"
    done
    [ -z "${model:-}" ] || mcopy -s -i "$d/img" "$work/model" ::/model
    : > "$log"
    timeout 120 qemu-system-aarch64 -M "$machine" -cpu cortex-a72 -m "${memory:-1G}" \
        ${screen:+-device ramfb} -display none -nic none -monitor none -dtb "$d/test.dtb" \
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

run() {
    while [ "$(jobs -rp | wc -l)" -ge "$jobs" ]; do wait -n; done
    boot "$@" &
}

# Step 10, and step 9 with the minute of case 2, in a boot of stage t1, in
# which the module's power sensor is looked at from before the first answer on.
if [ -n "${STAGES:-}" ]; then
    [ -n "$with_model" ] || { echo "FAIL: STAGES needs the image with a language model"; exit 1; }
    flags=llm-tiny
    cut_now="DONE. NVIDIA's programs still run on the GPU: CUT THE POWER NOW"
    off='PSCI SYSTEM_OFF'
    staged() { # <name> <flags> <pattern that ends the run>
        stage='t1\n' fw=acr kernels=good answers=yes memory=10G run "stage-$1" '10\r\n' good "$2" "$3"
    }
    minute() { # as `staged`
        stage='t1\n' fw=acr kernels=good answers=yes memory=10G matrix='2\r\n' \
            run "stage-$1" '9\r\n' good "$2" "$3"
    }
    staged answer    $flags "$cut_now|$off"
    staged dies      $flags,ina-busy-late "$cut_now|$off"
    staged stop      $flags,power-late=5400/4640 "$off"
    staged above     $flags,power-late=5000/3208 "$cut_now|$off"
    staged bus       $flags,bus-error-late "$off"
    # Stage t2: the memory's floor, with the GPU's own launches as the load.
    floor() { # as `staged`
        stage='t2\n' fw=acr kernels=good answers=yes memory=10G run "stage-t2-$1" '10\r\n' good "$2" "$3"
    }
    floor answer  $flags,rate-trace "$cut_now|$off"
    floor load    $flags,power-raised=5064/3200 "$cut_now|$off"
    floor wrong   $flags,load-wrong "$cut_now|$off"
    floor work    $flags,power-at-work=5064/3200 "$cut_now|$off"
    floor row     $flags,gpu-answer@wrong-row "$cut_now|$off"
    floor word    $flags,gpu-answer@wrong-word "$cut_now|$off"
    floor hang    $flags,gpu-answer@hang "$cut_now|$off"
    floor refuse  $flags,floor-refuse "$cut_now|$off"
    floor late    $flags,floor-late "$cut_now|$off"
    # A bus error, and the sensor gone for good, before the floor is asked for.
    floor bus     $flags,bus-error-work "stage t2: not passed|$cut_now"
    floor lost    $flags,ina-absent-looks "stage t2: not passed|$cut_now"
    # The memory goes to another rate under the floor, up and down, and while
    # the model answers; and the floor stays after it was given back.
    floor high    $flags,floor-later=3199000 "$cut_now|$off"
    floor low     $flags,floor-later=665600 "$cut_now|$off"
    floor moves   $flags,floor-at-work=665600 "$cut_now|$off"
    floor kept    $flags,floor-kept "$cut_now|$off"
    stage='t2\n' fw=acr kernels=good answers=yes memory=10G \
        run stage-t2-nine '9\r\n' good $flags "$cut_now|$off"
    minute minute      $flags "$cut_now|$off"
    minute minute-dies $flags,ina-busy-late "$cut_now|$off"
    minute minute-edge $flags,power-late=5000/3200 "$cut_now|$off"
    minute minute-waves $flags,power-waves=5000/3208 "$cut_now|$off"
    minute minute-flips $flags,power-flips=5000/3208 "$cut_now|$off"
    minute minute-stop $flags,power-late=5400/4640 "$off"
    wait
    tokens='\[5, 58, 28, 27, 27, 27, 27, 27\]'
    looks='stage t1: VDD_IN is looked at'
    answered=("^.llm.  GPU answer tokens: $tokens" 'power: VDD_IN at most ' 'GPU step 10 of 10 done' "$cut_now")
    goes_off=('Switching off: ' "$off" '\[host\] switched-off'
        '!PANIC|FATAL|\[test\] ERROR|does not switch the board off|CUT THE POWER NOW')
    well='!FAILED|STOP,|SYSTEM_OFF|Switching off|PANIC|FATAL|\[test\] ERROR'
    # The GPU's answer with the module's input beside it.
    expect stage-answer "$looks" 'power: VDD_IN at most 5.064 V' "^.llm.  GPU answer tokens: $tokens" \
        'power: VDD_IN at most 5.064 V, 1.016 A, 5.145 W, in [0-9]+ looks of which 0 failed' \
        'GPU step 10 of 10 done' "$cut_now" '!two looks in a row failed' "$well"
    # Stage S0: where the time of the answer goes. The parts must add up.
    number='[0-9]+\.[0-9]'
    split() { # <name of the part> <launches>
        echo "$1, us beside each launch: prepare $number, flushes $number $number $number, drop the CPU's copies $number, read the results $number, look beside them $number, look for errors $number\. Together $number of $number"
        echo "$1: flushes not done at the first look: [0-9]+, [0-9]+ and [0-9]+ of $2 each\. Between the launches [0-9]+ ms of looks after the PMU and [0-9]+ ms of looks at all memory"
        echo "$1, from doorbell to mark in the mean: [0-9]+x[0-9]+ [0-9]+ times [0-9]+ us"
    }
    mapfile -t one < <(split 'one token, compared' 15)
    mapfile -t all < <(split 'the answer' 750)
    mapfile -t again < <(split 'the second pass, compared' 750)
    rates='memory 204000000 Hz, this CPU core [1-9][0-9]* kHz by a loop of additions'
    expect stage-answer "Rates right after the CPU's answer: $rates" "${one[@]}" \
        "Rates right after the GPU's answer: $rates" \
        "the answer's work, ms for the prompt . for the steps:.* products on the GPU $number.$number" \
        'All of that work together: [0-9]+ ms of [0-9]+ ms for the prompt and the steps' \
        "${all[@]}" "${again[@]}" '!DO NOT ADD UP'
    # The sensor dies while the GPU works: said once, given up after ten looks
    # in a row, and the answer is the same.
    expect stage-dies "$looks" 'GPU step 8 of 10 done' \
        'outside the limits table, two looks in a row failed: unknown' \
        'the sensor is not read again in this boot: 10 looks in a row failed' \
        "${answered[0]}" 'power: not measured' "${answered[@]:2}" "$well"
    if [ "$(grep -c 'two looks in a row failed' "$logs/stage-dies.log")" -ne 1 ]; then
        fail stage-dies 'the lost sensor is not told exactly once'
    fi
    # Above the plan's limits: said, and nothing ends, as no rate is raised.
    both="power at the module's input and current at the module's input"
    expect stage-above "$looks" "outside the limits table, $both: 5.000 V, 3.208 A, 16.040 W" \
        "${answered[@]}" "$well"
    # At the module's own limit, once the GPU was changed: the work ends and the
    # board switches itself off, and what serial says before that is true.
    expect stage-stop "$looks" 'GPU step 8 of 10 done' \
        'If a GPU step is running that has changed the GPU, the board now switches itself off' \
        'STOP, power at the module.s input: 5.400 V, 4.640 A, 25.056 W.*unless the board has switched itself off' \
        'GPU step 9 of 10 FAILED: .*told to stop' "${goes_off[@]}" '!GPU step 10'
    # A bus error while the GPU works, whoever caused it: the same end, and no
    # STOP, as the sensor's readings were good.
    expect stage-bus "$looks" 'GPU step 8 of 10 done' \
        'stage t1 ends: a bus error \(SError\) is pending at the CPU.*The sensor is not read again in this boot' \
        'GPU step 9 of 10 FAILED: .*told to stop' "${goes_off[@]}" '!GPU step 10|STOP,'
    # Stage t2. Nothing is asked for before the GPU's launches are there as the
    # load, the floor is held over step 10, and it is taken back after it.
    waits="stage t2: the memory's floor comes after the GPU's step 9"
    asked='memory: asked for 2133000000 Hz: 2133000000 Hz'
    held=("$waits" 'GPU step 8 of 10 done' 'the largest shape: ' 'memory: load at the rate before, with looks'
        'memory: held 204000000 Hz: at most 5.064 V, 1.016 A, 5.145 W' "$asked"
        'memory: rate seen after it: 2133000000 Hz')
    at_work=('memory: held 2133000000 Hz: at most 5.064 V, 1.016 A, 5.145 W'
        'stage t2: the boot goes on with what was changed' 'launches of the minute, whole tokens')
    back='memory: asked for the rate before; seen after it: 204000000 Hz'
    given='memory: GIVEN BACK, seen at 204000000 Hz [1-9][0-9]{3} ms after the request'
    unsure='memory: NOT CONFIRMED that it is given back'
    no_further='No further answer or launch in this boot. Cut the power'
    fell='stage t2: not passed: it fell back'
    gone=("$off" '\[host\] switched-off' '!PANIC|FATAL|\[test\] ERROR|does not switch the board off|CUT THE POWER NOW')
    expect stage-t2-answer "${held[@]}" "${at_work[@]}" 'GPU step 10: the model answers' \
        "^.llm.  GPU answer tokens: $tokens" 'GPU step 10 of 10 done' \
        'memory: the last rate read while it was held: 2133000000 Hz, as in all [0-9]+ readings' "$back" "$given" \
        'stage t2: passed, and every rate before is back' "$cut_now" '!FALL BACK' "$well"
    # Outside a limit in the load, a wrong result in it, and outside a limit in
    # step 10: back at once, and the GPU, which was changed, goes off.
    expect stage-t2-load "${held[@]}" 'memory: FALL BACK, power at the module.s input: 5.064 V, 3.200 A' \
        "$back" "$unsure" "$no_further" 'GPU step 9 of 10 FAILED: ' "$fell" "${gone[@]}" '!GPU step 10: '
    expect stage-t2-wrong "${held[@]}" 'memory: FALL BACK, a wrong result: a launch of the GPU has failed' \
        "$back" "$unsure" "$no_further" 'GPU step 9 of 10 FAILED: ' "$fell" "${gone[@]}" '!GPU step 10: '
    expect stage-t2-work "${held[@]}" 'memory: FALL BACK, power at the module.s input: 5.064 V, 3.200 A' \
        "$back" "$unsure" "$no_further" 'GPU step (9|10) of 10 FAILED: ' "$fell" "${gone[@]}"
    # A wrong product, wrong words and a launch without an end in step 10 reach
    # the stage as a wrong result.
    for name in row word hang; do
        expect stage-t2-$name "${held[@]}" "${at_work[@]}" 'GPU step 10: the model answers' 'GPU step 10 of 10 FAILED: ' \
            "memory: FALL BACK, a wrong result: the GPU.s steps did not end well" "$back" "$unsure" "$no_further" "$fell" "${gone[@]}"
    done
    expect stage-t2-refuse "$waits" 'memory: asked for 2133000000 Hz: refused, error -22' 'memory: FALL BACK, the request was not done: ' \
        "$back" "$unsure" "$no_further" "$fell" "${gone[@]}" "!$asked" '!GPU step 10: '
    expect stage-t2-late "$waits" 'memory floor now held, and nobody is told' 'memory: asked for 2133000000 Hz: no answer' \
        'memory: FALL BACK, the request was not done: ' "$back" "$unsure" "$no_further" "$fell" "${gone[@]}" "!$asked" '!GPU step 10: '
    # Trouble before the floor: it is never asked for, no further step runs, and
    # the stage has not passed.
    no_floor=('!memory: asked for 2133' '!memory floor now 2133' '!GPU step 10: ' '!stage t2: passed')
    expect stage-t2-bus "$waits" "stage t2 ends: a bus error .SError. is pending at the CPU.*The sensor is not read again in this boot" \
        'stage t2: not passed' "${no_floor[@]}"
    expect stage-t2-lost "$waits" 'stage t2 ends: 10 looks at the sensor in a row failed.*The sensor is not read again in this boot' \
        'stage t2: not passed' "${no_floor[@]}"
    # Another rate under the floor than the one promised.
    for case in high:3199000000 low:665600000; do
        expect stage-t2-${case%%:*} "${held[@]}" \
            "memory: FALL BACK, the rate reported is ${case#*:} Hz, and 2133000000 Hz was promised" \
            "$back" "$unsure" "$no_further" 'GPU step 9 of 10 FAILED: ' "$fell" "${gone[@]}" '!GPU step 10: '
    done
    expect stage-t2-moves "${held[@]}" "${at_work[0]}" \
        'memory: FALL BACK, the rate reported is 665600000 Hz, and 2133000000 Hz was promised' \
        "$back" "$unsure" "$no_further" 'GPU step (9|10) of 10 FAILED: ' "$fell" "${gone[@]}"
    expect stage-t2-kept "${held[@]}" "${at_work[@]}" "^.llm.  GPU answer tokens: $tokens" \
        'memory: asked for the rate before; seen after it: 2133000000 Hz' \
        "$unsure[.] The last later reading: 2133000000 Hz[.] Only a power cut ends it for certain" \
        'stage t2: not passed: nothing shows that the rate before is back. Cut the power' \
        '!GIVEN BACK' '!stage t2: passed' '!PANIC|FATAL|\[test\] ERROR'
    # Without step 10 in the step file the board's T2 has no load. The stand-in
    # has one that only takes time, and the GPU's steps then run at the target.
    expect stage-t2-nine "$asked" 'stage t2: the boot goes on' 'GPU step 9 of 9 done' "$back" "$given" \
        'stage t2: passed' "$cut_now" "!$waits" "$well"
    # The minute of case 2, with the sensor good, lost, and at the limit.
    minute_looks=("$looks" 'power: VDD_IN at most 5.064 V' 'GPU step 9: case 2')
    counted='power in the minute: [0-9]+ looks in 12[0-9]{3} ms, [0-9]+[.][0-9] a second, 0 of them failed, the longest gap [0-9]+ ms[.]'
    minute_done=('the minute: [0-9]+ launches in 1[2-9][0-9]+ ms' 'THE MATRIX PRODUCT IS RIGHT: '
        'GPU step 9 of 9 done' "$cut_now")
    expect stage-minute "${minute_looks[@]}" 'VDD_IN: 5.064 V, 1.016 A, 5.145 W; 40.2 C' \
        "$counted VDD_IN 5.145 W in the mean, at most 5.064 V, 1.016 A, 5.145 W[.] Looks above 16.000 W: 0, above 3.200 A: 0, below 4.750 V: 0, at 70.0 C or more: 0[.] The limits table was left" \
        "${minute_done[@]}" \
        '!two looks in a row failed' "$well"
    expect stage-minute-dies "${minute_looks[@]}" 'outside the limits table, two looks in a row failed: unknown' \
        'the sensor is not read again in this boot: 10 looks in a row failed' \
        'power in the minute: not measured, or not to its end' "${minute_done[@]}" "$well"
    # Just within 16 W and 3.2 A all the time: nothing is above.
    expect stage-minute-edge "${minute_looks[@]}" \
        "$counted VDD_IN 16.000 W in the mean, at most 5.000 V, 3.200 A, 16.000 W[.] Looks above 16.000 W: 0, above 3.200 A: 0, " \
        "${minute_done[@]}" '!outside the limits table, (power|current)' "$well"
    # Above both, and within again, more than once: each leaving and each
    # return is told, and the sums agree.
    left="outside the limits table, $both: 5.000 V, 3.208 A, 16.040 W; 40.2 C"
    back="within the limits table again after [0-9]+ looks: 5.064 V, 1.016 A, 5.145 W; 40.2 C[.] Passed in that time: $both"
    expect stage-minute-waves "${minute_looks[@]}" 'ring the doorbell for 12 s' "$left" "$back" "$left" "$back" \
        "$left" "$counted" "${minute_done[@]}" '!from here on that is counted' "$well"
    # So often that serial would be full of it: twenty are told, and that there
    # are more.
    expect stage-minute-flips "${minute_looks[@]}" "$left" "$back" "$left" "$back" \
        'the looks have left the limits table 21 times: from here on that is counted' \
        "$counted" "${minute_done[@]}" "$well"
    python3 -I - "$logs" <<'PY' || fail stage-minute-waves "what is told and what is counted do not agree"
import re, sys
def log(name):
    return open(f"{sys.argv[1]}/stage-minute-{name}.log", "rb").read().decode("utf-8", "replace")
SUM = (r"power in the minute: (\d+) looks in (\d+) ms, .* VDD_IN ([\d.]+) W in the mean, at most .* Looks above "
       r"16\.000 W: (\d+), above 3\.200 A: (\d+), .* The limits table was left (\d+) times")
waves = log("waves")
found = re.search(SUM, waves)
looks, ms, mean, power, current, left = (float(text) for text in found.groups())
minute = waves[waves.index("ring the doorbell for 12 s"):found.start()]
told = minute.count("] outside the limits table")
again = minute.count("within the limits table again")
# A wave may be under way when the minute begins, and when it ends.
assert told == left >= 3 and abs(told - again) <= 1, (told, again, left)
assert 3 <= power == current < looks, (power, current, looks)
# 16.04 W in so many of the looks, and 5.145 W in the others.
assert abs(mean - (16.04 * power + 5.145 * (looks - power)) / looks) < 0.01, mean
flips = log("flips")
assert int(re.search(SUM, flips)[6]) > 20
lines = [line for line in flips.splitlines() if re.search(r"outside the limits table|within the limits table again|have left the", line)]
assert 41 <= len(lines) <= 55, len(lines)
print(f"PASS stage-minute-waves: {told} leavings told and counted; stage-minute-flips: {len(lines)} lines")
PY
    for name in stage-minute stage-minute-dies stage-minute-edge stage-minute-waves stage-minute-flips; do
        result=$(grep -aoE 'IS RIGHT: [0-9]+ of [0-9]+, bits equal in [0-9]+ of [0-9]+' "$logs/$name.log")
        if [ "$(grep -oE '[0-9]+' <<< "$result" | sort -u | wc -l)" -ne 1 ]; then
            fail $name "not every product has the CPU's bits: $result"
        fi
    done
    expect stage-minute-stop "${minute_looks[@]}" \
        'STOP, power at the module.s input: 5.400 V, 4.640 A, 25.056 W' \
        'GPU step 9 of 9 FAILED: .*told to stop' "${goes_off[@]}" '!GPU step 9 of 9 done'
    aavmf_summary || echo firmware >> "$failures"
    if [ -s "$failures" ]; then
        echo "FAIL: $(wc -l < "$failures") checks, logs in $logs"
        exit 1
    fi
    echo "PASS: GPU steps 1 to 10 beside stages t1 and t2, 27 boots"
    exit 0
fi

beat='heartbeat 3 '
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
# Getting ready for step 3, and what happens without that.
three='3\r\n' done3='GPU step 3 of 3 done' forever='nothing ends this run'
run eleven        '11'       good none "$beat"
fw=good run fw-good            "$three" good none "$done3" 5
fw=extra run fw-extra          "$three" good none "$done3"
fw=changed run fw-not-needed   "$two"   good none 'step 1 of 2'
for what in changed short long missing; do
    fw=$what run fw-$what      "$three" good none 'step 1 of 2'
done
run fw-none                    "$three" good none "$done2"
fw=good run no-room            "$three" good gpu-no-room 'step 1 of 2'
fw=good memory=256M run no-heap "$three" good none 'step 1 of 2'
fw=good memory=10G run high    "$three" good none "$done3"
fw=good model=yes screen=yes run everything "$three" good none "$done3"
fw=good run wpr-region         "$three" good gpu-wpr-region "$failed"
for where in start before after end; do
    fw=good run guard-$where   "$three" good gpu-guard@$where "$forever"
done
# Step 3: before its first write the board stays on, after it goes off.
for what in table clock-stopped; do
    fw=good run $what          "$three" good gpu-$what "$failed"
done
for what in page stuck refused flags-stay busy panic; do
    fw=good run $what          "$three" good gpu-$what "$forever"
done
# Step 4: the board goes off after every failure.
fours='4\r\n' done4='GPU step 4 of 4 done'
fw=acr run acr-good            "$fours" good none "$done4" 5
for what in changed short missing; do
    fw=acr-$what run acr-$what "$fours" good none 'step 1 of 2'
done
for what in no-core pmu-held scrub-stuck boot-fails boot-stuck false-pass halt-stuck signature \
    flush-stuck cache-stuck hot guard panic; do
    fw=acr run acr-$what       "$fours" good gpu-acr@$what "$forever"
done
fw=acr run acr-pmu-runs        "$fours" good gpu-acr@pmu-runs "$done4"
fw=acr run acr-wpr-small       "$fours" good gpu-wpr-small "$forever"
# Step 5: after a pass the board asks for the power cut, again and again, and
# goes on cooling. Every failure switches it off.
fives='5\r\n' cut_now="DONE. NVIDIA's programs still run on the GPU: CUT THE POWER NOW"
fw=acr run pmu-good            "$fives" good none "$cut_now" 14
for what in locked no-init command-stays result halted fecs-98 fecs-stuck hot fast-clock guard panic \
    closes late-guard hot-later; do
    fw=acr run pmu-$what       "$fives" good gpu-pmu@$what "$forever"
done
fw=acr run pmu-gpccs-halts     "$fives" good gpu-pmu@gpccs-halts "$cut_now"
# Step 6: one copy. The three questions, both forms of the command, and what a
# choice that is not clear leads to.
sixes='6\r\n'
fw=acr run copy-good           "$sixes" good none "$cut_now" 14
fw=acr copy=1 launch='2\r\n' run copy-own-mark "$sixes" good none "$cut_now"
fw=acr copy='2\r\n' run copy-dirty "$sixes" good gpu-copy@old "$cut_now"
fw=acr copy=2 run copy-seen    "$sixes" good none "$cut_now"
fw=acr copy=3 memory=10G run copy-high "$sixes" good none "$cut_now"
fw=acr copy=3 run copy-not-high "$sixes" good none 'step 1 of 5'
fw=acr copy=4 run copy-4       "$sixes" good none 'step 1 of 5'
fw=acr copy='' run copy-empty  "$sixes" good none 'step 1 of 5'
fw=acr copy=1x run copy-1x     "$sixes" good none 'step 1 of 5'
fw=acr launch=3 run copy-form-3 "$sixes" good none 'step 1 of 5'
for what in reset no-mark no-copy wrong-byte band guard stuck hot; do
    fw=acr run copy-$what      "$sixes" good gpu-copy@$what "$forever"
done
# The probe after a pass. Whatever it finds, the board asks for the power cut.
fw=acr probe='1\r\n' run probe-good "$sixes" good none "$cut_now" 14
fw=acr probe=0 run probe-0     "$sixes" good none "$cut_now"
fw=acr probe=yes run probe-yes "$sixes" good none "$cut_now"
fw=acr probe=1 run probe-5     "$fives" good none "$cut_now"
fw=acr probe=1 run probe-stuck "$sixes" good gpu-copy@stuck "$forever"
for what in silent flags-stay; do
    fw=acr probe=1 run probe-$what "$sixes" good gpu-probe@$what "$cut_now"
done
fw=acr probe=1 run probe-hot   "$sixes" good gpu-probe@hot "$forever"
# Step 7: a compute context. It needs the usual case of step 6, and leaves out
# the probe.
sevens='7\r\n'
fw=acr run context-good        "$sevens" good none "$cut_now" 14
fw=acr copy=2 run context-case-2 "$sevens" good none "$cut_now"
fw=acr probe=1 run context-probe "$sevens" good none "$cut_now"
for what in no-answer bind save no-marks bundle ready class stuck guard hot; do
    fw=acr run context-$what   "$sevens" good gpu-context@$what "$forever"
done
# Step 8: our own kernels, on the channel of step 7. Without them step 7 is the
# last one.
eights='8\r\n'
fw=acr kernels=good run vector-good "$eights" good none "$cut_now" 14
fw=acr run vector-none         "$eights" good none "$cut_now"
for what in changed no-manifest long other; do
    fw=acr kernels=$what run vector-$what "$eights" good none "$cut_now"
done
fw=acr kernels=good copy=2 run vector-case-2 "$eights" good none "$cut_now"
fw=acr kernels=good run vector-not-asked "$sevens" good none "$cut_now"
for what in wrong-number late-result hang hot; do
    fw=acr kernels=good run vector-$what "$eights" good gpu-vector@$what "$forever"
done
# Step 9: matrix products, after step 8 on the same channel. Without its kernel,
# or with a file that says nothing we know, step 8 is the last one.
nines='9\r\n'
fw=acr kernels=good run matrix-good "$nines" good none "$cut_now" 14
fw=acr kernels=good matrix='1\r\n' run matrix-file-1 "$nines" good gpu-matrix@bits-only "$cut_now"
fw=acr kernels=good run matrix-memory-fast "$nines" good gpu-memory-fast "$cut_now"
fw=acr kernels=old run matrix-old-image "$nines" good none "$cut_now"
fw=acr run matrix-none         "$nines" good none "$cut_now"
fw=acr kernels=good matrix='' run matrix-file-empty "$nines" good none "$cut_now"
fw=acr kernels=good matrix=4 run matrix-file-4 "$nines" good none "$cut_now"
# Case 2, a minute of 12 s, and case 3, whose weights need high memory.
fw=acr kernels=good matrix='2\r\n' run matrix-minute "$nines" good none "$cut_now" 14
fw=acr kernels=good matrix='3\r\n' memory=10G run matrix-window "$nines" good none "$cut_now" 14
fw=acr kernels=good matrix=3 run matrix-no-window "$nines" good none "$cut_now"
for what in input hang; do
    fw=acr kernels=good matrix=2 run matrix-minute-$what "$nines" good gpu-matrix@minute-$what "$forever"
done
for what in weights weights-guard wrong-row; do
    fw=acr kernels=good matrix=3 memory=10G run matrix-window-$what "$nines" good gpu-matrix@$what "$forever"
done
for what in wrong-row old-input late-result no-results beside hang hot; do
    fw=acr kernels=good run matrix-$what "$nines" good gpu-matrix@$what "$forever"
done
# Step 10: the tiny language model answers on the CPU, and then with the GPU. An
# image without one, or without what else the step needs, ends with step 9.
tens='10\r\n'
fw=acr kernels=good memory=10G run answer-no-llm "$tens" good none "$cut_now"
answers() { # <name> <step file> <flags> <pattern that ends the run> [seconds]
    fw=acr kernels=good answers=${answers:-yes} memory=${memory:-10G} run "answer-$1" "$2" good "$3" "$4" ${5:-}
}
if [ -n "$with_model" ]; then
    answers good           "$tens" llm-tiny "$cut_now" 14
    answers bits-only      "$tens" llm-tiny,gpu-answer@bits-only "$cut_now"
    answers both-bits      "$tens" llm-tiny,gpu-answer@both-bits "$cut_now"
    answers not-asked      "$nines" llm-tiny "$cut_now"
    prompt=other answers other-prompt "$tens" llm-tiny "$cut_now"
    answers=nothing answers no-model "$tens" llm-tiny "$cut_now"
    memory=3G answers no-window "$tens" llm-tiny "$cut_now"
    matrix=2 answers case-2 "$tens" llm-tiny "$cut_now"
    for what in wrong-row old-input hang hot no-results late-result beside no-row no-number weights wrong-word cpu-fails \
                step-input checked-row checked-bits checked-hang checked-hot few-logits; do
        answers $what      "$tens" llm-tiny,gpu-answer@$what "$forever"
    done
fi
wait

untouched='!(GPU step|GPU power|ask the power controller)'
never='!GPU REGISTER WITHOUT|PANIC|FATAL'
expect no-file   'No .gpu.step.txt: step limit 0, the GPU stays untouched' "$beat" "$untouched" "$never"
expect zero      'Step limit 0, the GPU stays untouched' "$beat" "$untouched" "$never"
expect empty     'it is empty: step limit 0, the GPU stays untouched' "$beat" "$untouched" "$never"
expect letters   'not one decimal number: step limit 0' "$beat" "$untouched" "$never"
expect negative  'not one decimal number: step limit 0' "$beat" "$untouched" "$never"
expect too-high  'it says 99, and this image knows steps up to 10: step limit 0' "$beat" "$untouched" "$never"
expect too-long  'longer than 16 bytes: step limit 0' "$beat" "$untouched" "$never"
expect directory 'step.txt: .*: step limit 0, the GPU stays untouched' "$beat" "$untouched" "$never"
expect one       'Step limit 1' 'power: state 1' 'step 1 of 1 done' 'heartbeat' '!power-up|>> .gpu.  (read|write|map|ask)' "$never"

reads='>> .gpu.  read'
expect good      'Step limit 2, from' 'Work is accepted' 'gpu node ok: 0x17000000, 16 MiB' 'window: ' \
    'step 1 of 2 done' '>> .gpu.  GPU power-up in 20 s. Cut the power now to stop' 'heartbeat' \
    'GPU power-up in 10 s' 'heartbeat' 'GPU power-up in 1 s' "switch the GPU's power on" 'GPUSYS clock on' \
    'FUSE clock on' 'map the register window' "$reads 0x000000" 'chip 17b' "$reads 0x820434" 'secure 0x1' \
    'clock GPC 0: set to 306000000 Hz before switching it on' 'GPC clock switched on at 306000000 Hz' \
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
expect rate-needs-on 'rate refused before switching it on, error -22. OLD ORDER' 'GPC clock switched on at 918000000 Hz' \
    'clock GPC 0: on, 306000000 Hz' "$done2" "$never"
expect refuse-rate 'rate refused before switching it on' 'GPC clock switched on'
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

expect eleven      'it says 11, and this image knows steps up to 10: step limit 0' "$beat" "$untouched" "$never"
reading='>> .gpu.  Reading the firmware for steps up to 3'
prepared=('Step limit 3, from' "$reading" "$one: 136048 bytes" 'checksum right' 'Memory for the GPU: 64 MiB at 0x'
    'Calling ExitBootServices' 'Work is accepted')
next='>> .gpu.  '
start3=("${prepared[@]}" 'cache maintenance: content the same' 'guard bands unchanged' 'step 1 of 3 done'
    'apart from all memory' 'guard bands unchanged' 'step 2 of 3 done' 'GPU step 3: prepare'
    'netlist ok: 49 regions, lists 133 . 370 . 75 . 4 = 582 writes' "${next}read the device table")
first="${next}write 0x001140: record bus errors. FIRST CHANGE"
expect fw-good     "${start3[@]}" 'device table: 20 rows, graphics engine 0 has reset number 12' \
    'before: ring 0x0 0x0, bus 0x0, engines 0x1000' 'before: pages 0x0 0x0 0x0, cache slices 0x2 0x41001402 0x2$' \
    'engine clocks: 0x0 0x0 0x0 0x0 0x0 0x0' "$first" "${next}give the memory unit its three pages" \
    'flush page 0x.*: read back right' "${next}reset the graphics engine and GPC 0" 'reset done in' \
    "${next}read 0x40910c until FECS answers" "${next}read 0x41a10c until GPCCS answers" \
    'after the reset: no error flag' "${next}write 0x400500" "${next}list 48, from 0 of 133" \
    'list 48: 133 written, refused: no' 'list 49: 370 written, refused: no' 'list 50: 75 written, refused: no' \
    'list 51: 4 written, refused: no' "test. list writes: $list_writes\$" 'memory cleared after .*idle after' \
    'in all 582 writes from the lists, refused: no' 'guard bands unchanged' "$done3" \
    'heartbeat .*work=accepted' "$never" "!FAILED|$four|instead of|NOTE|step 4"
expect fw-extra    "${start3[@]}" "$done3" "$never" "!FAILED|$four|OTHER|instead of|step 4"
expect table       "${start3[@]}" 'step 3 of 3 FAILED: graphics engine 0 has the rows .*wanted an engine with reset number 12' \
    "${after[@]}" "!$first"
expect clock-stopped "${start3[@]}" "step 3 of 3 FAILED: the graphics engine's clock is stopped" "${after[@]}" "!$first"
unknown=("Nobody knows the GPU's state now. The board switches itself off. This is intended"
    'Switching off: a GPU step failed after it had changed the GPU' 'PSCI SYSTEM_OFF' '\[host\] switched-off'
    "$never" '!The board runs on')
expect page        "$first" 'step 3 of 3 FAILED: debug page for writes at 0x100cc8 reads' "${unknown[@]}" \
    "!${next}(reset|list)"
expect stuck       "$first" 'step 3 of 3 FAILED: reset of GPC 0 at 0x502610 did not get there in time' "${unknown[@]}" \
    "!${next}list"
expect refused     'list 48: 133 written, refused: no' 'ERROR FLAGS: ring 0x0 0x1, bus 0x0' \
    'GPC 0 refused 0x.*list 49, entry 67$' 'list 49: 370 written, refused: yes' 'list 50: 75 written, refused: no' \
    'list 51: 4 written, refused: no' 'in all 582 writes from the lists, refused: yes' \
    'step 3 of 3 FAILED: the GPU refused a write' 'guard bands unchanged' "${unknown[@]}"
expect flags-stay  'ERROR FLAGS' 'step 3 of 3 FAILED: the error flags cannot be cleared' "${unknown[@]}" "!${next}list 50"
expect busy        'list 51: 4 written' 'step 3 of 3 FAILED: graphics engine status at 0x400700 did not get there in time' \
    "${unknown[@]}"
expect panic       "$first" "${next}list 49, from 64 of 370" 'PANIC' \
    'Switching off: a fatal error after the GPU was changed' 'PSCI SYSTEM_OFF' '\[host\] switched-off' \
    '!GPU REGISTER WITHOUT|Switch off by hand|STILL ON|The board runs on|list 49, from 80'
expect fw-not-needed 'Step limit 2, from' 'step 1 of 2 done' "$never" '!Reading the firmware|NETC|Memory for the GPU|guard band'
lower=': step limit 2 instead of 3' 
fallen=('Calling ExitBootServices' 'step 1 of 2 done' "$never" '!Memory for the GPU|guard band')
expect fw-changed  "$reading" "firmware $one: damaged, the checksum differs$lower" "${fallen[@]}"
expect fw-short    "$reading" "firmware $one: 136047 bytes long, wanted 136048 bytes$lower" "${fallen[@]}"
expect fw-long     "$reading" "firmware $one: 136049 bytes long, wanted 136048 bytes$lower" "${fallen[@]}"
expect fw-missing  "$reading" "firmware $one: opening failed, status=0x800000000000000E$lower" "${fallen[@]}"
expect fw-none     "$reading" ".gpu.firmware: opening failed, status=0x800000000000000E$lower" "${fallen[@]}"
expect no-room     'checksum right' "memory for the GPU: UEFI has no room for [0-9]+ bytes$lower" "${fallen[@]}"
expect no-heap     'checksum right' "memory for the GPU: it leaves less than 256 MiB for the heap$lower" "${fallen[@]}"
expect high        "${start3[@]}" "$done3" "$never"
expect everything  'Model in memory: 2 files' "${start3[@]}" "$done3" "$never"
expect wpr-region  "${prepared[@]}" "too close to memory in use, the GPU's memory and its guards" 'guard bands unchanged' "${after[@]}"
for where in start before after end; do
    expect guard-$where "${prepared[@]}" 'guard bands unchanged' 'step 1 of 3 done' 'changed a byte at 0x' \
        'step 2 of 3 FAILED: a guard band has changed, first at 0x' "Switching off: a write outside the GPU's memory" \
        'PSCI SYSTEM_OFF' '\[host\] switched-off' "$never" '!step 2 of 3 done|The board runs on'
    python3 -I - "$logs/guard-$where.log" <<'PY' || fail guard-$where "another address was reported"
import re, sys
log = open(sys.argv[1], errors="replace").read()
made = re.search(r"changed a byte at 0x(\w+)", log)
told = re.search(r"first at 0x(\w+)", log)
sys.exit(not (made and told and int(made[1], 16) == int(told[1], 16)))
PY
done

# Step 4.
prepared4=('Step limit 4, from' 'Reading the firmware for steps up to 4' "$four: 155648 bytes" 'checksum right'
    'Memory for the GPU: 64 MiB at 0x' 'Calling ExitBootServices' 'step 3 of 4 done'
    "GPU step 4: NVIDIA's signed loader .ACR., started once" "${next}read the protected memory's bounds")
terms="NVIDIA's signed GPU firmware runs next"
started=("$terms, unmodified, from your own L4T copy and under NVIDIA's licence. Do not pass it on"
    "${next}start ACR: write 0x111388. From here closed code runs on the GPU" 'GSP started, 0 times before')
expect acr-good    "${prepared4[@]}" 'PMU: reset 0x0, state 0x1b733' '10 files ok. Image 266496 bytes at 0x' \
    "${next}write 0x070000 twice" "${next}reset the GSP with 0x1103c0" 'GSP: 65536 bytes for code, 65536 for data' \
    "${next}write the GSP's mailboxes" "${next}write ACR's code, 28672 bytes" 'no write was refused' "${started[@]}" \
    'boot ROM result: 0x3 after' 'GSP core: 0x10 after' 'flags left by ACR: ring 0x0 0x0, bus 0x0' \
    'ACR has stopped: mailboxes 0x0' 'PMU after ACR: core 0x10, boot ROM 0x0, state 0x1a733' "${next}write 0x070000, 0x070010" \
    'our copy of the image is unchanged' 'the 4 MiB behind the image are unchanged' 'guard bands unchanged' "$done4" \
    'heartbeat .*work=accepted' "$never" '!FAILED|has failed|NOTE|GSP started, 1|ERROR FLAGS'
for what in changed short missing; do
    expect acr-$what 'Reading the firmware for steps up to 4' "firmware $four: .*: step limit 2 instead of 4" \
        "${fallen[@]}" "!step 3|step 4"
done
report=("${next}read GSP and PMU, from 0x111388" '0x110878 memory errors of the GSP' "${next}read more of the GSP" \
    "${next}read fences, error flags" "${next}read memory faults" "${next}read cache settings, from 0x17e39c" \
    "${next}read unit enables" "${next}read time stamp control, from 0x00cc8c")
cut='If the board does not go off now, or STILL ON appears: CUT THE POWER AT ONCE'
unknown4=('guard bands unchanged' "Nobody knows the GPU's state now" "$cut" "${unknown[@]:1}")
no_start() { # <name> <reason>
    expect acr-$1 "${prepared4[@]}" "Step 4 has failed: $2" "${report[@]}" "step 4 of 4 FAILED: $2" "${unknown4[@]}" \
        "!$terms|GSP started|step 4 of 4 done"
}
after_start() { # <name> <reason>
    expect acr-$1 "${prepared4[@]}" "${started[@]}" "Step 4 has failed: $2" "${report[@]}" \
        "${next}write 0x070000, 0x070010" 'our copy of the image is unchanged' "step 4 of 4 FAILED: $2" \
        "${unknown4[@]}" '!GSP started, 1|step 4 of 4 done'
}
no_start no-core     'fuse GSP has a RISC-V core at 0x820afc reads 0x0, wanted not 0'
no_start pmu-held    'the PMU is in reset or does not answer .reset 0x1'
no_start wpr-small   'the image for the signed loader is wrong: image, byte 221220: an address outside'
no_start scrub-stuck 'GSP state at 0x1100f4 did not get there in 100 ms: its last value is 0x1000'
after_start boot-fails 'the boot ROM did not accept the signed loader, result 0x2'
after_start boot-stuck 'GSP boot ROM result at 0x11165c did not get there in 1000 ms: its last value is 0x1'
after_start false-pass 'GSP boot ROM result at 0x11165c did not get there in 1000 ms: it gave only error answers'
after_start halt-stuck 'GSP core at 0x111388 did not get there in 3000 ms: its last value is 0x0'
after_start signature "the signed loader reports error 0xb: it does not accept the signature of the PMU's program"
after_start hot      'told to stop: the chip is too hot'
not_known() { # <name> <reason>
    expect acr-$1 "${started[@]}" 'ACR has stopped: mailboxes 0x0' 'guards and image NOT KNOWN' \
        "Step 4 has failed: $2" "${report[@]}" "step 4 of 4 FAILED: $2" "$cut" \
        'Switching off: a GPU step failed, and what the GPU wrote is not known' 'PSCI SYSTEM_OFF' \
        '\[host\] switched-off' "$never" '!step 4 of 4 done|image is unchanged|The board runs on'
}
not_known flush-stuck 'memory flush at 0x070000 did not get there in time'
not_known cache-stuck "flush of the GPU's cache at 0x070010 did not get there in time"
expect acr-pmu-runs "${started[@]}" 'PMU after ACR: core 0x10, boot ROM 0x3' 'NOTE: THE PMU IS NOT AS BEFORE' \
    'guard bands unchanged' "$done4" "$never" '!FAILED'
expect acr-guard   "${started[@]}" 'changed a byte at 0x' 'our copy of the image is unchanged' \
    'Step 4 has failed: a guard band has changed' "${report[@]}" 'step 4 of 4 FAILED: a guard band has changed' "$cut" \
    "Switching off: a write outside the GPU's memory" 'PSCI SYSTEM_OFF' '\[host\] switched-off' "$never" '!step 4 of 4 done|The board runs on'
expect acr-panic   "${started[@]}" 'PANIC' 'Switching off: a fatal error after the GPU was changed' 'PSCI SYSTEM_OFF' \
    '\[host\] switched-off' '!GPU REGISTER WITHOUT|Switch off by hand|STILL ON|The board runs on|ACR has stopped'

# Step 5.
prepared5=('Step limit 5, from' 'Reading the firmware for steps up to 5' "$terms" 'step 4 of 5 done'
    "GPU step 5: NVIDIA's signed programs for the PMU, FECS and GPCCS")
running=("${prepared5[@]}" 'clocks: GPC 0 306000000 Hz' 'PMU: reset 0x0, state 0x1a733, core 0x10, boot ROM 0x0'
    "${next}read the parts of GPC 0" 'GPC 0: PES 0x3 with TPCs 0x5 and 0xa' "${next}read and write 0x17e2b4"
    'memory for the PMU: .*All checked in memory' "${next}write 0x070000 twice" "${next}write the PMU's mailboxes 0x10a040"
    "${next}start the PMU: write 0x10b388" 'PMU started')
opened=("${running[@]}" "${next}look after the PMU" 'PMU says: stand-in program: line 1')
initialized=("${opened[@]}" 'PMU says: stand-in program: line 4' "the PMU's program is there: status 0"
    'TPCs 0 to 3 are at the places 3, 1, 2, 0: read back right' 'give the PMU the command "set region"')
loaded=("${initialized[@]}" '"set region" came back: 0a' 'give the PMU the command "load"' '"load" came back: 0a'
    'signed mark 0xaf88' "${next}start GPCCS with 0x41a130")
expect pmu-good    "${loaded[@]}" 'FECS, ready: there after' "FECS's watchdog" "ask FECS for the size of a context" \
    'the image of a context has 0x7d500 bytes' 'clocks: GPC 0 306000000 Hz' 'guard bands unchanged' \
    'GPU step 5 of 5 done' 'Now the GPU is watched for 12 s. Do not cut the power yet' \
    "${next}read FECS and GPCCS, 0x409100" 'at the start of the watch: FECS core 0x0, GPCCS core 0x0' \
    'watched for 1[0-9] of 12 s: guard bands and the 4 MiB behind unchanged' 'at the end of the watch: FECS core 0x0' \
    "$cut_now" 'heartbeat .*fan=full' "$cut_now" 'heartbeat' \
    'stopped-by-test' "$never" '!FAILED|has failed|STILL ON|no further GPU|CHANGED IN THE WATCH'
expect pmu-gpccs-halts "${loaded[@]}" 'GPU step 5 of 5 done' \
    'NOTE: CHANGED IN THE WATCH: GPCCS core at 0x41a100 reads 0x10, and 0x0 before. IT HAS HALTED' \
    'NOTE: 1 times something CHANGED IN THE WATCH' "$cut_now" 'stopped-by-test' "$never" '!FAILED|has failed|STILL ON'
report5=('flags left by step 5: ring' "${next}read the PMU's state" "${next}read the PMU, from 0x10b388, as long as it is open")
faults=("${next}read memory faults, from 0x100e4c")
pmu_fails() { # <name> <reason> <pattern before it>...
    local name=$1 why=$2
    shift 2
    expect pmu-$name "$@" "Step 5 has failed .*: $why" "${report5[@]}" "${faults[@]}" \
        "GPU step 5 of 5 FAILED: $why" "${unknown4[@]}" "!step 5 of 5 done|CUT THE POWER NOW|Now the GPU is watched"
}
pmu_fails locked   'PMU state at 0x10a0f4 did not get there in 3000 ms: its last value is 0x1a733' "${running[@]}"
pmu_fails no-init  "the PMU's first message did not come in 3000 ms" "${opened[@]}"
pmu_fails command-stays 'the PMU did not do "set region" in 3000 ms: it did not take the command' "${initialized[@]}"
pmu_fails result   'the PMU could not do "set region", result 0x1' "${initialized[@]}"
pmu_fails halted   "the PMU's program: it has halted" "${initialized[@]}"
pmu_fails fecs-98  "FECS is not ready: .* reads 0x0, .* 0x98" "${loaded[@]}"
pmu_fails fecs-stuck "FECS is not ready: .* reads 0x0, .* 0x0" "${loaded[@]}"
pmu_fails hot      'told to stop: the chip is too hot' "${running[@]}"
pmu_fails fast-clock 'the GPC 0 clock runs at 409000000 Hz' "${loaded[@]}"
expect pmu-fast-clock '!Now the GPU is watched'
watch_fails() { # <name> <reason> <why it goes off>
    expect pmu-$1 "${loaded[@]}" 'GPU step 5 of 5 done' 'Now the GPU is watched for 12 s' \
        "Step 5 has failed in the watch after it: $2" "${report5[@]}" "${faults[@]}" \
        "The watch after GPU step 5 FAILED: $2" "$cut" "Switching off: $3" 'PSCI SYSTEM_OFF' '\[host\] switched-off' \
        "$never" '!CUT THE POWER NOW|The board runs on'
}
watch_fails closes 'for 3000 ms the PMU was closed or gave only error answers' \
    'a GPU step failed after it had changed the GPU'
watch_fails late-guard 'a guard band has changed, first at 0x' "a write outside the GPU's memory"
expect pmu-hot-later "${loaded[@]}" 'GPU step 5 of 5 done' "$cut_now" \
    "NVIDIA's programs must stop, and only the power stops them: the chip is too hot" "$cut" \
    "Switching off: too hot while NVIDIA's programs still run on the GPU" 'PSCI SYSTEM_OFF' '\[host\] switched-off' \
    "$never" '!FAILED|has failed|work did not stop'
expect pmu-guard   "${running[@]}" 'changed a byte at 0x' 'a guard band has changed' "$cut" \
    "Switching off: a write outside the GPU's memory" 'PSCI SYSTEM_OFF' '\[host\] switched-off' "$never" \
    '!step 5 of 5 done|The board runs on|CUT THE POWER NOW'
expect pmu-panic   "${running[@]}" 'PANIC' 'Switching off: a fatal error after the GPU was changed' 'PSCI SYSTEM_OFF' \
    '\[host\] switched-off' '!GPU REGISTER WITHOUT|Switch off by hand|STILL ON|The board runs on|look after the PMU'
# A line of the log waits for its turn, so the last may come later.
expect pmu-good    'PMU says: stand-in program: line 5, the last' 'step 5 of 5 done'
[ "$(grep -ac "$terms" "$logs/pmu-good.log")" = 1 ] || fail pmu-good "the terms are not told exactly once"

# Step 6.
prepared6=('Step limit 6, from' 'Reading the firmware for steps up to 6')
chosen() { # <what the choice says> ; sets prepared6
    prepared6=('Step limit 6, from' 'Reading the firmware for steps up to 6' "Step 6 will be: $1" "$terms"
        'step 5 of 6 done' "GPU step 6: the first copy, 64 KiB, once: $1" 'device table: 20 rows'
        "${next}read the runlist of this engine, from 0xc00400"
        "${next}write 0x000600: all copy engines into reset and out of it, bits 0x3c"
        "${next}write 0xc00700, 0xc00428, and clear old events" 'cleared: 0x041108 PBDMA events 0'
        'page tables 0x.*All checked in memory' "${next}write 0x070000: memory flush"
        "${next}write 0x001714: where BAR2's instance block is" "${next}submit the runlist: write 0xc00488"
        'the GPU has the list, found the channel and its source at 0x' "${next}enable the channel: write 0xc22004"
        "${next}ring the doorbell 0xbb0090. Stage A" 'doorbell 0')
}
stage_b=('mark A is there after' "${next}ring the doorbell 0xbb0090. Stage B" 'doorbell 1')
copied=("${stage_b[@]}" 'all 65536 bytes are right' "${next}disable the channel, 0xc22004, and take it off, 0xc00498"
    'the channel is off after' "${next}submit an empty runlist" 'it has read 2 entries of its ring'
    "the 4 MiB behind the channel's memory are unchanged")
passed=('guard bands unchanged' 'GPU step 6 of 6 done' 'Now the GPU is watched for 12 s'
    'watched for 1[0-9] of 12 s: guard bands and the 4 MiB behind unchanged' "$cut_now" 'stopped-by-test'
    "$never" '!FAILED|has failed|STILL ON|no further GPU|doorbell 2|CHANGED IN THE WATCH')
usual="case 1, low memory; launch form 1, NVIDIA's, the host leaves the mark"
chosen "$usual"
expect copy-good   "${prepared6[@]}" "${copied[@]}" 'THE COPY WORKS. Case 1: 65536 bytes are right' "${passed[@]}"
expect copy-good   "$cut_now" 'heartbeat .*fan=full' "$cut_now" 'heartbeat'
chosen "case 1, low memory; launch form 2, EwokOS's, the engine leaves the mark"
expect copy-own-mark "${prepared6[@]}" "${copied[@]}" 'THE COPY WORKS. Case 1: 65536 bytes are right' "${passed[@]}"
chosen 'case 2, source not cleaned; launch form 1'
expect copy-dirty  "${prepared6[@]}" "${copied[@]}" \
    "THE COPY WORKS. Case 2: the GPU reads memory and not the CPU's caches. Cleaning is needed, and stays" "${passed[@]}"
expect copy-seen   "${prepared6[@]}" "${copied[@]}" 'THE COPY WORKS. Case 2: NOT DECIDED' "${passed[@]}"
chosen 'case 3, source in high memory; launch form 1'
expect copy-high   'Step 6 will be: case 3' 'High memory for the GPU: 0x2[89ab][0-9a-f]* to 0x' "${prepared6[@]:3}" \
    "${copied[@]}" 'THE COPY WORKS. Case 3: high memory works, the GPU reads above 0x280000000' "${passed[@]}"
python3 -I - "$logs/copy-high.log" <<'PY' || fail copy-high "the source is not in the high memory"
import re, sys
log = open(sys.argv[1], errors="replace").read()
start, end = (int(x, 16) for x in re.search(r"High memory for the GPU: 0x(\w+) to 0x(\w+)", log).groups())
source = int(re.search(r"its source at 0x(\w+)", log)[1], 16)
sys.exit(not (start >= 0x280000000 and start + 0x20000 == source and end - start == 0x50000))
PY
not_chosen() { # <name> <reason>
    expect copy-$1 'Step limit 6, from' "$2: step limit 5 instead of 6" 'step 1 of 5 done' "$never" '!step 1 of 6'
}
not_chosen 4      'copy.txt or .gpu.launch.txt: the file for the case must say 1, 2 or 3'
not_chosen empty  'copy.txt or .gpu.launch.txt: the file for the case must say 1, 2 or 3'
not_chosen 1x     'copy.txt or .gpu.launch.txt: the file for the case must say 1, 2 or 3'
not_chosen form-3 'copy.txt or .gpu.launch.txt: the file for the launch form must say 1 or 2'
not_chosen not-high 'memory for the GPU: the high memory is not high'
chosen "$usual"
stopping=("${next}read the runlist, at 0xc00400" "${next}one try to stop the channel: write 0xc00494, 0xc22004 and 0xc00498"
    "${next}write 0x000600: the copy engine into reset, for good")
off_all='stopped after [0-9]* us: the channel is off its PBDMA and off its engine, and the copy engine is in reset'
copy_fails() { # <name> <reason> <how the stop went> <pattern before it>...
    local name=$1 why=$2 stop=$3
    shift 3
    expect copy-$name "${prepared6[@]}" "$@" "Step 6 has failed .*: $why" "${stopping[@]}" "$stop" \
        "GPU step 6 of 6 FAILED: $why" "${unknown4[@]}" "!step 6 of 6 done|CUT THE POWER NOW|THE COPY WORKS|doorbell 2"
}
copy_fails reset   'the GPU reports a fault: 0x041108 PBDMA events 0: 0x01000000, the engine is in reset, or was' "$off_all"
expect copy-reset  '!doorbell 1'
copy_fails no-mark 'mark A did not come in 1000 ms' "$off_all"
expect copy-no-mark '!doorbell 1'
copy_fails no-copy 'the copy is wrong: a byte at 0x' "$off_all" "${stage_b[@]}" 'NOT RIGHT'
expect copy-no-copy 'the target: not one byte was copied'
copy_fails wrong-byte 'the copy is wrong: a byte at 0x' "$off_all" "${stage_b[@]}" 'changed a byte at 0x' 'NOT RIGHT'
expect copy-band   "${prepared6[@]}" "${copied[@]:0:4}" 'Step 6 has failed .*: the memory of the channel is not right' \
    'GPU step 6 of 6 FAILED: the memory of the channel is not right' "${unknown4[@]}" '!step 6 of 6 done|CUT THE POWER NOW|THE COPY WORKS'
copy_fails stuck   'the channel did not leave in 200 ms: PBDMA ' \
    'the channel is NOT off its PBDMA and NOT off its engine, and the copy engine is in reset' "${stage_b[@]}" 'all 65536 bytes are right'
copy_fails hot     'told to stop: the chip is too hot' "$off_all"
expect copy-guard  "${prepared6[@]}" "${stage_b[@]}" 'changed a byte at 0x' 'a guard band has changed' "$cut" \
    "Switching off: a write outside the GPU's memory" 'PSCI SYSTEM_OFF' '\[host\] switched-off' "$never" \
    '!step 6 of 6 done|The board runs on|CUT THE POWER NOW'

# The probe. Without the file nobody speaks of it.
expect copy-good '!probe|0x404170'
probed=('GPU step 6 of 6 done' 'watched for 1[0-9] of 12 s' 'Now the probe: ' "${next}probe, group 1, the chip: read 0x022430"
    'the probe has begun')
cut_after=("$cut_now" 'stopped-by-test' "$never" '!FAILED|has failed|STILL ON|CHANGED IN THE WATCH')
expect probe-good  'Step 6 will be: case 1.*After a pass and the watch: the probe' "${probed[@]}" \
    "${next}probe, group 2, needed before the first write: read 0x404170" "${next}probe, group 3, .*: read 0xc00000" \
    "${next}probe, group 4, its first PBDMA: read 0x040108" "${next}probe, group 4, its channel 1: read 0xc20004" \
    "${next}probe, group 5, " "${next}probe, group 6, " "${next}probe, group 7, " "${next}probe, group 8, " \
    "${next}probe, group 9, .*: read 0x5043f0 0x409614 0x41a614" 'The probe is done: 140 registers read, 0 gave' "${cut_after[@]}"
expect probe-good  "$cut_now" 'heartbeat .*fan=full' "$cut_now" 'heartbeat' '!LEFT OUT|ERROR FLAGS'
[ "$(grep -ac 'probe 0x[0-9a-f]* ' "$logs/probe-good.log")" = 140 ] || fail probe-good "not one line for each register"
expect probe-0     'GPU step 6 of 6 done' "${cut_after[@]}" '!Now the probe|0x404170'
expect probe-yes   'NOTE: .gpu.probe.txt: the file for the probe must say 0 or 1: no probe' 'Step 6 will be: case 1' \
    'GPU step 6 of 6 done' "${cut_after[@]}" '!Now the probe|0x404170'
expect probe-5     'GPU step 5 of 5 done' "${cut_after[@]}" '!Now the probe|0x404170|step 6'
expect probe-stuck 'the channel did not leave in 200 ms' "$cut" '!Now the probe|0x404170|CUT THE POWER NOW'
expect probe-silent "${probed[@]}" 'ERROR FLAGS: ring 0x0 0x1' '0x022430 number of GPCs: 0xbadf1201 NO ANSWER' \
    '0x41a614 .*: 0xbadf1201 NO ANSWER' 'The probe is done: 140 registers read, 117 gave an error answer' "${cut_after[@]}"
expect probe-flags-stay "${probed[@]}" '0x022430 number of GPCs: 0xbadf1201 NO ANSWER' \
    'NOTE: the probe ended early, after 3 registers, 3 of them with an error answer: the error flags cannot be cleared' \
    "${cut_after[@]}" '!group 2'
expect probe-hot   "${probed[@]}" 'NOTE: the probe ended early, .*: told to stop: the chip is too hot. Step 6 has passed' \
    "NVIDIA's programs must stop, and only the power stops them: the chip is too hot" "$cut" \
    "Switching off: too hot while NVIDIA's programs still run on the GPU" 'PSCI SYSTEM_OFF' '\[host\] switched-off' \
    "$never" '!FAILED|has failed|work did not stop|The probe is done'

# Step 7. The numbers of the lists are 5, 4, 28, 34 and 7, in this order.
context_look=('Step limit 7, from' 'Reading the firmware for steps up to 7' 'Step 6 will be: case 1' "$terms"
    'step 5 of 7 done' 'THE COPY WORKS. Case 1' 'GPU step 6 of 7 done'
    'GPU step 7: a compute context, and a channel with it on the graphics engine. No kernel runs'
    "${next}read the graphics engine and FECS, 0x400700" "${next}read how many units there are, 0x022430"
    "${next}read all registers whose value matters or changes later, from 0x")
context_bind=("${context_look[@]}" 'taken: graphics engine 0, runlist at 0xc00000' "${next}write 0x400614, .* The first change of this step"
    "${next}write which units there are: 0x419bd8" 'memory for the context: .*All checked in memory'
    "${next}write 0x404170, 0x409614 and 0x41a614: reset the engine's context state"
    "${next}write 0x409800, 0x409500 and 0x409504: ask FECS to ")
context_lists=("${context_bind[@]}" 'FECS has bound the image at 0x' 'FECS was asked to .*: done after'
    "${next}write list 5 of the netlist, 561 entries" 'list 5 is written after'
    "${next}write list 4 of the netlist, 935 entries" 'list 4 is written after'
    "${next}write list 28 of the netlist, 22 entries")
context_save=("${context_lists[@]}" 'list 28 is written after' "${next}write list 34 of the netlist, 67 entries"
    "${next}write list 7 of the netlist, 1701 entries" 'list 7 is written after'
    "test. writes of the first context's lists: $context_writes\$")
context_c2=("${context_save[@]}" 'FECS has saved the first image: all five marks are there'
    'the channel has its copy of the image. All checked in memory'
    'the GPU has the list of the graphics engine, found the image at 0x' "${next}ring the doorbell 0xbb0090. Commands C1: the host leaves a mark"
    'mark C1 is there after' "${next}ring the doorbell 0xbb0090. Commands C2: select the compute class")
context_stop=("${context_c2[@]}" 'mark C2 is there after')
expect context-good "${context_stop[@]}" 'the memory of step 6 is as it was' "the context's memory is as it must be" \
    'it has read 2 entries of its ring' 'the 4 MiB behind the memory of the context are unchanged' \
    'THE COMPUTE CONTEXT WORKS: both marks are there' 'guard bands unchanged' \
    'GPU step 7 of 7 done' 'Now the GPU is watched for 12 s' \
    'watched for 1[0-9] of 12 s: guard bands and the 4 MiB behind unchanged' "$cut_now" 'heartbeat .*fan=full' \
    "$cut_now" 'heartbeat' 'stopped-by-test' "$never" '!FAILED|has failed|STILL ON|CHANGED IN THE WATCH|probe|ERROR FLAGS|Going on|still busy|does not answer'
expect context-case-2 'Step 6 will be: case 2' 'NOTE: step 7 follows only case 1 of step 6: step limit 6 instead of 7' \
    'GPU step 6 of 6 done' "${cut_after[@]}" '!GPU step 7'
expect context-probe 'Step 6 will be: case 1' 'NOTE: the probe comes only when step 6 is the last one. It will be left out' 'GPU step 7 of 7 done' "${cut_after[@]}" \
    '!Now the probe|probe, group'
context_fails() { # <name> <reason> <pattern before it>...
    local name=$1 why=$2
    shift 2
    expect context-$name "$@" "Step 7 has failed .*: $why" "GPU step 7 of 7 FAILED: $why" "${unknown4[@]}" \
        '!step 7 of 7 done|CUT THE POWER NOW|THE COMPUTE CONTEXT WORKS|doorbell 2'
}
context_fails no-answer '.*0x404170.*0xbadf1201' "${context_look[@]}"
expect context-no-answer "!the GPCs' memory unit from|write 0x400614"
context_fails bind 'FECS .*0x7' "${context_bind[@]}" 'FECS has bound the image at 0x'
expect context-bind '!write list 5'
context_fails bundle '.*list 28.*' "${context_lists[@]}"
expect context-bundle '!write list 34'
context_fails save 'FECS .*' "${context_save[@]}"
context_fails no-marks '.*mark.*' "${context_save[@]}"
for what in save no-marks; do
    expect context-$what '!has saved the first image|Commands C1'
done
context_fails ready 'mark C2 did not come in 1000 ms' "${context_c2[@]}"
context_fails class 'the GPU reports .*0x400100.*' "${context_c2[@]}"
# From the first change on. The temperature is read once a second.
context_fails hot  'told to stop: the chip is too hot' "${context_look[@]}" "${next}write 0x400614"
# What the marks mean is told only if one of them is the reason.
expect context-ready 'so the channel runs. The compute context was not loaded'
expect context-hot '!so the channel|so commands'
context_fails stuck 'the channel did not leave in' "${context_stop[@]}"
expect context-guard "${context_c2[@]}" 'changed a byte at 0x' 'a guard band has changed' "$cut" \
    "Switching off: a write outside the GPU's memory" 'PSCI SYSTEM_OFF' '\[host\] switched-off' "$never" \
    '!step 7 of 7 done|The board runs on|CUT THE POWER NOW|THE COMPUTE CONTEXT WORKS'

# Step 8.
vector_start=('Step limit 8, from' 'Step 6 will be: case 1'
    "${next}Reading our kernels, .gpu.kernels-sm_87.cubin and .gpu.kernels-sm_87.manifest"
    'Our kernels: [0-9]+ bytes at 0x.*, 4 in it, checksum and shape right' 'Calling ExitBootServices' "$terms"
    'mark C2 is there after' 'GPU step 7 of 8 done' 'GPU step 8: our first kernels, 201 launches, one at a time'
    "${next}ring the doorbell 0xbb0090 for launch 1 of 201: vector_add" 'test. launch 1, bank at 0x'
    'vector_add, the first time: 1 of 1 right' "${next}ring the doorbell for vector_add, launches 1 to 25 of 100"
    'test. launch 2, bank at 0x' "${next}ring the doorbell for vector_add, launches 51 to 75 of 100")
expect vector-good "${vector_start[@]}" "${next}ring the doorbell for vector_add, launches 76 to 100 of 100" \
    'vector_add, 100 times: 100 of 100 right' "${next}ring the doorbell for write_last, launches 1 to 25 of 100" \
    'write_last did 1000 rounds in at most' 'write_last, the 99 long ones: 99 of 99 right' 'the last write_last did [0-9]+ rounds' 'the channel is off after' \
    'code, constants, inputs and results are as they must be' \
    'OUR KERNELS RUN ON THE GPU: 201 of 201 launches right, all results compared. Error words not seen: 0' \
    'guard bands unchanged' 'GPU step 8 of 8 done' 'Now the GPU is watched for 12 s' \
    'watched for 1[0-9] of 12 s: guard bands and the 4 MiB behind unchanged' "$cut_now" 'heartbeat .*fan=full' \
    "$cut_now" 'heartbeat' 'stopped-by-test' "$never" '!FAILED|has failed|STILL ON|CHANGED IN THE WATCH|ERROR FLAGS|NOTE: ([0-9]+ descriptors|first in|it does)|instead of|Going on|still busy|does not answer'
no_kernels() { # <name> <reason>
    expect vector-$1 'Step limit 8, from' "${next}Reading our kernels" "$2" \
        'NOTE: without our kernels nothing beyond step 7 is done: step limit 7 instead of 8' \
        'Calling ExitBootServices' 'THE COMPUTE CONTEXT WORKS: both marks are there' 'GPU step 7 of 7 done' \
        "${cut_after[@]}" '!GPU step 8|vector_add, |Our kernels: '
}
no_kernels none '.gpu.kernels-sm_87.cubin: opening failed, status=0x800000000000000E'
no_kernels no-manifest '.gpu.kernels-sm_87.manifest: opening failed, status=0x800000000000000E'
no_kernels long '.gpu.kernels-sm_87.cubin: too large, 1048577 bytes'
no_kernels changed 'our kernels: GPU kernels: its checksum is not that of its manifest'
no_kernels other 'our kernels: there is no vector_add or no write_last in it'
expect vector-case-2 'Step 6 will be: case 2' 'step limit 6 instead of 8' 'GPU step 6 of 6 done' "${cut_after[@]}" \
    '!GPU step 7|Reading our kernels'
expect vector-not-asked 'GPU step 7 of 7 done' "${cut_after[@]}" '!GPU step 8|kernels-sm_87'
vector_fails() { # <name> <reason> <pattern after it>...
    local name=$1 why=$2
    shift 2
    expect vector-$name "${vector_start[@]}" "Step 8 has failed .*: $why" 'the last launch is number 57 of 201' "$@" \
        "GPU step 8 of 8 FAILED: $why" "${unknown4[@]}" '!step 8 of 8 done|CUT THE POWER NOW|OUR KERNELS RUN|to 100 of 100'
}
vector_fails wrong-number 'launch 57: 1 of 1024 results are wrong, first number 1000: ' ' stopped after'
vector_fails late-result 'launch 57: the kernel ended after its report: at the first look number 0 was not there' \
    ' stopped after'
expect vector-late-result 'the late result is there' 'has failed'
vector_fails hang 'launch 57: its mark did not come in 1000 ms' 'NOT stopped after'
vector_fails hot 'told to stop: the chip is too hot' 'it was still under way when the step ended for another reason' \
    'NOT stopped after'
expect vector-hang '!still under way|doorbell was not rung'

# Step 9.
matrix_start=('Step limit 9, from' 'Step 6 will be: case 1' "${next}Reading our kernels"
    'Our kernels: [0-9]+ bytes at 0x.*, 4 in it, checksum and shape right'
    'Step 9 will be: case 1, matrix products of made-up numbers' 'Calling ExitBootServices' "$terms"
    'GPU step 7 of 9 done' 'write_last, the 99 long ones: 99 of 99 right'
    'OUR KERNELS RUN ON THE GPU: 201 of 201 launches right, all results compared. Error words not seen: 0'
    'guard bands unchanged' 'GPU step 8 of 9 done. Its channel stays for step 9'
    'GPU step 9: matrix products, 41 launches, one at a time' 'made-up weights and 4 vectors: written in'
    "${next}ring the doorbell for product 1 of 41: a matrix of 256x1024 and a vector"
    'the first product: 1 of 1 right' "${next}ring the doorbell for each shape once")
matrix_done=("${next}ring the doorbell for each shape 5 times" 'each shape 5 times: 25 of 25 right'
    "${next}ring the doorbell for the largest shape 10 times" 'the largest shape: 10 of 10 right'
    '512x1024: 10 times, .* GB/s of weights in the mean'
    'clocks: GPC 0 306000000 Hz, GPUSYS 918000000 Hz, memory [0-9]+ Hz$' 'the channel is off after'
    'it has read 244 entries of its ring' 'code, constants, inputs and results are as they must be')
matrix_well='!FAILED|has failed|STILL ON|CHANGED IN THE WATCH|ERROR FLAGS|instead of|Going on|still busy|does not answer'
expect matrix-good "${matrix_start[@]}" "${matrix_done[@]}" \
    'THE MATRIX PRODUCT IS RIGHT: 41 of 41, bits equal in 41 of 41. Error words not seen: 0' \
    'guard bands unchanged' 'GPU step 9 of 9 done' 'Now the GPU is watched for 12 s' \
    'watched for 1[0-9] of 12 s: guard bands and the 4 MiB behind unchanged' "$cut_now" 'heartbeat .*fan=full' \
    "$cut_now" 'heartbeat' 'stopped-by-test' "$never" "$matrix_well|BITS DIFFER"
expect matrix-file-1 "${matrix_start[@]}" \
    'NOTE: launch 204, 512x1024: BITS DIFFER from the CPU.s in 1 of 512 rows, first row 100' "${matrix_done[@]}" \
    'THE MATRIX PRODUCT IS RIGHT: 41 of 41, bits equal in 40 of 41' 'GPU step 9 of 9 done' "${cut_after[@]}" \
    "$matrix_well"
expect matrix-memory-fast "${matrix_start[@]}" "${matrix_done[@]}" 'memory 3199000000 Hz' \
    'THE MATRIX PRODUCT IS RIGHT: 41 of 41, bits equal in 41 of 41' 'GPU step 9 of 9 done' "${cut_after[@]}" \
    "$matrix_well"
no_matrix() { # <name> <reason>
    expect matrix-$1 'Step limit 9, from' "${next}Reading our kernels" "$2" \
        'NOTE: step 9 is left out: step limit 8 instead of 9' 'Calling ExitBootServices' \
        'OUR KERNELS RUN ON THE GPU: 201 of 201' 'GPU step 8 of 8 done' "${cut_after[@]}" \
        '!GPU step 9|Step 9 will be|MATRIX|of 41'
}
no_matrix old-image 'our kernels, for step 9: there is no mv_panel in it'
no_matrix file-4 '.gpu.matrix.txt: the file for step 9 must say 1, 2 or 3'
no_matrix file-empty '.gpu.matrix.txt: the file for step 9 must say 1, 2 or 3'
expect matrix-no-window 'Step limit 9, from' 'Step 9 will be: case 3, matrix products with weights in high memory' \
    "high memory for the weights: the window's memory is not high" \
    'NOTE: step 9 is left out: step limit 8 instead of 9' 'Calling ExitBootServices' \
    'OUR KERNELS RUN ON THE GPU: 201 of 201' 'GPU step 8 of 8 done' "${cut_after[@]}" '!GPU step 9|MATRIX'
expect matrix-none 'NOTE: without our kernels nothing beyond step 7 is done: step limit 7 instead of 9' \
    'GPU step 7 of 7 done' "${cut_after[@]}" '!GPU step [89]|MATRIX'
matrix_fails() { # <name> <reason> <pattern after it>...
    local name=$1 why=$2
    shift 2
    expect matrix-$name "${matrix_start[@]}" "Step 9 has failed with the matrix products: $why" \
        'the last launch is number 204 of 242' "$@" "GPU step 9 of 9 FAILED: $why" "${unknown4[@]}" \
        '!step 9 of 9 done|CUT THE POWER NOW|MATRIX PRODUCT IS RIGHT|each shape 5 times'
}
matrix_fails wrong-row 'launch 204: 1 of 512 results are too far off, first row 100: ' ' stopped after'
expect matrix-wrong-row '512x1024 with vector 2: 1 rows are wrong, in 1 of 4 blocks' 'has failed'
# Each boot has other numbers, so now and then a wrong result is near enough.
matrix_fails old-input 'launch 204: 5[01][0-9] of 512 results are too far off, first row [0-9]: ' ' stopped after'
expect matrix-old-input 'all of them are the right ones for vector 1' 'has failed'
expect matrix-wrong-row 'Looking whether they still come' 'after [0-9]+ ms more still not right: 1 of 512 results'
matrix_fails late-result 'launch 204: the kernel ended after its report: at the first look number 0 was not there' \
    ' stopped after'
expect matrix-late-result '512x1024 with vector 2: 1 rows are wrong' 'the late result is there' \
    'THEY CAME LATE: after [0-9]+ ms more all of them are right' 'has failed'
matrix_fails no-results 'launch 204: its mark is there, and no result' ' stopped after'
matrix_fails beside 'launch 204: the memory beside the products changed, first at byte 0x1800' ' stopped after'
matrix_fails hang 'launch 204: its mark did not come in 1000 ms' 'NOT stopped after'
matrix_fails hot 'told to stop: the chip is too hot' 'it was still under way when the step ended for another reason' \
    'NOT stopped after'

# Case 2: more than 510 launches in all, so that the ring goes round, and each
# place of a launch is used at least twice.
minute_start=('Step limit 9, from' 'Step 9 will be: case 2, the same and then a minute of Granite.s launches'
    'GPU step 8 of 9 done. Its channel stays for step 9'
    'GPU step 9: case 2, matrix products, 41 launches, then for 12 s the 184 launches of one Granite token'
    "${next}ring the doorbell for product 1 of 41: a matrix of 128x1024 and a vector"
    'the first product: 1 of 1 right' 'the largest shape: 10 of 10 right'
    "${next}ring the doorbell for 12 s. The CPU writes each vector, and the places of launches")
expect matrix-minute "${minute_start[@]}" 'the minute: [0-9]+ of [0-9]+ right' ' launches of the minute, ' \
    'the minute: [0-9]+ launches in 1[2-9][0-9]+ ms' 'the 184 matrix products of a token, [0-9]+ times: the kernels' \
    'the channel is off after' 'it has read [0-9]+ entries of its ring' \
    'code, constants, inputs and results are as they must be' 'THE MATRIX PRODUCT IS RIGHT: ' \
    'guard bands unchanged' 'GPU step 9 of 9 done' 'watched for 1[0-9] of 12 s: guard bands and the 4 MiB' \
    "${cut_after[@]}" "$never" "$matrix_well|BITS DIFFER|another number than the doorbells"
python3 -I - "$logs/matrix-minute.log" <<'PY' || fail matrix-minute "not as many launches as there must be"
import re, sys
log = open(sys.argv[1], errors="replace").read()
right, all, equal, too = map(int, re.search(
    r"IS RIGHT: (\d+) of (\d+), bits equal in (\d+) of (\d+)", log).groups())
minute = int(re.search(r"the minute: (\d+) launches in", log)[1])
# The last one: step 6 has a ring, too.
get = int(re.findall(r"it has read (\d+) entries of its ring", log)[-1])
assert right == all == equal == too == 41 + minute, (right, all, equal, too, minute)
assert 2 + 201 + all > 512 + 100, all
assert get == (2 + 201 + all) % 512, (get, all)
print(f"PASS matrix-minute: {minute} launches, the ring went round")
PY
minute_fails() { # <name> <reason> <pattern after it>...
    local name=$1 why=$2
    shift 2
    expect matrix-minute-$name "${minute_start[@]}" "Step 9 has failed with the minute of matrix products: $why" \
        'the last launch is number 552 of 552' \
        'in the minute: token 2, launch 126 of its 184, vector 2 at place 2 of 4. Its memory is place 55, and its entry of the ring 41' \
        "$@" "GPU step 9 of 9 FAILED: $why" "${unknown4[@]}" '!step 9 of 9 done|CUT THE POWER NOW|MATRIX PRODUCT IS RIGHT'
}
minute_fails input 'launch 552: 12[0-9] of 128 results are too far off, first row [0-9]: ' ' stopped after'
expect matrix-minute-input '128x2048 with vector 2: 12[0-9] rows are wrong' \
    'all of them are the right ones for vector 1' 'has failed'
minute_fails hang 'launch 552: its mark did not come in 1000 ms' 'NOT stopped after'
# Case 3: every MiB of the weights once.
window_start=('Step limit 9, from' 'Step 9 will be: case 3, matrix products with weights in high memory'
    'Weights in high memory: 0x2[89ab][0-9a-f]* to 0x.*, guards included' 'Calling ExitBootServices'
    '47185920 bytes of made-up weights in high memory, from 0x2[89ab][0-9a-f]* on: written and read again in'
    'GPU step 1 of 9' 'the tables also show the window with weights in high memory, read-only'
    'GPU step 8 of 9 done. Its channel stays for step 9'
    'GPU step 9: case 3, matrix products with weights in high memory, 1 launch and then 45 of 512x1024'
    "${next}ring the doorbell for product 1 of 46: a matrix of 256x1024 and a vector"
    'the first product: 1 of 1 right' "${next}ring the doorbell for 45 matrices of 512x1024 in high memory")
expect matrix-window "${window_start[@]}" 'the weights in high memory: 45 of 45 right' \
    '512x1024: 45 times, .* GB/s of weights in the mean' 'the channel is off after' \
    'it has read 249 entries of its ring' 'the weights in high memory are as they were written' \
    'code, constants, inputs and results are as they must be' \
    'THE MATRIX PRODUCT IS RIGHT: 46 of 46, bits equal in 46 of 46' 'guard bands unchanged' 'GPU step 9 of 9 done' \
    'watched for 1[0-9] of 12 s: guard bands and the 4 MiB' "${cut_after[@]}" "$never" "$matrix_well|BITS DIFFER"
window_ends=("${unknown4[@]}" '!step 9 of 9 done|CUT THE POWER NOW|MATRIX PRODUCT IS RIGHT')
expect matrix-window-wrong-row "${window_start[@]}" \
    'Step 9 has failed with the matrix products from high memory: launch 204: 1 of 512 results are too far off, first row 100' \
    'the last launch is number 204 of 247' ' stopped after' 'the weights in high memory are as they were written' \
    'GPU step 9 of 9 FAILED: launch 204' "${window_ends[@]}"
expect matrix-window-weights "${window_start[@]}" 'bits equal to the CPU.s in 45 of 45' \
    'launch 247: a MiB of the weights in high memory changed, first at byte 0x100000' "${window_ends[@]}"
expect matrix-window-weights-guard "${window_start[@]}" 'changed a byte at 0x2' 'guard' \
    '!step 9 of 9 done|CUT THE POWER NOW|MATRIX PRODUCT IS RIGHT'

# Step 10.
no_answer() { # <name> <the last step in the limit> <reason>...
    local name=$1 of=$2
    shift 2
    expect answer-$name 'Step limit 10, from' "$@" 'GPU step 8 of '$of' done. Its channel stays for step 9' \
        'THE MATRIX PRODUCT IS RIGHT: ' "GPU step 9 of $of done" "${cut_after[@]}" '!GPU step 10|THE MODEL HAS'
}
left_out='NOTE: step 10 is left out: step limit 9 instead of 10'
no_answer no-llm 9 'this kernel has no language model' "$left_out" 'Calling ExitBootServices'
if [ -n "$with_model" ]; then
    tokens='[5, 58, 28, 27, 27, 27, 27, 27]'
    tokens=${tokens//[/\\[}
    answer_start=('Model in memory: 3 files' 'Step limit 10, from' 'Step 9 will be: case 1, matrix products of made-up numbers'
        'Weights in high memory: 0x2[89ab][0-9a-f]* to 0x.*, guards included' 'Calling ExitBootServices'
        "^.llm.  Answer tokens: $tokens" 'answer is the recorded one. For the GPU: 15 weight matrices, 139264 bytes'
        "139264 bytes of the model's weights in high memory, from 0x2[89ab][0-9a-f]* on: written in the kernel's order, and each found at its place"
        'GPU step 1 of 10' 'the tables also show the window with weights in high memory, read-only'
        'THE MATRIX PRODUCT IS RIGHT: 41 of 41, bits equal in 41 of 41'
        'GPU step 9 of 10 done. Its channel stays for step 10 and is taken off after it'
        'GPU step 10: the model answers' "${next}ring the doorbell for all products of one token of the model")
    answer_bits=("${answer_start[@]}" "first token's products: 15 of 15 compared, all within the bound. BITS EQUAL TO THE CPU'S IN 15 OF 15"
        'one token, compared: .* in 15 launches' "${next}ring the doorbell for the answer")
    # What the end says about the answer's products, and the notes behind it.
    # The answer's own lines come before the second pass begins.
    answer_there=("^.llm.  End of the GPU's answer: MaxTokens" "^.llm.  GPU answer tokens: $tokens"
        'GPU for all matrix products, CPU for the rest: prompt 46 tokens in [0-9]+ ms, .* answer 7 steps in'
        'distance of a logit from the CPU.s, after the prompt and after each step:( [0-9.]+){8}$'
        'the answer is there: 750 products in 750 launches, and its words are the CPU.s'
        'the answer: .* in 750 launches' "${next}ring the doorbell for a second pass over the prompt and the answer")
    answer_is_done() { # <products with equal bits in the first part> <and in the second pass> [note]
        local bits_equal=$1 checked_equal=$2
        shift 2
        answer_done=("${answer_there[@]}"
        "the second pass's products: 750 of 750 compared, all within the bound. BITS EQUAL TO THE CPU'S IN $checked_equal OF 750"
        'the model used [0-9]+ KiB of its stack' 'Highest temperature: 40.2 C' 'the second pass, compared: .* in 750 launches'
        'the channel is off after' 'it has read 223 entries of its ring' 'the weights in high memory are as they were written'
        'code, constants, inputs and results are as they must be'
        'us between two looks after the PMU' 'us of them while the CPU worked for itself: between looks [0-9]+ and [0-9]+ after launch '
        'THE MODEL HAS ANSWERED WITH ALL ITS MATRIX PRODUCTS ON THE GPU: 750 products in 750 launches for the answer, 15 in 15 for the token compared before, and 750 in 750 for the second pass. Error words not seen: 0'
        "THE CPU HAS COMPARED EVERY PRODUCT OF THE SECOND PASS: 750 of 750, all within the bound, $checked_equal with the CPU's bits. .* $bits_equal of 15 have the CPU's bits"
        "The answer's own products were not compared. Its logits have the same bits as the second pass's at all 8 positions. That speaks against any fault that changes a logit. A very small one can be rounded away before, and 226 products reach no logit at all. No logit is further than 0.0000" "$@"
        'ON THE CPU: embedding, norms, rotary positions, attention, activation, cache and the choice of each token'
        'guard bands unchanged' 'GPU step 10 of 10 done')
    }
    answer_is_done 15 750
    expect answer-good "${answer_bits[@]}" "${answer_done[@]}" 'Now the GPU is watched for 12 s' \
        'watched for 1[0-9] of 12 s: guard bands and the 4 MiB behind unchanged' "$cut_now" 'heartbeat .*fan=full' \
        "$cut_now" 'heartbeat' 'stopped-by-test' "$never" "$matrix_well|BITS DIFFER|OTHER BITS|A LOGIT FURTHER"
    answer_is_done 14 750 'NOTE: PRODUCTS WITH OTHER BITS'
    expect answer-bits-only "${answer_start[@]}" \
        "15 of 15 compared, all within the bound. BITS EQUAL TO THE CPU'S IN 14 OF 15" \
        'NOTE: 1 RESULTS HAVE OTHER BITS.* The first one: ' "${answer_done[@]}" "${cut_after[@]}" "$matrix_well|A LOGIT FURTHER"
    # The same product has another lowest bit in the answer and in the second pass, as
    # from a kernel that rounds in another way: both have the same logits, and the
    # comparison shows it.
    answer_is_done 15 749 'NOTE: PRODUCTS WITH OTHER BITS'
    expect answer-both-bits "${answer_bits[@]}" "${answer_there[@]}" "BITS EQUAL TO THE CPU'S IN 749 OF 750" \
        'NOTE: 1 RESULTS HAVE OTHER BITS. That is no failure, .* The first one: .*, row 3: '
    expect answer-both-bits "${answer_done[@]}" "${cut_after[@]}" "$matrix_well|A LOGIT FURTHER"
    # The same image with the limit of step 9 does what the other one does.
    expect answer-not-asked "^.llm.  Answer tokens: $tokens" "${matrix_done[@]}" 'GPU step 9 of 9 done' \
        "${cut_after[@]}" "!GPU step 10|THE MODEL HAS|of the model's weights|For the GPU: "
    no_answer other-prompt 9 "NOTE: the CPU's answer is not the recorded one" 'NOTE: step 10 needs a model that has answered'
    no_answer no-model 9 'NOTE: the model has given no answer on the CPU' 'NOTE: step 10 needs a model that has answered'
    no_answer no-window 9 "high memory for the weights: the window's memory is not high" "$left_out"
    no_answer case-2 9 'step 10 goes only with case 1 of step 9' "$left_out"
    answer_fails() { # <name> <reason> <pattern after it>...
        local name=$1 why=$2
        shift 2
        expect answer-$name "Step 10 has failed $why" "$@" "GPU step 10 of 10 FAILED: " "${unknown4[@]}" \
            '!step 10 of 10 done|CUT THE POWER NOW|THE MODEL HAS ANSWERED'
    }
    compared='with the products of one token of the model, compared: '
    answer='with the answer of the model: '
    for what in wrong-row old-input; do
        expect answer-$what "${answer_start[@]}" 'the model has ended early, at or after the matrix model.layers.0.'
        answer_fails $what "${compared}the model: a product is outside its bound" 'the last launch is number 246 of 246' \
            ' stopped after' "!$answer|for the answer"
    done
    in_answer() { # <name> <reason> <pattern after it>...
        local name=$1 why=$2
        shift 2
        expect answer-$name "${answer_bits[@]}"
        answer_fails $name "$answer$why" 'the last launch is number 287 of 287' \
            'for the model: 15 launches of one token, compared, 29 of the answer and 0 of the second pass have ended well' "$@" \
            "!GPU answer tokens"
    }
    in_answer hang 'launch 287: its mark did not come in 1000 ms' 'us between two looks after the PMU' 'us of them while the CPU worked for itself: ' 'NOT stopped after'
    in_answer hot 'told to stop: the chip is too hot' 'it was still under way when the step ended for another reason' \
        'NOT stopped after'
    in_answer no-results 'launch 287: its mark is there, and no result' ' stopped after'
    in_answer no-row 'launch 287: its mark is there, but 1 of [0-9]+ rows have no result, first row 3' ' stopped after'
    in_answer late-result 'launch 287: the kernel ended after its report: at the first look number 3 was not there' ' stopped after'
    in_answer no-number 'launch 287: the result of row 3 is infinite or no number: 0x7fc00000' ' stopped after'
    in_answer beside 'launch 287: the memory beside the products changed, first at byte 0x' ' stopped after'
    # What goes wrong only in the second pass, after a good answer: that stays on
    # serial. The second matrix is at work for a piece of 16 tokens, and its products
    # are compared after the last of them.
    checked='with the second pass over the answer, compared: '
    in_checked() { # <name> <reason> <last launch> <those that ended well> <pattern after it>...
        local name=$1 why=$2 last=$3 well=$4
        shift 4
        expect answer-$name "${answer_bits[@]}" "${answer_there[@]}"
        answer_fails $name "$checked$why" "the last launch is number $last of $last" \
            "for the model: 15 launches of one token, compared, 750 of the answer and $well of the second pass have ended well" "$@"
    }
    in_checked checked-row 'the model: a product is outside its bound' 1039 32 'us between two looks after the PMU' 'us of them while the CPU worked for itself: ' ' stopped after'
    expect answer-checked-row "the second pass's products: [0-9]+ of 750 compared and within the bound, then it ended early" \
        'the model has ended early, at or after the matrix model.layers.0.*, row 3: '
    in_checked checked-hang 'launch 1037: its mark did not come in 1000 ms' 1037 29 'us between two looks after the PMU' 'us of them while the CPU worked for itself: ' 'NOT stopped after'
    in_checked checked-hot 'told to stop: the chip is too hot' 1037 29 \
        'it was still under way when the step ended for another reason' 'us between two looks after the PMU' 'us of them while the CPU worked for itself: ' 'NOT stopped after'
    # One bit, which the bound permits. But the answer had another one.
    other_logits='the model: the second pass has other logits than the answer'
    in_checked checked-bits "$other_logits" '1[67][0-9][0-9]' '[67][0-9][0-9]' ' stopped after'
    expect answer-checked-bits "BITS EQUAL TO THE CPU'S IN [0-9]+ OF" 'NOTE: 1 RESULTS HAVE OTHER BITS. Somebody' '!That is no failure' \
        'the model has ended early, .*: position [0-7] of 7, 0 is after the prompt: of [0-9]+ logits of the answer [0-9]+ have other bits'
    # What cannot be compared is no pass, and does not take the time of one.
    # One distance is missing, too.
    expect answer-few-logits "${answer_bits[@]}" "${answer_there[@]/'{8}'/'{7}'}"
    answer_fails few-logits "${checked}the model: the answer's logits were not kept at every position" \
        'the last launch is number 1007 of 1007' \
        'for the model: 15 launches of one token, compared, 750 of the answer and 0 of the second pass have ended well' ' stopped after'
    # An old vector in one product of the answer, in its last step. Its words stay
    # right, and all products of the second pass are.
    in_checked step-input "$other_logits" 1757 750 ' stopped after'
    expect answer-step-input "BITS EQUAL TO THE CPU'S IN 750 OF 750" 'the model has ended early, .*: position 7 of 7, 0 is after the prompt'
    # Nobody reads those weights, and the looks at them come at the end. The answer
    # was right, and still the step has failed.
    expect answer-weights "${answer_bits[@]}" "${answer_there[@]}" 'a MiB of the weights in high memory changed, first at byte 0x' \
        "${unknown4[@]}" '!step 10 of 10 done|CUT THE POWER NOW|THE MODEL HAS ANSWERED'
    # Every product is a number, and only the words say that they are wrong.
    expect answer-wrong-word "${answer_bits[@]}" "GPU answer tokens: \\[5, " "its answer is not the CPU's, $tokens"
    answer_fails wrong-word "${answer}the model: its answer is not the CPU's" ' stopped after' '!outside its bound'
    # What the CPU does itself may fail, too, and is no wrong product. The prompt goes
    # through each matrix in one piece, so more launches come before the next one.
    expect answer-cpu-fails "${answer_bits[@]}" 'the model has ended early, at or after the matrix model.layers.*: .*made to fail'
    answer_fails cpu-fails "${answer}the model: something has failed on the CPU" 'the last launch is number [23][0-9][0-9] of ' \
        ' stopped after' '!outside its bound|GPU answer tokens'
fi

# A second builder of the image for ACR, written from the tables in sources.md:
# the kernel must print the same checksum. And what it loaded into the GSP, and
# the descriptor that it gave to ACR.
python3 -I - "$work/files-acr" "$logs/acr-good.log" <<'PY' || fail acr-good "not the image we expect"
import hashlib, pathlib, re, struct, sys
file = lambda name: (pathlib.Path(sys.argv[1]) / name).read_bytes()
log = open(sys.argv[2], errors="replace").read()
netlist = file("NETC_img_prod_encrypted.bin")
fecs_data, fecs_code, gpccs_data, gpccs_code = (
    netlist[at:at + size] for _, size, at in struct.iter_unpack("<III", netlist[8:56]))
wpr1 = int(re.search(r"wpr1 0x(\w+) to", log)[1], 16)
image = bytearray(0x41100)
def put(at, *parts):
    for part in parts:
        part = part if isinstance(part, bytes) else struct.pack("<I", part)
        image[at:at + len(part)] = part
        at += len(part)
put(0, 13, 0x100, 1, 0, 1, 1)
put(24, 3, 0x2F100, 1, 1, 0, 1)
put(48, 2, 0x36100, 1, 1, 0, 1)
put(72, 0xFFFFFFFF)
put(0x100, file("pmu_pkc_prod_sig.bin"), 0x1000, 0x8000, 0x1E000, 0, 0, 0x27000, 0x100)
put(0x1000, file("gpmu_ucode_next_prod_image.bin"))
put(0x2F100, file("gpccs_pkc_sig_encrypt.bin"), 0x30000, 0x5000, 0x1000, 0x100, 0x3800, 0x36000, 0x100,
    0x100, 0x4F00, 0x5000, 0x1000, 8)
put(0x30000, file("gpccs_encrypt_prod.bin")[16:], gpccs_code)
put(0x35000, gpccs_data)
put(0x36024, struct.pack("<QII12xQIII", wpr1 + 0x30100, 0, 0x4F00, wpr1 + 0x35000, 0x1000, 1, 0))
put(0x36100, file("fecs_pkc_sig_encrypt.bin"), 0x37000, 0x8A00, 0x1600, 0x100, 0x9E00, 0x41000, 0x100,
    0x100, 0x8900, 0x8A00, 0x1600, 0)
put(0x37000, file("fecs_encrypt_prod.bin")[16:], fecs_code)
put(0x3FA00, fecs_data)
put(0x41024, struct.pack("<QII12xQIII", wpr1 + 0x37100, 0, 0x8900, wpr1 + 0x3FA00, 0x1600, 1, 0))
assert len(image) == 0x41100
size, at, told, pmu, own = re.search(
    r"Image (\d+) bytes at 0x(\w+), checksum begins (\w+)\. PMU's descriptor at 0x(\w+), ACR's at 0x(\w+)\.",
    log).groups()
assert (int(size), told) == (len(image), hashlib.sha256(image).hexdigest()[:16]), (size, told)
descriptor = [int(word, 16) for word in re.search(r"ACR's descriptor:((?: \w+){24})", log)[1].split()]
at, pmu = int(at, 16), int(pmu, 16)
halves = lambda address: [address & 0xFFFFFFFF, address >> 32]
assert descriptor == [0, 0, 1] + [0] * 14 + [0x41100] + halves(at) + halves(pmu) + [0, 0], descriptor
count = total = 0
for name, port, place in (("text.encrypt", 0x110184, 0x11000000), ("data.encrypt", 0x1101C4, 0x01000000),
                          ("manifest.encrypt.bin.out", 0x1101C4, 0x0100F800)):
    for (word,) in struct.iter_unpack("<I", file(f"acr-gsp.{name}.bin.prod")):
        for part in (port, place, word):
            total = (total ^ part) * 0x01000193 & 0xFFFFFFFF
        place += 4
        count += 1
assert f"words {count}, sum {total}\n" in log, (count, total)
print("PASS acr-good: image, descriptor and loader are those of the second builder")
PY

# QEMU has no caches, so nothing it does shows whether they are looked after.
# But the kernel says what it cleaned and invalidated: both guard bands in each
# of the three looks at them, and before the first change each of the three
# pages. And the instruction that also invalidates is in the image.
python3 -I - "$efi" "$logs/fw-good.log" <<'PY' || fail fw-good "cache maintenance is missing"
import re, sys
log = open(sys.argv[2], errors="replace").read()
base, start, end = (int(re.search(p, log)[1], 16) for p in (
    r"Memory for the GPU: 64 MiB at 0x(\w+)", r"with guards 0x(\w+) to", r"with guards 0x\w+ to 0x(\w+)"))
line = r"cleaned and invalidated 0x(\w+), bytes (\d+)"
def cleaned(text):
    return [(int(a, 16), int(n)) for a, n in re.findall(line, text) if start <= int(a, 16) < end]
guards = [(start, base - start), (base + (64 << 20), end - base - (64 << 20))]
pages = [(base + 4096 * i, 4096) for i in range(3)]
before, after = log.split("FIRST CHANGE")
assert cleaned(before) == guards * 2 + pages, cleaned(before)
assert cleaned(after) == guards, cleaned(after)
image = open(sys.argv[1], "rb").read()
words = memoryview(image[: len(image) // 4 * 4]).cast("I")
assert any(word & ~0x1F == 0xD50B7E20 for word in words), "no dc civac"
print("PASS fw-good: guards and pages are cleaned and invalidated")
PY

# The steps run on UEFI's stack, which is 128 KiB. Half of it must be enough: a
# panic needs some, too, and the real driver's is a little smaller. The test build
# fills the free stack with a pattern and says how far down it has changed.
# shellcheck disable=SC2013
for log in $(grep -al 'stack for the GPU steps' "$logs"/*.log); do
    kib=$(sed -nE 's/^.*stack for the GPU steps, KiB: ([0-9]+)$/\1/p' "$log" | tail -1)
    [ "${kib:-99}" -le 56 ] || fail "$(basename "$log" .log)" "the GPU steps used $kib KiB of the stack"
done
expect context-good 'stack for the GPU steps, KiB: [0-9]+$'
expect vector-good 'stack for the GPU steps, KiB: [0-9]+$'
expect matrix-good 'stack for the GPU steps, KiB: [0-9]+$'
[ -z "$with_model" ] || expect answer-good 'stack for the GPU steps, KiB: [0-9]+$'

# Files and memory that are not used after all are free again.
usable() { sed -nE 's/^\[mem\] .* ([0-9]+) MiB usable.*/\1/p' "$logs/$1.log"; }
for name in changed short long missing none; do
    [ -n "$(usable fw-$name)" ] && [ "$(usable fw-$name)" -ge $(($(usable good) - 1)) ] ||
        fail fw-$name "$(usable fw-$name) MiB free, $(usable good) without firmware"
done
[ "$(usable no-room)" -ge $(($(usable good) - 1)) ] || fail no-room "the firmware's memory is not free"

# Nothing lies in the GPU's memory or its guards, and they lie where they must.
for name in fw-good high everything acr-good pmu-good copy-good context-good vector-good matrix-good ${with_model:+answer-good}; do
    python3 -I - "$name" "$logs/$name.log" <<'PY' || fail $name "memory overlaps"
import re, sys
log = open(sys.argv[2], errors="replace").read()
MIB = 1 << 20
def number(pattern):
    return [int(x, 16) for x in re.findall(pattern, log, re.M)]
base, = number(r"Memory for the GPU: 64 MiB at 0x(\w+)")
start, = number(r"with guards 0x(\w+) to")
end, = number(r"with guards 0x\w+ to 0x(\w+)")
assert base % (2 * MIB) == 0 and start + MIB <= base and base + 65 * MIB <= end <= 0x280000000
known = {n: int(a, 16) for n, a in re.findall(r"in use: (\S+) 0x(\w+)", log)}
used = {"image": (known["image"], known["image-end"])}
assert known["image"] < known["image-end"] < known["image"] + 16 * MIB
for n in ("stack", "tables", "tree"):
    assert known[n]
    used[n] = (known[n], known[n] + 1)
mib, at = re.search(r"Initialized: (\d+) MiB at 0x(\w+)", log).groups()
used["heap"] = (int(at, 16), int(at, 16) + int(mib) * MIB)
for low, high in re.findall(r"Weights in high memory: 0x(\w+) to 0x(\w+), guards included", log):
    used["weights"] = (int(low, 16), int(high, 16))
    others = {n: r for n, r in used.items() if n != "weights" and r[0] < int(high, 16) and int(low, 16) < r[1]}
    assert not others, others
files = re.findall(r"^\[\w+\] +(\S+): (\d+) bytes$\n(?:.* of .* MiB\n)*.*checksum right.* at 0x(\w+)$", log, re.M)
for n, size, at in files:
    used[n] = (int(at, 16), int(at, 16) + int(size))
if sys.argv[1] == "everything":
    w, h, line, at = re.search(r"Graphics service: (\d+)x(\d+), pixels per line (\d+).*address 0x(\w+)", log).groups()
    used["screen"] = (int(at, 16), int(at, 16) + int(h) * int(line) * 4)
assert len(files) == {"everything": 3, "acr-good": 11, "pmu-good": 11, "copy-good": 11, "context-good": 11,
                      "vector-good": 11, "matrix-good": 11, "answer-good": 14}.get(sys.argv[1], 1), files
for size, at in re.findall(r"Our kernels: (\d+) bytes at 0x(\w+)", log):
    used["kernels"] = (int(at, 16), int(at, 16) + int(size))
inside = {n: r for n, r in used.items() if r[0] < end and start < r[1]}
assert not inside, inside
print(f"PASS {sys.argv[1]}: guards {start:#x} to {end:#x}, apart from {', '.join(used)}")
PY
done

aavmf_summary || echo firmware >> "$failures"
if [ -s "$failures" ]; then
    echo "FAIL: $(wc -l < "$failures") checks, logs in $logs"
    exit 1
fi
last=9; [ -z "$with_model" ] || last=10
echo "PASS: GPU steps 1 to $last, $(find "$logs" -name '*.log' | wc -l) boots"
