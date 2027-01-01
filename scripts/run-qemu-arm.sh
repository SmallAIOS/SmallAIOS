#!/bin/bash
# SmallAIOS AArch64 QEMU runner
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail

KERNEL="${1:-target/aarch64-unknown-none/release/smallaios-aarch64}"

# gic-version=3: the kernel drives a GICv3. On QEMU's default GICv2 it
# boots but leaves interrupts off.
# mon:stdio: -nographic already claims stdio, and QEMU refuses a second
# plain "-serial stdio" on top of it. Quit with Ctrl-A then X.
exec qemu-system-aarch64 \
    -machine virt,gic-version=3 \
    -cpu cortex-a72 \
    -m 512M \
    -nographic \
    -kernel "$KERNEL" \
    -serial mon:stdio \
    -no-reboot \
    -d guest_errors
