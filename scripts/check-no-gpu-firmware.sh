#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# check-no-gpu-firmware.sh — fail if one of NVIDIA's GPU firmware files is in
# the repository, under its own or another name (OpenSpec orin-ga10b-compute-v1).
# They may not be passed on with SmallAIOS. Nor may the images NVIDIA's
# assembler makes of our GPU kernels, as long as its licence does not say so.
#
# Usage: check-no-gpu-firmware.sh [repository]
#
# Looks at everything in git's index, so also at files that are staged but not
# committed. Compares names, upper and lower case alike, and the SHA-256 of
# every file as long as one on orin-gpu-firmware.list beside this script. Knows
# an image by its name or its first 20 bytes. It does not look into archives,
# and not at older commits.

set -euo pipefail
export LC_ALL=C

list=$(dirname -- "$0")/orin-gpu-firmware.list
repository=${1:-$(dirname -- "$0")/..}
die() { echo "ERROR: $*" >&2; exit 2; }

declare -A by_name by_sum sizes
while read -r sum size name _; do
    [[ $sum =~ ^[0-9a-f]{64}$ && $size =~ ^[0-9]+$ && -n $name ]] || die "cannot read $list"
    by_name[${name,,}]=1 by_sum[$sum]=$name sizes[$size]=1
done < <(grep -v '^#' "$list")
[ ${#by_sum[@]} -gt 0 ] || die "$list names no file"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# <mode> <blob> <stage>TAB<path>, each ended by a zero byte.
git -C "$repository" ls-files --stage --full-name -z -- ':/' > "$work/index" || die "no repository in $repository"
[ -s "$work/index" ] || die "the repository in $repository has no files"

# The size of each blob, in the order of the index. Submodules have none.
tr '\n\0' ' \n' < "$work/index" | cut -d' ' -f2 |
    git -C "$repository" cat-file --batch-check='%(objecttype) %(objectsize)' > "$work/sizes"

found=0 files=0 hashed=0
while IFS= read -r -d '' entry && IFS=' ' read -r kind size _ <&3; do
    path=${entry#*$'\t'}
    read -r mode blob _ <<<"${entry%%$'\t'*}"
    files=$((files + 1))
    name=${path##*/}
    if [ -n "${by_name[${name,,}]:-}" ]; then
        printf 'FAIL: %q has the name of a firmware file\n' "$path"
        found=1
    fi
    [ "$mode" != 160000 ] || continue
    [ "$kind" = blob ] || die "cannot read $path"
    [ -n "${sizes[$size]:-}" ] || continue
    hashed=$((hashed + 1))
    sum=$(git -C "$repository" cat-file blob "$blob" | sha256sum)
    if [ -n "${by_sum[${sum%% *}]:-}" ]; then
        printf 'FAIL: %q is the firmware file %s\n' "$path" "${by_sum[${sum%% *}]}"
        found=1
    fi
done < "$work/index" 3< "$work/sizes"
[ "$files" = "$(tr -cd '\0' < "$work/index" | wc -c)" ] || die "not every file was looked at"

# An image is an ELF file for machine 190. `git grep` ends with 1 for "none".
{ git -C "$repository" ls-files -z -- ':(top,icase)*.cubin' ':(top,icase)*.fatbin' && {
    git -C "$repository" grep --cached -z -l -a -P '^\x7fELF[\x00-\xff]{14}\xbe\x00' -- ':/' ||
        [ $? = 1 ]
}; } > "$work/images" || die "cannot look for images of GPU kernels"
while IFS= read -r -d '' path; do
    printf 'FAIL: %q is a compiled GPU kernel\n' "$path"
    found=1
done < "$work/images"

[ $found = 0 ] || { echo "None of this may be passed on. Remove it from the branch's history, too"; exit 1; }
echo "PASS: no GPU firmware or compiled GPU kernel among $files files, $hashed of them compared by checksum"
