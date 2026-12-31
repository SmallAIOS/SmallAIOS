#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# test-boot-screen.sh — boot the kernel in QEMU with different screens and
# compare what they show, pixel by pixel, with the picture the kernel's
# drawing code makes on this computer (OpenSpec boot-splash-branding-v1).
# Also checks the live panel that the kernel writes into display memory after
# leaving UEFI, that it is refused when anything is odd about that memory, and
# what it shows after a fatal error.
#
# Usage: test-boot-screen.sh <smallaios-uefi-virt-test.efi> <boot_picture> [log directory] [model directory]
#                            [image with more cores]
#
# The image must be built with `--features cooling-test,boot-screen`. If it has
# `llm` too, give the tiny test model with a SHA256SUMS: one more boot then
# checks that the panel goes on while the kernel answers a prompt. With an
# image that has `more-cores` as well, a boot with two cores checks that the
# panel says on how many cores the answer was worked out.
# `boot_picture` is the example program of the kernel crate:
#   cargo build -p smallaios-kernel --features no-global-alloc --example boot_picture
# Needs qemu-system-aarch64, the AAVMF firmware, mtools, dtc and python3.

set -uo pipefail

[ $# -ge 2 ] || { sed -n '/^# Usage/,/^$/p' "$0"; exit 2; }
efi=$1
picture=$2
logs=${3:-boot-screen-logs}
model=${4:-}
cores_efi=${5:-}
[ -f "$efi" ] && [ -x "$picture" ] || { echo "FAIL: $efi or $picture is missing"; exit 1; }
mkdir -p "$logs"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

img=$work/boot.img
dd if=/dev/zero of="$img" bs=1M count=64 status=none
mformat -F -v SMALLAIOS -i "$img" ::
mmd -i "$img" ::/EFI ::/EFI/BOOT
mcopy -i "$img" "$efi" ::/EFI/BOOT/BOOTAA64.EFI || exit 1
machine=virt,gic-version=3,acpi=off,virtualization=on
qemu-system-aarch64 -M "$machine,dumpdtb=$work/virt.dtb" -cpu cortex-a72 -m 1G \
    -display none -nic none >/dev/null 2>&1
dtc -q -I dtb -O dts "$work/virt.dtb" > "$work/virt.dts"

# Ask QEMU for a picture of the screen.
cat > "$work/screenshot.py" <<'PY'
import socket, sys, time
with socket.socket(socket.AF_UNIX) as monitor:
    monitor.settimeout(20)
    monitor.connect(sys.argv[1])
    def answer():
        text = b""
        while not text.endswith(b"(qemu) "):
            text += monitor.recv(4096)
        return text
    answer()
    monitor.sendall(b"screendump " + sys.argv[2].encode() + b"\n")
    answer()
PY

# boot <name> <screen device or "none"> <flags; "-" before them for a machine
#      that is no Orin> <serial text to take the screenshot after, or "none">
#      [serial text to end the boot after, default the third heartbeat]
#      [display memory for the device tree: address, width, height, bytes per
#      line] [temperatures] [fan speeds]
# A second screenshot, <name>-later, is taken at the end if there is one.
# SMP=<cores of the machine> STAGE=<line for \gpu\stages.txt> IMAGE=<disk>
# before the call give another machine, a stage file and another kernel.
boot() {
    local name=$1 device=$2 flags=$3 shoot=$4 until=${5:-heartbeat 3 }
    local memory=${6:-} temperatures=${7:-40250} speeds=${8:-5000} orin=', "nvidia,tegra234"'
    [ "$flags" = "${flags#-}" ] || { orin=''; flags=${flags#-}; }
    local d=$work/$name log=$logs/$name.log smp=${SMP:-1} tree=$work/virt.dts
    mkdir -p "$d"
    if [ "$smp" != 1 ]; then
        tree=$d/virt.dts
        qemu-system-aarch64 -M "$machine,dumpdtb=$d/virt.dtb" -cpu cortex-a72 -smp "$smp" -m 1G \
            -display none -nic none >/dev/null 2>&1
        dtc -q -I dtb -O dts "$d/virt.dtb" > "$tree"
    fi
    sed 's/compatible = "linux,dummy-virt";/compatible = "linux,dummy-virt"'"$orin"';/
         $d' "$tree" > "$d/test.dts"
    printf 'smallaios-test { flags = "%s"; temperatures = "%s"; speeds = "%s"; };\n' \
        "${flags//,/\", \"}" "${temperatures//,/\", \"}" "${speeds//,/\", \"}" >> "$d/test.dts"
    if [ -n "$memory" ]; then
        # shellcheck disable=SC2086 # four numbers
        printf 'framebuffer { compatible = "simple-framebuffer"; status = "okay";
                reg = <0 %s 0 0x800000>; width = <%s>; height = <%s>; stride = <%s>;
                format = "x8r8g8b8"; };\n' $memory >> "$d/test.dts"
    fi
    echo '};' >> "$d/test.dts"
    dtc -q -I dts -O dtb "$d/test.dts" > "$d/test.dtb"
    cp /usr/share/AAVMF/AAVMF_VARS.fd "$d/vars"
    cp "${IMAGE:-$img}" "$d/img"
    case $flags in *llm-tiny*) mcopy -s -i "$d/img" "$model" ::/model ;; esac
    if [ -n "${STAGE:-}" ]; then
        printf '%s\r\n' "$STAGE" > "$d/stages.txt"
        mmd -i "$d/img" ::/gpu
        mcopy -i "$d/img" "$d/stages.txt" ::/gpu/stages.txt
    fi
    : > "$log"
    rm -f "$logs/$name.ppm" "$logs/$name-later.ppm"
    local screen=()
    [ "$device" = none ] || screen=(-device "$device")
    # More cores on one host thread: an idle core spins in QEMU.
    [ "$smp" = 1 ] || screen+=(-smp "$smp" -accel tcg,thread=single)
    timeout 60 qemu-system-aarch64 -M "$machine" -cpu cortex-a72 -m 1G \
        -display none -nic none -vga none -monitor "unix:$d/monitor,server,nowait" \
        -dtb "$d/test.dtb" "${screen[@]}" \
        -drive if=pflash,format=raw,readonly=on,file=/usr/share/AAVMF/AAVMF_CODE.fd \
        -drive if=pflash,format=raw,file="$d/vars" \
        -drive if=none,format=raw,file="$d/img",id=hd0 \
        -device virtio-blk-pci,drive=hd0 -serial "file:$log" >"$d/err" 2>&1 &
    local qemu=$!
    while kill -0 "$qemu" 2>/dev/null; do
        sleep 0.2
        if [ "$shoot" != none ] && grep -aqF -- "$shoot" "$log"; then
            python3 "$work/screenshot.py" "$d/monitor" "$logs/$name.ppm" >>"$d/err" 2>&1
            shoot=none
        fi
        if grep -aqF -- "$until" "$log" && kill -0 "$qemu" 2>/dev/null; then
            if [ "$until" != 'heartbeat 3 ' ]; then
                sleep 0.5
                python3 "$work/screenshot.py" "$d/monitor" "$logs/$name-later.ppm" >>"$d/err" 2>&1
            fi
            kill "$qemu" 2>/dev/null
        fi
    done
    wait "$qemu" 2>/dev/null
    cat "$d/err" >> "$log"
    sed -i 's/\r$//' "$log"
}

# With `llm`, the picture has room for a prompt and its answer.
# Without a model it says so there, once it has a live panel.
silent=() talk=()
if [ -n "$model" ]; then
    : > "$work/nothing-said"
    silent=(--talk "$work/nothing-said")
    echo 'kNo model, no answer. The serial port says why' > "$work/no-model"
    talk=(--talk "$work/no-model")
fi

failed=0
fail() { echo "FAIL $1: $2"; failed=1; }

# check <name> <serial pattern>   Every boot must get to the heartbeat with
# exactly one result about the screen, and announce both steps before.
check() {
    local log=$logs/$1.log order
    order=$(sed '/Calling Exit/q' "$log" |
        grep -aoE 'Clearing the screen|Hello, world|Drawing the picture|^\[scrn\]|Calling Exit' | tr '\n' ,)
    [ "$order" = 'Clearing the screen,Hello, world,Drawing the picture,[scrn],Calling Exit,' ] ||
        fail "$1" "steps out of order: $order"
    grep -aqE 'heartbeat 3 ' "$log" || fail "$1" "did not reach the third heartbeat"
    [ "$(sed '/Calling Exit/q' "$log" | grep -ac '^\[scrn\]')" = 1 ] || fail "$1" "not one [scrn] line"
    grep -aqE -- "$2" "$log" || fail "$1" "no '$2': $(grep -a '^\[scrn\]' "$log")"
}

# shows <name> [size]   The screenshot is exactly the expected picture.
shows() {
    local name=$1 log=$logs/$1.log size version
    size=$(sed -nE 's/^\[scrn\] SmallAIOS picture shown: ([0-9]+)x([0-9]+) .*/\1 \2/p' "$log")
    version=$(sed -nE 's/^  SmallAIOS ([0-9][^ ]*)$/\1/p' "$log")
    [ -z "${2:-}" ] || [ "$size" = "$2" ] || fail "$name" "screen is '$size', not '$2'"
    # shellcheck disable=SC2086 # two numbers
    "$picture" "${silent[@]}" $size "Console continues on serial, 115200 8N1" Version "$version" \
        Machine linux,dummy-virt Status starting '' '' '' '' '' '' > "$logs/$name-expected.ppm" ||
        { fail "$name" "no expected picture"; return; }
    if cmp -s "$logs/$name.ppm" "$logs/$name-expected.ppm"; then
        echo "PASS $name: the screen shows exactly the picture ($size)"
    else
        fail "$name" "the screen differs: compare $name.ppm and $name-expected.ppm in $logs"
    fi
}

# panel <name> <screenshot> <status, or "-" for what serial says> <second>
#       The screenshot is the picture with a panel that says the same as the
# heartbeat of that second. Taking it takes time, so for a running kernel the
# next second is as good.
panel() {
    local name=$1 shot=$2 status=$3 only=$4 log=$logs/$1.log size version
    size=$(sed -nE 's/^\[scrn\] SmallAIOS picture shown: ([0-9]+)x([0-9]+) .*/\1 \2/p' "$log")
    version=$(sed -nE 's/^  SmallAIOS ([0-9][^ ]*)$/\1/p' "$log")
    local beat line temperature fan state
    while read -r line; do
        beat=$(sed -E 's/.*heartbeat ([0-9]+) .*/\1/' <<<"$line")
        temperature="not monitored" fan="not monitored" state=running
        case $line in
            *temp_c=unknown*) temperature=unknown ;;
            *temp_c=*) temperature="$(sed -E 's/.*temp_c=([^ ]+).*/\1/' <<<"$line") C" ;;
        esac
        case $line in
            *rotation=turning*rpm=*) fan="full, $(sed -E 's/.*rpm=([0-9]+).*/\1/' <<<"$line") rpm" ;;
            *rotation=turning*) fan=full ;;
            *rotation=not-checked*) fan="full, unchecked" ;;
            *rotation=stopped*) fan="NOT TURNING" ;;
        esac
        case $line in *work=accepted*) ;; *work=*) state="no work accepted" ;; esac
        if [ "$status" = STOPPED ]; then
            state=STOPPED
            [ "$temperature" = "not monitored" ] || temperature=unknown
            case $fan in full*) fan="full, unchecked" ;; esac
        fi
        # shellcheck disable=SC2086 # two numbers
        "$picture" "${talk[@]}" $size "Console continues on serial, 115200 8N1" Version "$version" \
            Machine linux,dummy-virt Status "$state" Uptime "0:00:$(printf %02d "$beat")" \
            Temperature "$temperature" Fan "$fan" > "$work/$name.ppm"
        if cmp -s "$logs/$shot.ppm" "$work/$name.ppm"; then
            echo "PASS $shot: $state, 0:00:$(printf %02d "$beat"), $temperature, fan $fan"
            return
        fi
    done < <(grep -aE "^\[tick\] heartbeat ($only) " "$log")
    cp "$work/$name.ppm" "$logs/$shot-expected.ppm" 2>/dev/null
    fail "$name" "$shot.ppm does not show the state of heartbeat $only"
}

# refused <name> <reason>   No write was made, and the picture is as before.
refused() {
    grep -aqE -- "^\[scrn\] No live panel: $2.*Nothing was written" "$logs/$1.log" ||
        fail "$1" "no refusal '$2': $(grep -a '^\[scrn\] No live' "$logs/$1.log")"
    ! grep -aq 'First write to display' "$logs/$1.log" || fail "$1" "it was written to"
}

# in_order <name> <pattern>...   These appear on serial, in this order.
in_order() {
    local name=$1 from=1 line p
    shift
    for p in "$@"; do
        line=$(tail -n "+$from" "$logs/$name.log" | grep -anE -m1 -- "$p" | cut -d: -f1)
        [ -n "$line" ] || { fail "$name" "no '$p' after line $from"; return; }
        from=$((from + line))
    done
}

# ramfb is plain memory and keeps its picture after UEFI. virtio-gpu is like
# the Orin: its service copies blocks and gives no memory address. It goes
# dark when UEFI ends, so there the kernel waits for the screenshot.
boot ramfb ramfb                               none        'heartbeat 2 ' &
boot gpu   virtio-gpu-pci,xres=1280,yres=1024  screen-hold 'SmallAIOS picture shown' &
boot wide  virtio-gpu-pci,xres=1920,yres=1080  screen-hold 'SmallAIOS picture shown' &
wait
boot none  none                                none        none &
boot fails ramfb                               screen-fails 'heartbeat 2 ' &
boot slow  ramfb                               screen-slow none &
wait

check ramfb 'picture shown: [0-9]+x[0-9]+ in [0-9]+ ms' && shows ramfb
check gpu 'picture shown: 1280x1024 ' && shows gpu "1280 1024"
check wide 'picture shown: 1920x1080 ' && shows wide "1920 1080"
check none 'No picture: the firmware offers no graphics .*boot goes on'
check fails 'No picture: a graphics call failed, status=0x8000000000000007; boot goes on'
# This one is stopped after the note at the bottom, which it must still show.
bottom=$((800 * 3 * 50))
if [ -s "$logs/fails.ppm" ] && ! cmp -s "$logs/fails.ppm" "$logs/ramfb-expected.ppm" &&
    cmp -s <(tail -c $bottom "$logs/fails.ppm") <(tail -c $bottom "$logs/ramfb-expected.ppm"); then
    echo "PASS fails: the note about the serial console is on the unfinished screen"
else
    fail fails "the unfinished screen has no note about the serial console, or is not unfinished"
fi
check slow 'No picture: drawing took too long; boot goes on'

refused ramfb 'no enabled framebuffer in the device tree'

# The live panel. The first boot said where ramfb's memory is; it is the same
# in each boot, and if not, the kernel notices.
memory=$(sed -nE 's/^\[scrn\] Graphics service: ([0-9]+)x([0-9]+), pixels per line ([0-9]+), format 1, address (0x[0-9A-F]+)$/\4 \1 \2 \3/p' "$logs/ramfb.log")
[ -n "$memory" ] || { echo "FAIL: no display memory in ramfb.log"; exit 1; }
read -r address width height line <<<"$memory"
good="$address $width $height $((line * 4))"
boot live   ramfb screen-uncached 'heartbeat 3 ' 'heartbeat 6 ' "$good" &
boot unread ramfb screen-uncached 'heartbeat 2 ' 'heartbeat 6 ' "$good" 40250,40250,40250,refuse &
boot nofan  ramfb -screen-uncached 'heartbeat 2 ' 'heartbeat 4 ' "$good" &
boot stop   ramfb screen-uncached,brk@panel 'heartbeat 2 ' 'Panel to STOPPED' "$good" &
wait
# A fan that stands still, then a crash; and a chip that is too hot on a board
# that cannot be switched off.
boot still  ramfb screen-uncached,brk@panel-late none 'Panel to STOPPED' "$good" 40250 5000,0 &
boot hot    ramfb screen-uncached,off-returns none 'Panel to STOPPED' "$good" 40250,40250,40250,40250,101000 &
boot stuck  ramfb screen-uncached,screen-bad-write none 'Panel left as it is' "$good" &
boot cached ramfb none 'heartbeat 2 ' '' "$good" &
boot page   ramfb screen-uncached,screen-one-page 'heartbeat 2 ' '' "$good" &
boot wrong  ramfb screen-uncached 'heartbeat 2 ' '' "$address $width $height $((line * 4 + 4))" &
wait

for name in live unread nofan stop stuck; do
    in_order $name 'Exception vectors at' '\[scrn\] Graphics service' '\[scrn\] Device tree' \
        '>> \[scrn\] First write' '\[scrn\] Live panel on' 'heartbeat 1 '
done
panel live live - '3|4'
panel live live-later - '6|7'
! cmp -s "$logs/live.ppm" "$logs/live-later.ppm" || fail live "the uptime does not change"
panel unread unread-later - '6|7'
[ "$(grep -acE 'heartbeat [67] .*temp_c=[0-9]' "$logs/unread.log")" = 0 ] || fail unread "the reading did not fail"
panel nofan nofan-later - '4|5'
panel stop stop-later STOPPED 4
in_order stop 'heartbeat 4 ' 'FATAL .*brk' 'fan register' 'Switch off by hand' 'Panel to STOPPED'
panel still still-later STOPPED 10
grep -aqE 'heartbeat 10 .*rotation=stopped' "$logs/still.log" || fail still "the fan did not fail"
last=$(sed -nE 's/^\[tick\] heartbeat ([0-9]+) .*/\1/p' "$logs/hot.log" | tail -1)
panel hot hot-later STOPPED "$last"
in_order hot 'CRITICAL: too-hot' 'fan register' 'PSCI SYSTEM_OFF' 'FAILED: the firmware returned' 'Panel to STOPPED'
panel stuck stuck-later - 3
in_order stuck 'heartbeat 4 ' 'FATAL .*data-abort' 'fan register' 'Switch off by hand' 'Panel left as it is'
refused cached 'a page is mapped as cached memory' && shows cached
refused page 'a page is not mapped for writing' && shows page
refused wrong 'device tree and graphics service disagree about the line length' && shows wrong

boots=16
if [ -n "$model" ]; then
    boots=19
    boot answer ramfb screen-uncached,llm-tiny,llm-slow none 'Highest temperature' "$good" &
    boot refuse ramfb screen-uncached,llm-tiny none 'heartbeat 4 ' "$good" 90000 &
    # The same with a prompt that cannot be used.
    whole=$model
    cp -rL "$model" "$work/bad-prompt" && : > "$work/bad-prompt/prompt.txt"
    model=$work/bad-prompt
    boot badprompt ramfb screen-uncached,llm-tiny none 'heartbeat 4 ' "$good" 90000 &
    wait
    model=$whole
    in_order answer 'Live panel on' '^\[llm\]  Prompt: ' 'heartbeat 3 ' '^\[llm\] [|>] ' 'heartbeat 5 '
    # What serial says, the screen must show: prompt, answer and speed.
    answer=$(sed -n '/End of answer/,$p' "$logs/answer.log" | sed -n 's/^\[llm\] | //p' | head -1)
    rate=$(sed -nE 's/.* steps in .* ms, ([0-9.]+) tokens.*/\1/p' "$logs/answer.log")
    ms=$(sed -nE 's/^\[llm\]  Prompt: [0-9]+ tokens in ([0-9]+) ms.*/\1/p' "$logs/answer.log")
    [ -n "$answer" ] && [ -n "$rate" ] && [ -n "$ms" ] || fail answer "no complete answer on serial"
    printf 'k> hi there\nm%s\nk%s tokens/s, on 1 core. The prompt took %d.%d s\n' "$answer" "$rate" \
        $((ms / 1000)) $((ms % 1000 / 100)) > "$work/said"
    talk=(--talk "$work/said")
    beat=$(sed -nE '/Highest temperature/q; s/^\[tick\] heartbeat ([0-9]+) .*/\1/p' "$logs/answer.log" | tail -1)
    panel answer answer-later - "$beat|$((beat + 1))"
    printf 'k\nkNo answer: refused, too-hot\n' > "$work/said"
    panel refuse refuse-later - '4|5'
    printf 'kprompt.txt: empty; the usual question is asked\nk\nkNo answer: refused, too-hot\n' > "$work/said"
    panel badprompt badprompt-later - '4|5'
fi

# The answer once more on two cores: the panel says on how many it was worked
# out, and how fast that was on one.
if [ -n "$model" ] && [ -n "$cores_efi" ]; then
    boots=$((boots + 1))
    cp "$img" "$work/cores.img"
    mdel -i "$work/cores.img" ::/EFI/BOOT/BOOTAA64.EFI
    mcopy -i "$work/cores.img" "$cores_efi" ::/EFI/BOOT/BOOTAA64.EFI || exit 1
    SMP=2 STAGE='cores 2' IMAGE=$work/cores.img \
        boot cores ramfb screen-uncached,llm-tiny,llm-slow,smp-all none 'Highest temperature' "$good"
    in_order cores 'Live panel on' '^\[llm\]  Prompt: ' '^\[smp\]  Core 1 \(0x1\) runs' '^\[smp\]  2 cores compute: 0, 1\.' \
        '^\[llm\]  Answer: .* tokens/s, on 2 cores$' '^\[smp\]  Rows of shared products by core: 0: [1-9][0-9]*, 1: [1-9][0-9]*$' \
        'bits of the answer on 1 core' 'Highest temperature'
    answer=$(sed -n '/End of answer/,$p' "$logs/cores.log" | sed -n 's/^\[llm\] | //p' | head -1)
    rate=$(sed -nE 's/.* steps in .* ms, ([0-9.]+) tokens\/s, on 1 core$/\1/p' "$logs/cores.log")
    ms=$(sed -nE 's/^\[llm\]  Prompt: [0-9]+ tokens in ([0-9]+) ms.*/\1/p' "$logs/cores.log")
    rate2=$(sed -nE 's/.* steps in .* ms, ([0-9.]+) tokens\/s, on 2 cores$/\1/p' "$logs/cores.log")
    ms2=$(sed -nE 's/^\[llm\]  Prompt on 2 cores: [0-9]+ tokens in ([0-9]+) ms.*/\1/p' "$logs/cores.log")
    [ -n "$answer" ] && [ -n "$rate" ] && [ -n "$ms" ] && [ -n "$rate2" ] && [ -n "$ms2" ] ||
        fail cores "no complete answer on one core and on two on serial"
    printf 'k> hi there\nm%s\nk%s tokens/s, on 1 core. The prompt took %d.%d s\nk%s tokens/s, on 2 cores (1 core: %s). The prompt took %d.%d s\n' \
        "$answer" "$rate" $((ms / 1000)) $((ms % 1000 / 100)) "$rate2" "$rate" $((ms2 / 1000)) $((ms2 % 1000 / 100)) > "$work/said"
    talk=(--talk "$work/said")
    beat=$(sed -nE '/Highest temperature/q; s/^\[tick\] heartbeat ([0-9]+) .*/\1/p' "$logs/cores.log" | tail -1)
    panel cores cores-later - "$beat|$((beat + 1))"
fi

[ $failed = 0 ] || exit 1
echo "PASS: boot screen, $boots boots"
