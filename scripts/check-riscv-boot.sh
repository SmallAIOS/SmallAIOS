#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# check-riscv-boot.sh — judge a serial log of the RISC-V kernel booting
# under QEMU: did the kernel start, and did it reach the end of its boot?
#
# Usage:
#   check-riscv-boot.sh <log>
#   check-riscv-boot.sh --self-test
#
# The log passes when it has, on complete lines and in this order, the
# kernel's banner ("[SmallAIOS] ... booting on RISC-V RV64GC") and
# "[SmallAIOS] Boot complete.", and no line with "PANIC". An empty or
# missing log fails: it means the emulator did not run or the kernel
# printed nothing.
#
# --self-test feeds the checker logs it must accept and logs it must
# reject. Run it before trusting the checker on a real log.
#
# Exit status: 0 the log passes, 1 it does not (the reason is printed),
# 2 usage error.

set -u

BANNER_RE='^\[SmallAIOS\] .* booting on RISC-V RV64GC$'
DONE_RE='^\[SmallAIOS\] Boot complete\.'

fail() {
    echo "FAIL: $*"
    exit 1
}

check() { # <log>
    local log=$1 banner_line done_line hit
    [ -f "$log" ] || fail "no log file: $log (the emulator did not run)"
    [ -s "$log" ] || fail "log is empty: $log (the emulator did not start, or the kernel printed nothing)"
    # QEMU writes carriage returns and the firmware a NUL byte; a last line cut short by the time limit
    # has no newline and is not evidence of success.
    local complete
    complete=$(tr -d '\r\000' < "$log")
    if [ -n "$(tail -c1 "$log")" ]; then
        complete=$(printf '%s\n' "$complete" | sed '$d')
    fi
    hit=$(tr -d '\r\000' < "$log" | grep -m1 -- 'PANIC' || true)
    [ -z "$hit" ] || fail "kernel panicked: $hit"
    banner_line=$(printf '%s\n' "$complete" | grep -n -m1 -E -- "$BANNER_RE" | cut -d: -f1 || true)
    [ -n "$banner_line" ] || fail "boot banner missing (no line '[SmallAIOS] ... booting on RISC-V RV64GC')"
    done_line=$(printf '%s\n' "$complete" | grep -n -m1 -E -- "$DONE_RE" | cut -d: -f1 || true)
    [ -n "$done_line" ] || fail "kernel did not finish booting (no line '[SmallAIOS] Boot complete.')"
    [ "$done_line" -gt "$banner_line" ] || fail "'Boot complete.' comes before the boot banner"
    echo "PASS: RISC-V kernel printed its banner and 'Boot complete.'"
}

self_test() {
    local dir failures=0 verdict
    dir=$(mktemp -d)
    # shellcheck disable=SC2064
    trap "rm -rf '$dir'" EXIT

    expect() { # <accept|reject> <name> <reason pattern, for reject>
        if verdict=$("$0" "$dir/$2.log" 2>&1); then
            if [ "$1" = accept ]; then
                echo "ok: accepted $2"
            else
                echo "SELF-TEST FAIL: accepted $2, which must be rejected"
                failures=$((failures + 1))
            fi
        else
            if [ "$1" = accept ]; then
                echo "SELF-TEST FAIL: rejected $2: $verdict"
                failures=$((failures + 1))
            else
                case "$verdict" in
                    *"$3"*) echo "ok: rejected $2 ($verdict)" ;;
                    *)
                        echo "SELF-TEST FAIL: rejected $2 for another reason: $verdict"
                        failures=$((failures + 1))
                        ;;
                esac
            fi
        fi
    }

    printf '\000\r\nOpenSBI v1.3\r\nBoot HART ID              : 0\r\n' > "$dir/firmware.txt"
    {
        cat "$dir/firmware.txt"
        printf '[SmallAIOS] SmallAIOS v0.2.1 booting on RISC-V RV64GC\r\n'
        printf '[SmallAIOS] Hart ID: 0\r\n'
        printf '[SmallAIOS] Boot complete. Halting.\r\n'
    } > "$dir/good.log"
    expect accept good

    : > "$dir/empty.log"
    expect reject empty "log is empty"

    expect reject missing "no log file"

    cp "$dir/firmware.txt" "$dir/firmware-only.log"
    expect reject firmware-only "boot banner missing"

    {
        cat "$dir/firmware.txt"
        printf '[SmallAIOS] SmallAIOS v0.2.1 booting on RISC-V RV64GC\r\n'
        printf '[SmallAIOS] Parsing DTB...\r\n'
    } > "$dir/hangs.log"
    expect reject hangs "did not finish booting"

    {
        printf '[SmallAIOS] SmallAIOS v0.2.1 booting on RISC-V RV64GC\r\n'
        printf '[SmallAIOS] Boot complete. Halt'
    } > "$dir/cut-short.log"
    expect reject cut-short "did not finish booting"

    {
        printf '[SmallAIOS] SmallAIOS v0.2.1 booting on RISC-V RV64GC\r\n'
        printf '[SmallAIOS] PANIC: out of memory\r\n'
        printf '[SmallAIOS] Boot complete. Halting.\r\n'
    } > "$dir/panic.log"
    expect reject panic "kernel panicked"

    printf '[SmallAIOS] Boot complete. Halting.\r\n' > "$dir/no-banner.log"
    expect reject no-banner "boot banner missing"

    {
        printf '[SmallAIOS] Boot complete. Halting.\r\n'
        printf '[SmallAIOS] SmallAIOS v0.2.1 booting on RISC-V RV64GC\r\n'
    } > "$dir/wrong-order.log"
    expect reject wrong-order "comes before the boot banner"

    # Another kernel's banner is not this kernel.
    {
        printf 'SmallAIOS v0.2.1 (aarch64)\r\n'
        printf '[SmallAIOS] Boot complete. Halting.\r\n'
    } > "$dir/other-kernel.log"
    expect reject other-kernel "boot banner missing"

    if [ "$failures" -ne 0 ]; then
        echo "SELF-TEST FAILED: $failures case(s)"
        exit 1
    fi
    echo "SELF-TEST PASSED"
}

case "${1:-}" in
    --self-test) self_test ;;
    "" | -*)
        echo "usage: $0 <log> | --self-test" >&2
        exit 2
        ;;
    *) check "$1" ;;
esac
