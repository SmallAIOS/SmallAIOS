#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# test-orin-pcie-probe.sh — boot the PCIe probe in QEMU against QEMU's own
# host bridge, and compare what it prints with what QEMU's monitor says
# (OpenSpec orin-ethernet-rtl8168-v1, tasks 2.4 to 2.7).
#
# Usage: test-orin-pcie-probe.sh <probe.efi> [log directory [<keep.efi> <watch.efi>
#                                 [<net.efi> <reply.efi>]]]
#
# The images are smallaios-uefi-virt-test.efi, built with `--features
# pcie-probe-test`. The other two have `pcie-keep` and `memory-watch` as well:
# the ACPI entry that keeps the port on, and the comparison without it (tasks
# 2.10 and 2.11). QEMU's UEFI has no code that looks for that entry, so this
# shows that it is there and what the kernel says, not that a port stays on.
# The last two have `orin-net` and `orin-net-reply`: the network driver (task
# 5.1). QEMU has no such chip, only an older relative, so what shows here is
# everything up to the driver's refusal: that the chip may not use memory, and
# that the kernel goes on. The driver itself is tested against its model, on a
# PC. With `-` in place of an image that one is left out. What goes wrong is
# chosen by flags in the device tree; arch/aarch64/src/pcie_test.rs lists
# them. Needs qemu-system-aarch64, the AAVMF firmware, mtools, dtc and
# python3. One boot at a time.

set -uo pipefail

[ $# -ge 1 ] || { sed -n '/^# Usage/,/^$/p' "$0"; exit 2; }
efi=$1
logs=${2:-pcie-probe-logs}
keep=${3:-}
watch=${4:-}
net=${5:-}
reply=${6:-}
[ "$keep" != - ] || keep=
[ -z "$net" ] || [ -n "$reply" ] || { echo "the image that replies is missing" >&2; exit 2; }
[ -z "$keep" ] || [ -n "$watch" ] || { echo "the comparison image is missing" >&2; exit 2; }
mkdir -p "$logs"
here=$(dirname "$0")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
. "$here/aavmf-boot.sh"
aavmf_retries=$work/firmware-retries

# use <image> [network file]   The boots after this start it.
use() {
    img=$work/$(basename "$1").img
    dd if=/dev/zero of="$img" bs=1M count=64 status=none
    mformat -F -v SMALLAIOS -i "$img" ::
    mmd -i "$img" ::/EFI ::/EFI/BOOT
    mcopy -i "$img" "$1" ::/EFI/BOOT/BOOTAA64.EFI
    [ $# -lt 2 ] || mcopy -i "$img" "$2" ::/smallaios-net.txt
}

el2="virt,gic-version=3,acpi=off,virtualization=on"
el1="virt,gic-version=3,acpi=off"

# boot <name> <machine> <device behind the port, or -> <flags, or "-" for a
#      machine that is no Orin> <pattern that ends the run>
boot_once() {
    local name=$1 machine=$2 device=$3 flags=$4 until=$5
    local d=$work/$name log=$logs/$name.log
    local devices=()
    mkdir -p "$d"
    [ "$device" = - ] || devices=(-device "$device,bus=rp0,id=nic0")
    qemu-system-aarch64 -M "$machine,dumpdtb=$d/virt.dtb" -cpu cortex-a72 -m 1G \
        -display none -nic none >/dev/null 2>&1
    dtc -q -I dtb -O dts "$d/virt.dtb" > "$d/virt.dts"
    if [ "$flags" != - ]; then
        # The pins' node doubles as the port's, with the properties that the
        # probe compares.
        python3 - "$d/virt.dts" "$flags" <<'PY' || return 1
import re, sys
path, flags = sys.argv[1:]
text = open(path).read()
text, n = re.subn(r'compatible = "linux,dummy-virt";',
    'compatible = "linux,dummy-virt", "nvidia,tegra234";', text, count=1)
domain = "9" if "pcie-tree" in flags.split(",") else "0"
node = re.search(r'\tpl061@9030000 \{.*?\n\t\};', text, re.S).group(0)
new = re.sub(r'\n\t\t(reg|clocks|clock-names) = [^\n]*', '', node)
new = new.replace('{', '''{
\t\treg = <0 0x9030000 0 0x1000 0 0 0 0 0 0 0 0 0 0 0 0 0x40 0x10000000 0 0x10000000>;
\t\tlinux,pci-domain = <%s>;
\t\tclocks = <0x8000 172>;
\t\tpower-domains = <0x8000 13>;
\t\tranges = <0x43000000 0x80 0 0x80 0 1 0 0x02000000 0 0x10000000 0 0x10000000 0 0x2eff0000>;''' % domain, 1)
text = text.replace(node, new)
text = text.rstrip().removesuffix("};") + '''
\tsmallaios-test { flags = "%s"; temperatures = "40250"; speeds = "5000"; };
};
''' % flags.replace(",", '", "')
assert n == 1
open(path, "w").write(text)
PY
    fi
    dtc -q -I dts -O dtb "$d/virt.dts" > "$d/test.dtb" || return 1
    cp /usr/share/AAVMF/AAVMF_VARS.fd "$d/vars"
    cp "$img" "$d/img"
    : > "$log"
    rm -f "$d/monitor"
    timeout 150 qemu-system-aarch64 -M "$machine" -cpu cortex-a72 -m 1G \
        -display none -nic none -monitor "unix:$d/monitor,server,nowait" -dtb "$d/test.dtb" \
        -drive if=pflash,format=raw,readonly=on,file=/usr/share/AAVMF/AAVMF_CODE.fd \
        -drive if=pflash,format=raw,file="$d/vars" \
        -drive if=none,format=raw,file="$d/img",id=hd0 \
        -device pcie-root-port,id=rp0,bus=pcie.0,addr=1,chassis=1 "${devices[@]}" \
        -device virtio-blk-pci,drive=hd0,bus=pcie.0,addr=2 \
        -serial "file:$log" >"$d/err" 2>&1 &
    local qemu=$! stopped=
    while kill -0 "$qemu" 2>/dev/null; do
        sleep 0.2
        if grep -aqE -- "$until" "$log"; then
            sleep 1
            [ "$flags" = - ] || [ "$device" = - ] || python3 "$here/compare-pcie-probe.py" \
                ask "$d/monitor" "$logs/$name.monitor" || true
            kill "$qemu" 2>/dev/null && stopped=1
            break
        fi
    done
    wait "$qemu" 2>/dev/null && [ -z "$stopped" ] && echo '[host] switched itself off' >> "$log"
    cat "$d/err" >> "$log"
    sed -i 's/\r$//' "$log"
}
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
same() {
    python3 "$here/compare-pcie-probe.py" compare "$logs/$1.monitor" "$logs/$1.log" \
        || fail "$1" "differs from QEMU's monitor"
}

ends='done. The kernel goes on.*'
e1000e=e1000e,mac=52:54:00:12:34:56
rtl8139=rtl8139,mac=52:54:00:12:34:56
virtio=virtio-net-pci,mac=52:54:00:12:34:56
alive='heartbeat [0-9]+ .*unexpected=0 .*fan=full.* work=accepted$'
marked='good address: its value, bad address: no answer, and goes on'
port_read='>> .pcie. reading'
intact='memory pattern: intact'
off='RESULT: the port is OFF'
unknown='RESULT: UNKNOWN'
answers='RESULT: the port answers after leaving UEFI, but NOT configured: not the chip this kernel knows'
configured='RESULT: the port answers after leaving UEFI, and the chip is configured'
mac='!(52:?54:?00|56:?34:?12|12:?34:?56|123456|12005452|5634)'


if [ "$efi" != - ]; then
use "$efi"
boot not-an-orin "$el2" "$e1000e" - 'heartbeat 3 '
boot no-device "$el2" - none "$ends"
boot network "$el2" "$virtio" none "$ends"
# The monitor shows regions only while memory access is on.
boot listed "$el2" "$e1000e" pcie-memory "$ends"
boot chip-asleep "$el2" "$rtl8139" none "$ends"
boot chip "$el2" "$rtl8139" pcie-memory "$ends"
boot control-down "$el2" "$rtl8139" pcie-control-down "$ends"
boot chip-el1 "$el1" "$rtl8139" pcie-memory "$ends"
boot other-tree "$el2" "$e1000e" pcie-tree "$ends"
for flag in clock-off power-off refuses silent dead dead-early abort abort-late spoil \
    unmapped not-device ecam-off link-down; do
    boot "$flag" "$el2" "$e1000e" "pcie-$flag" "$ends"
done
boot unmarked "$el2" "$e1000e" pcie-unmarked 'halted|off in 1 s|Switch off by hand'

expect not-an-orin 'not a Tegra234, nothing read' 'registers read so far: 0, written: 0' \
    'After leaving UEFI' 'not a Tegra234, nothing read' 'registers read so far: 0, written: 0' \
    'heartbeat 3 ' "!$port_read" '!ask the power controller' '!STOP' '!FATAL'
expect no-device 'in ours the port: yes, a device behind it: none' 'no register is read' \
    'registers read so far: 0,' 'After' "$unknown.* no register is read" \
    "$intact" 'registers read so far: 0,' "!$port_read"
expect network 'ACPI table installed: no' 'started the ports of segments: 0' \
    '>> .pcie. UEFI reads .* 0:1:0.0' 'UEFI lists 0:1:0.0 IDs 1AF4:1041' \
    'a device behind it: yes' "network services: 1, on this device: 1" 'not the chip this kernel knows' \
    "$answers" "$intact" "$mac"
expect listed "at EL2, $marked" 'no abort is pending' 'reading the port' 'port: link .*, active' 'reading the chip' \
    'NOT READ: not the chip' 'SMMU: control 0x400, on, unknown streams are BLOCKED' 'After leaving UEFI' \
    '>> .pcie. ask .*domain 13.* -> 0x1$' '>> .pcie. ask .*clock 172.* -> 0x1$' "at EL1, $marked" \
    "reading the port's control block" 'link status 0x1 .up' "reading the port's conf" "reading the chip's conf" \
    "$answers" 'waiting 10 s' "$alive" "$intact" "$mac" '!STOP' '!FATAL'
expect chip-asleep 'NOT READ: memory access is off in the chip' 'After' 'NOT READ: memory access is off' \
    'RESULT: .*but NOT configured: memory access is off in the chip'
for name in chip chip-el1; do
    expect $name 'it is the one' "reading the chip's registers" 'transmit configuration' 'receiver off transmitter off' \
        'PHY status' 'MAC address set' 'After' "reading the chip's registers" 'receiver off transmitter off' \
        "$configured" "$intact" "$mac" '!STOP'
done
expect chip-el1 "at EL1, $marked" 'After' "at EL1, $marked"
expect other-tree 'segment is 0x9, expected 0x0' 'the device tree differs: no register' 'registers read so far: 0,' \
    'After' "$unknown.* no register is read" 'registers read so far: 0,' "!$port_read"
expect clock-off 'After' "$off.* its clock is off" "$intact" "!reading the port's control"
expect power-off 'After' "$off.* its power domain is off" "$intact" "!reading the port's control"
expect refuses 'After' 'NO ANSWER: refused' "$unknown, the power controller" "!$off" "!reading the port's control"
expect silent 'After' 'NO ANSWER: timeout' "$unknown, the power controller" 'heartbeat' "!$off" "!reading the port's control"
expect dead 'After' "reading the port's control block" 'STOP: no answer, the read faulted @ 0xB000000 syndrome 0x96' \
    'NOT usable' "$alive" "$intact" 'done' '!FATAL'
expect dead-early "reading the port's conf" 'STOP: no answer, the read faulted' 'registers read so far: 1,' 'After' \
    "$unknown.* no register is read" "$intact" 'registers read so far: 1,' '!reading the SMMU' '!FATAL'
expect abort 'After' 'NOTE: an abort was pending before the first read' "$answers" "$intact" '!FATAL'
expect abort-late 'After' "reading the port's control block" 'STOP: no answer, an abort was pending after' 'NOT usable' "$intact" '!FATAL'
# A mapping that is missing is our fault, not the port's.
expect unmapped 'After' "control block @ 0x9030000: not mapped" 'STOP: not mapped' "$unknown, this kernel" "$intact" \
    '!reading the port.s control' '!NOT usable' '!FATAL'
expect not-device 'After' "reading the port's control block" 'STOP: not device memory' "$unknown, this kernel" "$intact" \
    '!NOT usable' '!FATAL'
expect ecam-off 'After' 'place of configuration space' 'STOP: the port no longer offers' 'NOT usable' "$intact" '!FATAL'
expect control-down 'reading the SMMU' 'After' 'link status 0x0 .DOWN' 'NOT READ: memory access is off' \
    'RESULT: .*but NOT configured: the control block says that the link is down'
# The SMMU is another block, so it is still read.
expect link-down 'port: link .*NOT ACTIVE' 'STOP: the port says its link is not active' 'SMMU: control 0x400' 'After' \
    'link status 0x1' 'port: link .*NOT ACTIVE' 'STOP: the port says its link' 'NOT usable' "$intact" \
    "!reading the chip" '!FATAL'
expect spoil "$answers" 'memory pattern: DAMAGED, words: 1 first'
expect unmarked 'an ordinary read where nothing is' 'exc. FATAL' '!TEST FAILED' '!memory pattern: intact'
sed -n '/After leaving UEFI/,$p' "$logs/ecam-off.log" | grep -aqE "reading the (port's conf|chip)" \
    && fail ecam-off "configuration space was read although it is not there"
# The load that hangs must be the one after the last line of the console.
for name in chip chip-el1; do
    for what in 'port, capabilities' 'port, link' 'port, extended' 'chip, capabilities' 'chip, link' 'chip, power' \
        'chip, extended' 'chip, command' 'chip, PHY' 'chip, whether'; do
        grep -aq ">> .pcie. next: $what" "$logs/$name.log" || fail "$name" "no line before reading $what"
    done
done
# With the port off, not one register is read after leaving UEFI.
for name in clock-off power-off refuses silent unmapped not-device; do
    [ "$(grep -a 'registers read so far' "$logs/$name.log" | sort | uniq -c | awk '{print $1}')" = 2 ] \
        || fail "$name" "a register was read after leaving UEFI"
done
for name in network listed chip chip-el1; do same $name; done
# Neither the entry nor the watch is in this image.
for log in "$logs"/{network,listed,chip}.log; do
    ! grep -aqE '.(keep|watch). ' "$log" || fail "$(basename "$log" .log)" "the plain probe says [keep] or [watch]"
done
fi

if [ -n "$keep" ]; then
last='.watch. done.*'
use "$keep"
boot keep "$el2" "$rtl8139" pcie-memory,watch-soon "$last"
boot keep-el1 "$el1" "$rtl8139" pcie-memory,watch-soon "$last"
boot keep-running "$el2" "$rtl8139" pcie-memory,pcie-running,watch-soon "$last"
boot keep-spoil "$el2" "$virtio" watch-spoil,watch-soon "$last"
boot keep-there "$el2" "$rtl8139" pcie-memory,keep-there "$ends"
boot keep-refused "$el2" "$rtl8139" pcie-memory,keep-refused "$ends"
boot keep-twice "$el2" "$rtl8139" pcie-memory,exit-twice "$ends"
boot keep-off "$el2" "$rtl8139" pcie-power-off "$ends"
boot keep-abort "$el2" "$rtl8139" pcie-memory,pcie-abort "$ends"
boot keep-abort-late "$el2" "$rtl8139" pcie-memory,pcie-abort-late "$ends"
boot keep-not-an-orin "$el2" "$e1000e" - 'heartbeat 3 '
use "$watch"
boot watch "$el2" "$rtl8139" pcie-memory,watch-soon "$last"

installed='.keep. INSTALLED, ACPI entry @ 0x[0-9A-F]+'
with='RAN WITH THE ACPI ENTRY: it was there at the handover, and it is valid'
without='THIS BOOT RAN WITHOUT OUR ACPI ENTRY'
entries="ACPI entries in UEFI's table after leaving it"
for name in keep keep-el1; do
    expect $name 'ACPI table installed: no' 'registers read so far' '>> .keep. installing' "$installed" \
        'Calling ExitBootServices' '>> .watch. UEFI is gone' '>> .watch. taking sums' \
        "sums over UEFI's old memory, pages: [1-9][0-9]+, .* no room for: 0$" \
        'After leaving UEFI' "$entries: 1$" "$with" 'page tables [1-9].* the stack [1-9]' \
        '>> .watch. comparing' 'since leaving UEFI: intact' "$configured" "$intact" 'receiver off, transmitter off' \
        'while the probe ran: intact' 'written: 0' 'done. The kernel' 'heartbeat' 'until now: intact' \
        "$last" "$mac" '!STOP' '!FATAL' '!CHANGED' '!watch. NOTE' "!$without" '!COMPARISON BUILD'
    grep -aE '.tick. heartbeat' "$logs/$name.log" | grep -avqE "$alive" && fail $name "a heartbeat that is not as usual"
done
# The comparison says the same, except for the entry.
expect watch 'COMPARISON BUILD' 'Calling ExitBootServices' '>> .watch. UEFI is gone' '>> .watch. taking sums' "sums over" "$entries: 0$" 'since leaving UEFI: intact' \
    "$configured" "$intact" 'while the probe ran: intact' 'until now: intact' "$last" '!.keep. ' '!STOP' '!FATAL' '!watch. NOTE'
expect keep-running "$with" "$configured" 'receiver STILL ON, transmitter STILL ON' "$last" '!FATAL'
expect keep-spoil 'network services: 1, on this device: 1' "network layer stops when UEFI ends: 0" 'since leaving UEFI: intact' \
    "TEST: writing to UEFI's old memory @ 0x" 'CHANGED @ 0x[0-9A-F]+ pages 1 type 4$' \
    'while the probe ran: CHANGED, pages: 1, places: 1$' 'until now: intact' "$last" '!FATAL'
expect keep-there 'somebody else' 'NOT INSTALLED: there is an ACPI entry already' 'Calling' "$entries: 1$" "$without" \
    "$configured" "$intact" '!.keep. INSTALLED' '!FATAL'
expect keep-refused 'NOT INSTALLED: installing the entry failed, status 0x8000000000000002' 'Calling' "$entries: 0$" \
    "$without" "$configured" "$intact" '!.keep. INSTALLED' '!FATAL'
expect keep-twice "$installed" 'Calling' 'TEST: a wrong key' 'boot services exited' "$entries: 1$" "$with" \
    "$configured" "$intact" '!FATAL'
[ "$(grep -ac 'keep. INSTALLED' "$logs/keep-twice.log")" = 1 ] || fail keep-twice "the entry was not installed exactly once"
expect keep-off "$with" "$off" "$intact" 'chip after leaving UEFI: not read' 'while the probe ran: intact' \
    "!reading the port's control"
# An abort is printed, and no page is called changed for it.
expect keep-abort 'After leaving UEFI' 'watch. NOTE: an abort was pending, syndrome 0x' 'since leaving UEFI: intact' \
    "$configured" 'while the probe ran: intact' '!during the pass' '!CHANGED' '!FATAL'
expect keep-abort-late 'After leaving UEFI' '>> .watch. comparing' \
    'watch. NOTE: an abort came during the pass, syndrome 0x[0-9A-F]+, page @ 0x' 'since leaving UEFI: intact' \
    "$configured" 'while the probe ran: intact' '!CHANGED' '!FATAL'
for name in keep-abort keep-abort-late; do
    [ "$(grep -ac 'watch. NOTE' "$logs/$name.log")" = 1 ] || fail $name "not exactly one abort was printed"
done
expect keep-not-an-orin 'not a Tegra234, nothing read' 'heartbeat 3 ' "!$port_read" '!FATAL'
# The page that was changed is the page that is named.
at=$(grep -aoP "TEST: writing to UEFI's old memory @ 0x\K[0-9A-F]+" "$logs/keep-spoil.log")
said=$(grep -aoP 'CHANGED @ 0x\K[0-9A-F]+' "$logs/keep-spoil.log")
[ -n "$at" ] && [ "$((0x$at & ~0xFFF))" = "$((0x$said))" ] || fail keep-spoil "changed $at, and said $said"
fi

if [ -n "$net" ]; then
last='.watch. done.*'
use "$net"
# The driver gets its turn when the probe has checked its memory pattern,
# after about ten seconds. Two heartbeats later is late enough.
unused='heartbeat 1[3-9] .*net=off'
boot net "$el2" "$rtl8139" pcie-memory,watch-soon "$last"
boot net-el1 "$el1" "$rtl8139" pcie-memory,watch-soon "$last"
boot net-running "$el2" "$rtl8139" pcie-memory,pcie-running,watch-soon "$last"
boot net-no-device "$el2" - none "$unused"
boot net-asleep "$el2" "$rtl8139" none "$unused"
boot net-other "$el2" "$virtio" pcie-memory "$unused"
boot net-off "$el2" "$rtl8139" pcie-memory,pcie-power-off "$unused"
boot net-dead "$el2" "$rtl8139" pcie-memory,pcie-dead "$unused"
boot net-not-an-orin "$el2" "$e1000e" - "$unused"
boot net-not-known "$el2" "$rtl8139" pcie-memory,net-not-known "$unused"
boot net-stuck "$el2" "$rtl8139" pcie-memory,net-stuck,watch-soon "$last"
by_hand='Switch off by hand'
boot net-panic "$el2" "$rtl8139" pcie-memory,net-unleash,panic@net "$by_hand"
boot net-panic-el1 "$el1" "$rtl8139" pcie-memory,net-unleash,panic@net "$by_hand"
boot net-brk "$el2" "$rtl8139" pcie-memory,net-unleash,brk@net "$by_hand"
hangs='TEST: the last write never ends'
boot net-hangs "$el2" "$rtl8139" pcie-memory,net-unleash,panic@net,net-hangs "$hangs"
boot net-no-fan "$el2" "$rtl8139" pcie-memory,net-unleash,panic@net,net-hangs,fan-lost "$hangs"
boot net-stays-on "$el2" "$rtl8139" pcie-memory,net-unleash,panic@net,fan-lost,off-returns 'Nobody checks'
printf 'address=192.0.2.10/24\n' > "$work/address"
printf 'address=nonsense\n' > "$work/nonsense"
use "$reply"
boot reply-no-file "$el2" "$rtl8139" pcie-memory 'net=stopped'
use "$reply" "$work/address"
boot reply "$el2" "$rtl8139" pcie-memory 'net=stopped'
use "$reply" "$work/nonsense"
boot reply-bad-file "$el2" "$rtl8139" pcie-memory 'net=stopped'

candidate='CANDIDATE IMAGE, NOT RELEASED'
# The relative's number is unknown to the driver, so this is where it ends.
refused='DRIVER STOPPED: unknown chip version 0x[0-9a-f]+'
took='>> .net.  the chip.s PCI command: answer, but keep off memory'
for name in net net-el1 net-running; do
    expect $name "$configured" "$candidate" 'listens only' 'no power saving in port or chip' "chip's block: 1056768 bytes" \
        '>> .net.  reading the chip version' "$took" 'PCI command took it' "$took" 'PCI command took it' "$refused" \
        'heartbeat [0-9]+ .*unexpected=0 net=stopped rx=0 tx=0 bad=0 overruns=0 temp_c=.* fan=full.* work=accepted$' \
        'until now: intact' "$last" "$mac" '!use memory' '!FATAL' '!CHANGED' '!PANIC'
    "$here/check-aarch64-irq-boot.sh" tick "$logs/$name.log" > "$work/tick" || fail $name "$(cat "$work/tick")"
done
none='NOT STARTED: the probe did not find the port alive and the chip configured. Nothing was written'
for name in net-no-device net-asleep net-other net-off net-dead net-not-an-orin; do
    expect $name "$candidate" "$none" 'heartbeat [0-9]+ .*unexpected=0 net=off' "!PCI command" '!FATAL' '!PANIC'
done
# A chip of which it is not known whether its link stays awake gets no write.
expect net-not-known "$configured" "$candidate" \
    'NOT STARTED: it is not known that the PCIe link stays awake. Nothing was written' \
    'heartbeat [0-9]+ .*unexpected=0 net=off' '!no power saving in port' '!PCI command' '!FATAL' '!PANIC'
# The chip's command register takes nothing, and bus mastering was on.
alarm='THE CHIP MAY STILL USE MEMORY. Switch the board off'
expect net-stuck "$candidate" "$took" 'DRIVER STOPPED' "$alarm" 'heartbeat [0-9]+ .*unexpected=0 net=SWITCH-OFF' \
    "$last" '!PCI command took it' '!use memory' '!FATAL' '!PANIC'
[ "$(grep -ac "$alarm" "$logs/net-stuck.log")" = 1 ] || fail net-stuck "the alarm did not come exactly once"
# command <name>   The low half of the chip's second word, from the monitor.
command() { sed -n '/^== chip/,$p' "$logs/$1.monitor" | grep -m1 '^[0-9a-f]\{16\}:' | grep -oP '^\S+ \S+ 0x....\K....'; }
[ "$(($((0x$(command net-stuck))) & 4))" = 4 ] || fail net-stuck "QEMU says that the chip may not use memory"
# A fatal error takes the access away, once, and the end is as without a chip.
cut='the chip was told to keep off memory. Nobody checks'
for name in net-panic net-panic-el1 net-brk; do
    error=PANIC
    [ $name != net-brk ] || error='exc. FATAL'
    expect $name "$refused" 'TEST: the chip may use memory, and now the end' "$error" \
        "$cut" 'fan.  Full speed, and nothing else runs. Switch off by hand'
    [ "$(grep -ac "$cut" "$logs/$name.log")" = 1 ] || fail $name "the chip was not told exactly once"
    [ "$(grep -acE 'PANIC|exc. FATAL' "$logs/$name.log")" = 1 ] || fail $name "more than one fatal error"
    [ "$(command $name)" = 0402 ] || fail $name "the chip's command is $(command $name)"
done
# On a dead port that write never ends. With the fan at full speed the board
# then waits for somebody; without one it has switched itself off before.
expect net-hangs PANIC "$hangs" '!SYSTEM_OFF'
expect net-no-fan PANIC 'The fan does not run. The board switches off in 10 s' 'PSCI SYSTEM_OFF' 'host. switched itself off' \
    "!$hangs" '!FAILED'
expect net-stays-on PANIC 'The fan does not run' 'PSCI SYSTEM_OFF' 'FAILED: the firmware returned' "$cut" '!Full speed, and'
[ "$(command net-stays-on)" = 0402 ] || fail net-stays-on "the chip's command is $(command net-stays-on)"
expect reply-no-file 'no network file, opening it failed, so this boot only listens' 'Calling ExitBootServices' \
    "$candidate" 'this build sends' "$refused" 'net=stopped' "$mac" '!FATAL'
expect reply 'network file: a fixed address, not printed' 'Calling ExitBootServices' "$candidate" 'this build sends' \
    "$refused" 'net=stopped' "$mac" '!192.0.2' '!FATAL'
expect reply-bad-file 'network file refused, line 1: value not understood, so this boot only listens' "$refused" \
    "$mac" '!nonsense' '!FATAL'
fi

aavmf_summary || echo firmware >> "$failures"
if [ -s "$failures" ]; then
    echo "$(wc -l < "$failures") check(s) failed; logs are in $logs"
    exit 1
fi
echo "All PCIe probe checks passed"
