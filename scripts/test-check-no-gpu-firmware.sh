#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# test-check-no-gpu-firmware.sh — test check-no-gpu-firmware.sh on a
# repository of its own, with stand-ins for the firmware and a list of them.
#
# Usage: test-check-no-gpu-firmware.sh

set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
failed=0
fail() { echo "FAIL $*"; failed=1; }

# The real script, beside a list of made-up files with the real names.
mkdir "$work/scripts" "$work/firmware" "$work/repository"
cp "$here/check-no-gpu-firmware.sh" "$work/scripts/"
grep -v '^#' "$here/orin-gpu-firmware.list" | while read -r _ _ name step; do
    head -c $((RANDOM + 100)) /dev/urandom > "$work/firmware/$name"
    echo "$(sha256sum < "$work/firmware/$name" | cut -d' ' -f1) $(stat -c %s "$work/firmware/$name") $name $step"
done > "$work/scripts/orin-gpu-firmware.list"
one=NETC_img_prod_encrypted.bin
[ "$(wc -l < "$work/scripts/orin-gpu-firmware.list")" = 11 ] && [ -s "$work/firmware/$one" ] || fail "the stand-ins"

cd "$work/repository" || exit 1
unset GIT_DIR GIT_INDEX_FILE GIT_WORK_TREE
git init -q .
echo text > README; mkdir -p "a b/c"; echo more > "a b/c/d"
size=$(stat -c %s "$work/firmware/$one")

# try <name> <pass|fail> <pattern>   With what is in the directory now, staged.
try() {
    local result=pass
    git add -A -f .
    bash "$work/scripts/check-no-gpu-firmware.sh" . > "$work/out" 2>&1 || result=fail
    if [ "$result" = "$2" ] && grep -qE -- "$3" "$work/out"; then
        echo "PASS $1: $(grep -E -m1 -- "$3" "$work/out")"
    else
        fail "$1: $(cat "$work/out")"
    fi
    git rm -r -q --cached . ; git clean -fdqx -e README -e 'a b'
}

try "nothing" pass 'PASS: no GPU firmware or compiled GPU kernel among 2 files, 0 of them'
# As long as a firmware file, and not one.
head -c "$size" /dev/zero > zeros
try "same length" pass 'among 3 files, 1 of them'
echo text > "a b/$one"
try "its name with other content" fail "has the name of a firmware file"
rm "a b/$one"
echo text > netc_IMG_prod_encrypted.BIN
try "its name in other letters" fail "has the name of a firmware file"
ln -s /nowhere "$one"
try "a link with its name" fail "has the name of a firmware file"
for name in picture.png $'odd\nname\t"x"' '-n' 'deep/er/x'; do
    case $name in */*) mkdir -p deep/er ;; esac
    cp -- "$work/firmware/$one" "./$name"
    try "renamed to $(printf %q "$name")" fail "is the firmware file $one"
done
while read -r _ _ name _; do
    cp "$work/firmware/$name" renamed
    try "each file renamed" fail "is the firmware file $name"
done < "$work/scripts/orin-gpu-firmware.list"
# Compiled GPU kernels: by name, and by the first bytes of what ptxas writes.
echo text > 'a b/x.CUBIN'
try "the name of a compiled kernel" fail "x.CUBIN is a compiled GPU kernel"
rm 'a b/x.CUBIN'
printf '\177ELF\2\1\1\063\7\0\0\0\0\0\0\0\2\0\276\0more' > kernels.o
try "a compiled kernel under another name" fail "kernels.o is a compiled GPU kernel"
printf '\177ELF\2\1\1\0\0\0\0\0\0\0\0\0\2\0\267\0more' > program
try "a program for the CPU" pass "among 3 files"
# Ignored, but added all the same; and staged, then deleted on disk.
echo '*.dat' > .gitignore; cp "$work/firmware/$one" x.dat
try "an ignored file" fail "x.dat is the firmware file"
cp "$work/firmware/$one" gone; git add gone; rm gone
bash "$work/scripts/check-no-gpu-firmware.sh" . > "$work/out" && fail "a file that is only staged" ||
    echo "PASS only staged: $(head -n1 "$work/out")"
git rm -q --cached gone

# What cannot be checked must not pass.
git add -A .
: > "$work/scripts/orin-gpu-firmware.list"
bash "$work/scripts/check-no-gpu-firmware.sh" . > "$work/out" 2>&1 && fail "an empty list" || echo "PASS an empty list is refused"
cp "$here/orin-gpu-firmware.list" "$work/scripts/"
mkdir "$work/none"
bash "$work/scripts/check-no-gpu-firmware.sh" "$work/none" > "$work/out" 2>&1 && fail "no repository" || echo "PASS no repository is refused"

[ $failed = 0 ] || exit 1
echo "PASS: the check for firmware in the repository"
