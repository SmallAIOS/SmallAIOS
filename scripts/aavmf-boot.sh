# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
# shellcheck shell=bash
#
# aavmf-boot.sh — for the tests that boot our UEFI image under QEMU with the
# AAVMF firmware. To be sourced, not run.
#
# Now and then, mostly on a loaded machine, that firmware prints its banner,
# clears the screen and then does nothing more until the time limit: it never
# gets as far as loading the boot file. Such a boot says nothing about the
# kernel, so it is repeated, and each repeat is shown and counted.
#
# The criterion is narrow on purpose. A boot is repeated only if its serial
# log has neither
#   - a line of the firmware's boot manager ("BdsDxe: loading …", "starting …",
#     "failed to …"), which it prints before it reads our file, nor
#   - the first line that our UEFI entry prints ("Hello, world from SmallAIOS").
# So not one instruction of our image has run. A boot in which the firmware
# loaded, started or refused our image, or in which the kernel printed
# anything, is never repeated: whatever it shows is the kernel's.
#
# Usage:
#   . "$(dirname "$0")/aavmf-boot.sh"
#   aavmf_retries=<new file to count in>      # one for the whole test; its
#                                             # name with ".stuck" is used too
#   boot_once() { …one boot that writes the serial log… }
#   boot() { aavmf_boot "$1" "<serial log>" boot_once "$@"; }
#   …
#   aavmf_summary || <fail the test>          # before the test's own result
#
# A boot that the firmware did not start in three tries fails the test by
# itself, whatever the test's own checks make of its empty log: a check that
# only says what must not appear would pass on it.

aavmf_tries=3

# aavmf_started <serial log>   True if the firmware got as far as our image.
aavmf_started() {
    grep -aqE 'BdsDxe: |Hello, world from SmallAIOS' -- "$1" 2>/dev/null
}

# aavmf_boot <name> <serial log> <command>...
# Runs the command, which boots once and writes the serial log. Repeats it,
# at most twice, while the firmware did not start the kernel. The log of a
# boot that is repeated is kept as <serial log>.try<n>.
aavmf_boot() {
    local name=$1 log=$2 try=1
    shift 2
    rm -f -- "$log".try[0-9]
    while :; do
        "$@" || true
        ! aavmf_started "$log" || return 0
        if [ "$try" -ge "$aavmf_tries" ]; then
            echo "NOT STARTED $name: the firmware did not start the kernel in $aavmf_tries boots"
            echo "$name" >> "${aavmf_retries:?set aavmf_retries to a file}.stuck"
            return 0
        fi
        cp -- "$log" "$log.try$try" 2>/dev/null || true
        echo "RETRY $name: the firmware did not start the kernel"
        echo "$name" >> "${aavmf_retries:?set aavmf_retries to a file}"
        try=$((try + 1))
    done
}

# aavmf_summary   One line: how many boots were repeated, and which. False,
# with one more line, if a boot was never started: the test must then fail.
aavmf_summary() {
    local count=0 stuck
    [ ! -s "${aavmf_retries:?}" ] || count=$(wc -l < "$aavmf_retries")
    if [ "$count" -eq 0 ]; then
        echo "Boots repeated because the firmware did not start the kernel: 0"
    else
        echo "Boots repeated because the firmware did not start the kernel: $count ($(sort "$aavmf_retries" | uniq -c | awk '{printf "%s%s x%s", sep, $2, $1; sep=", "}'))"
    fi
    stuck=${aavmf_retries}.stuck
    [ -s "$stuck" ] || return 0
    echo "FAIL: the firmware never started the kernel in $(sort -u "$stuck" | wc -l) boot(s): $(sort -u "$stuck" | paste -sd' ')"
    return 1
}
