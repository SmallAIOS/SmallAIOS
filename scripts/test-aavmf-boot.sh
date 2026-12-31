#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# test-aavmf-boot.sh — test aavmf-boot.sh with a stand-in for
# qemu-system-aarch64 that writes a serial log and ends: a boot in which the
# firmware never got to our image is repeated, at most twice, and any other
# boot is not, whatever the kernel did in it. A boot that the firmware never
# starts fails the test by itself.
#
# Usage: test-aavmf-boot.sh
# Needs neither QEMU nor the firmware.

set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
logs=$work/logs
mkdir "$work/bin" "$logs"

# What the firmware wrote in the boots that hung on the CI runner, and what it
# writes before and around our image otherwise.
cat > "$work/bin/qemu-system-aarch64" <<'FAKE'
#!/usr/bin/env bash
log=
while [ $# -gt 0 ]; do
    case $1 in -serial) log=${2#file:}; shift ;; esac
    shift
done
echo x >> "$log.calls"
calls=$(wc -l < "$log.calls")
banner() {
    printf 'UEFI firmware (version 2025.11-3ubuntu7.4 built at 12:58:05 on Oct  8 2026)\r\n'
    printf '\033[2J\033[001;001H\033[=3h\033[2J\033[001;001H\033[2J\033[001;001H\033[8;056;240t\033[2J\033[001;001H'
}
loading() {
    printf 'BdsDxe: loading Boot0002 "UEFI Non-Block Boot Device" from PciRoot(0x0)/Pci(0x1,0x0)\r\n'
}
starting() {
    loading
    printf 'BdsDxe: starting Boot0002 "UEFI Non-Block Boot Device" from PciRoot(0x0)/Pci(0x1,0x0)\r\n'
}
hello() {
    printf '\r\n========================================\r\n  Hello, world from SmallAIOS on Tegra234\r\n'
    printf '========================================\r\n'
}
good() { banner; starting; hello; printf '[tick] heartbeat 1 \r\n[tick] heartbeat 2 \r\n'; }
case $FAKE_QEMU in
    good)         good ;;
    hangs-once)   if [ "$calls" = 1 ]; then banner; else good; fi ;;
    hangs-twice)  if [ "$calls" -le 2 ]; then banner; else good; fi ;;
    hangs-always) banner ;;
    nothing)      ;;
    # None of these is repeated: the firmware got to our image.
    kernel-fault) banner; starting; hello; printf '[exc] FATAL slot=4\r\n[exc] halted\r\n' ;;
    kernel-mute)  banner; starting ;;
    not-loaded)   banner; loading; printf 'BdsDxe: failed to load Boot0002 "UEFI Non-Block Boot Device": Not Found\r\n' ;;
    load-hangs)   banner; loading ;;
    other-firmware) printf 'Some other firmware\r\n'; hello; printf '[exc] FATAL slot=4\r\n' ;;
    hangs-then-fault) if [ "$calls" = 1 ]; then banner; else banner; starting; hello; printf '[exc] FATAL\r\n'; fi ;;
esac > "$log"
FAKE
chmod +x "$work/bin/qemu-system-aarch64"
PATH=$work/bin:$PATH

# shellcheck source=scripts/aavmf-boot.sh
. "$here/aavmf-boot.sh"
aavmf_retries=$work/retries
# As in the tests: one boot writes the log, a check reads it afterwards.
boot_once() {
    local log=$logs/$1.log
    : > "$log"
    qemu-system-aarch64 -M virt -serial "file:$log" > /dev/null 2>&1
    sed -i 's/\r$//' "$log"
}
boot() { aavmf_boot "$1" "$logs/$1.log" boot_once "$@"; }
check() { grep -aqF 'heartbeat 2 ' "$logs/$1.log"; }

failed=0
# try <behaviour> <boots> <"passes" or "fails"> <lines that say RETRY> <"NOT STARTED" lines>
try() {
    local name=$1 out result=fails boots retries stuck
    out=$(FAKE_QEMU=$name boot "$name" 2>&1 &
          wait)
    ! check "$name" || result=passes
    boots=$(wc -l < "$logs/$name.log.calls")
    retries=$(grep -cxF "RETRY $name: the firmware did not start the kernel" <<<"$out")
    stuck=$(grep -c "^NOT STARTED $name: " <<<"$out")
    if [ "$boots $result $retries $stuck" = "$2 $3 $4 $5" ] &&
       [ "$(ls "$logs" | grep -c "^$name\.log\.try[0-9]$")" = "$4" ] &&
       [ "$(grep -cxF "$name" "$aavmf_retries" 2>/dev/null)" = "$4" ]; then
        echo "PASS $name: $boots boot(s), the check $result, $retries repeat(s)"
    else
        echo "FAIL $name: $boots boot(s), the check $result, $retries repeat(s), $stuck not started; wanted $2 $3 $4 $5"
        echo "$out"
        failed=1
    fi
}
: > "$aavmf_retries"
[ "$(aavmf_summary)" = "Boots repeated because the firmware did not start the kernel: 0" ] ||
    { echo "FAIL: the summary without a repeat: $(aavmf_summary)"; failed=1; }

try good             1 passes 0 0
try hangs-once       2 passes 1 0
try hangs-twice      3 passes 2 0
try hangs-always     3 fails  2 1
try nothing          3 fails  2 1
try kernel-fault     1 fails  0 0
try kernel-mute      1 fails  0 0
try not-loaded       1 fails  0 0
try load-hangs       1 fails  0 0
try other-firmware   1 fails  0 0
try hangs-then-fault 2 fails  1 0

# The log of a boot that was repeated is kept, and is the firmware's alone.
! aavmf_started "$logs/hangs-once.log.try1" && aavmf_started "$logs/hangs-once.log" ||
    { echo "FAIL: the kept log is not the one of the boot that hung"; failed=1; }
# Repeats that ended in a started kernel leave the summary true. A boot that
# was never started makes it false, so the test fails whatever its checks say.
before=$aavmf_retries aavmf_retries=$work/started
grep -vxE 'hangs-always|nothing' "$before" > "$aavmf_retries"
wanted="Boots repeated because the firmware did not start the kernel: 4 (hangs-once x1, hangs-then-fault x1, hangs-twice x2)"
said=$(aavmf_summary) && [ "$said" = "$wanted" ] || { echo "FAIL: the summary of started boots: $said"; failed=1; }
aavmf_retries=$before
wanted="Boots repeated because the firmware did not start the kernel: 8 (hangs-always x2, hangs-once x1, hangs-then-fault x1, hangs-twice x2, nothing x2)
FAIL: the firmware never started the kernel in 2 boot(s): hangs-always nothing"
said=$(aavmf_summary) && { echo "FAIL: the summary is true with boots that never started"; failed=1; }
[ "$said" = "$wanted" ] || { echo "FAIL: the summary: $said"; failed=1; }
# A second boot of the same name starts without the kept logs of the first.
FAKE_QEMU=good boot hangs-twice > /dev/null
[ -z "$(ls "$logs" | grep '^hangs-twice\.log\.try')" ] || { echo "FAIL: old kept logs stay"; failed=1; }

[ $failed = 0 ] || exit 1
echo "PASS: aavmf-boot.sh, 11 kinds of boot"
