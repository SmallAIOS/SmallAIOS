#!/bin/bash
# SmallAIOS x86-64 QEMU runner
# SPDX-License-Identifier: Apache-2.0
set -euo pipefail

KERNEL="${1:-target/x86_64-unknown-none/release/smallaios-x86_64}"

echo "NOTE: no boot of the x86-64 kernel is recorded. Expect this to fail:" >&2
echo "      QEMU's -kernel accepts a 64-bit file only with a PVH header, which" >&2
echo "      this file does not have, and its entry code expects 64-bit mode." >&2
echo "      See docs/local-testing.md, 'QEMU Bare-Metal Boot'." >&2

exec qemu-system-x86_64 \
    -machine q35 \
    -cpu max \
    -m 512M \
    -nographic \
    -kernel "$KERNEL" \
    -serial stdio \
    -no-reboot \
    -d guest_errors
