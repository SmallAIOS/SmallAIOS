#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# check-boot-screen-size.sh — check that the boot screen adds at most 64 KiB
# to the Orin image, and that an image without it holds none of its code
# (OpenSpec boot-splash-branding-v1).
#
# Usage: check-boot-screen-size.sh <with.efi> <with.map> <without.efi> <without.map>
#
# The maps come from the linker: build with `-C link-arg=/MAP:<file>`.

set -uo pipefail

[ $# -eq 4 ] || { sed -n '/^# Usage/,/^$/p' "$0"; exit 2; }
for file in "$@"; do
    [ -s "$file" ] || { echo "FAIL: $file is missing or empty"; exit 1; }
done
limit=$((64 * 1024))
code='11boot_screen|10live_panel|live_panel::|8?smallaios_kernel6screen|boot_screen::|smallaios_kernel::screen::'

failed=0
added=$(( $(stat -c %s "$1") - $(stat -c %s "$3") ))
echo "The boot screen adds $added bytes (limit $limit)"
[ "$added" -le "$limit" ] || { echo "FAIL: too much"; failed=1; }
# Also shows that the two images were not mixed up.
[ "$added" -gt 0 ] || { echo "FAIL: the image with the boot screen is not larger"; failed=1; }
grep -qE -- "$code" "$2" || { echo "FAIL: no boot screen code in $2, so its absence in the other shows nothing"; failed=1; }
if grep -E -m3 -- "$code" "$4"; then
    echo "FAIL: boot screen code in the image without it"
    failed=1
fi
[ $failed = 0 ] && echo "PASS: boot screen size, and absence when left out"
exit $failed
