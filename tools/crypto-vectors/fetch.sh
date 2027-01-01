#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# Download the pinned source files of the cryptographic test vectors into a
# new directory. `convert.py` checks their SHA-256 before it reads them.
#
#   tools/crypto-vectors/fetch.sh DIR
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
dir="${1:?usage: fetch.sh DIR}"
mkdir -p "$dir/acvp" "$dir/wycheproof"
python3 -I "$here/convert.py" --list | while read -r path url; do
    curl --fail --silent --show-error --location --max-time 300 --output "$dir/$path" "$url"
done
