#!/bin/bash
# SmallAIOS RISC-V QEMU runner
# SPDX-License-Identifier: Apache-2.0
#
# Usage:
#   run-qemu-riscv.sh [KERNEL]
#       Boot with the serial port on this terminal. End with Ctrl-C.
#   run-qemu-riscv.sh --log FILE [--timeout SECONDS] [KERNEL]
#       Boot without a terminal, write the serial port to FILE and stop
#       after SECONDS (default 30). The kernel halts and never exits, so
#       reaching the time limit is the normal end. Judge FILE with
#       scripts/check-riscv-boot.sh.
#
# `-display none` and one `-serial`: `-nographic` already puts the serial
# port on the terminal, and QEMU refuses a second `-serial stdio` beside it.
#
# Exit status in --log mode: 0 the emulator ran until it ended or reached
# the time limit, 1 it is missing, could not start or failed, 2 usage error.
set -euo pipefail

QEMU="${QEMU_RISCV:-qemu-system-riscv64}"
LOG=""
TIMEOUT=30
while [ $# -gt 0 ]; do
    case "$1" in
        --log)
            [ $# -ge 2 ] || { echo "usage: $0 [--log FILE [--timeout SECONDS]] [KERNEL]" >&2; exit 2; }
            LOG=$2
            shift 2
            ;;
        --timeout)
            [ $# -ge 2 ] || { echo "usage: $0 [--log FILE [--timeout SECONDS]] [KERNEL]" >&2; exit 2; }
            TIMEOUT=$2
            shift 2
            ;;
        -*)
            echo "usage: $0 [--log FILE [--timeout SECONDS]] [KERNEL]" >&2
            exit 2
            ;;
        *) break ;;
    esac
done
KERNEL="${1:-target/riscv64gc-unknown-none-elf/release/smallaios-riscv64}"

command -v "$QEMU" > /dev/null || {
    echo "FAIL: the emulator '$QEMU' is not installed" >&2
    exit 1
}
[ -f "$KERNEL" ] || {
    echo "FAIL: no kernel at $KERNEL" >&2
    exit 1
}

MACHINE=(-machine virt -cpu rv64 -m 512M -display none -bios default -kernel "$KERNEL" -no-reboot)

if [ -z "$LOG" ]; then
    exec "$QEMU" "${MACHINE[@]}" -serial stdio -d guest_errors
fi

rm -f "$LOG"
rc=0
timeout "$TIMEOUT" "$QEMU" "${MACHINE[@]}" -serial "file:$LOG" || rc=$?
case "$rc" in
    0 | 124) ;; # ended by itself, or stopped at the time limit
    *)
        echo "FAIL: '$QEMU' ended with status $rc before the time limit" >&2
        exit 1
        ;;
esac
