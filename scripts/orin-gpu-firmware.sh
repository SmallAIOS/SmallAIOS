#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# orin-gpu-firmware.sh — copy NVIDIA's GPU firmware for the Orin from your own
# L4T system or package to a SmallAIOS stick (OpenSpec orin-ga10b-compute-v1).
#
# Usage: orin-gpu-firmware.sh <directory or .deb> <stick>
#
#   <directory or .deb>  on the board /lib/firmware/nvidia/ga10b, or your own
#                        nvidia-l4t-firmware package
#   <stick>              where the stick is mounted. Files go to gpu/firmware
#
# Needs no network and downloads nothing. Every file is compared with
# orin-gpu-firmware.list beside this script. If one is missing or differs,
# nothing is copied.
#
# Terms: the files are NVIDIA's, under the licence of your L4T release. They
# may not be passed on with SmallAIOS, and NVIDIA disclaims their use in
# critical systems.

set -euo pipefail
export LC_ALL=C

[ $# -eq 2 ] || { sed -n '/^# Usage/,/^# Terms/{/^# Terms/!p}' "$0"; exit 2; }
from=$1 stick=$2
list=$(dirname -- "$0")/orin-gpu-firmware.list
inside=./lib/firmware/nvidia/ga10b
die() { echo "ERROR: $*" >&2; exit 1; }

[ -f "$list" ] || die "$list is missing. It belongs beside this script"
[ -d "$stick" ] || die "$stick is not a directory"
if [ -d "$from" ]; then
    content() { cat -- "$from/$1"; }
    present() { [ -f "$from/$1" ]; }
elif [ -f "$from" ]; then
    command -v dpkg-deb >/dev/null || die "dpkg-deb is needed to read a package"
    names=$(dpkg-deb --fsys-tarfile "$from" | tar -tf -) || die "$from is not a readable package"
    content() { dpkg-deb --fsys-tarfile "$from" | tar -xOf - "$inside/$1"; }
    present() { grep -qxF -- "$inside/$1" <<<"$names"; }
else
    die "$from is neither a directory nor a file"
fi

# First look at all of them.
bad=0 count=0
while read -r sum size name _; do
    count=$((count + 1))
    if ! present "$name"; then
        echo "MISSING  $name"
        bad=1
    elif got=$(content "$name" | sha256sum) && [ "${got%% *}" = "$sum" ]; then
        echo "ok       $name  $size bytes  $sum"
    else
        echo "DIFFERS  $name  ${got%% *}, wanted $sum"
        bad=1
    fi
done < <(grep -v '^#' "$list")
[ $count -gt 0 ] || die "$list names no file"
[ $bad -eq 0 ] || die "nothing was copied. SmallAIOS knows only the files of L4T 36.4.7"

to=$stick/gpu/firmware
# Say where: not every `mkdir` names the directory it could not make.
[ -d "$to" ] || mkdir -p -- "$to" || die "cannot make the directory $to. Is the stick full or read-only, or is a file of that name there?"
part=
trap '[ -z "$part" ] || rm -f -- "$part"' EXIT
while read -r sum size name _; do
    part=$to/$name.part
    content "$name" > "$part"
    # Read back what is on the stick now.
    got=$(sha256sum < "$part")
    [ "${got%% *}" = "$sum" ] || die "$name was damaged on the way to $to"
    mv -f -- "$part" "$to/$name"
done < <(grep -v '^#' "$list")
part=
sync -f "$to"
echo "Copied $count files to $to"
