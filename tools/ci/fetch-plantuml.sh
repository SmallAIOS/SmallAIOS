#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# Download the pinned PlantUML release and check its SHA-256 sum.
# The version and sum are written only here.
#
# Usage: tools/ci/fetch-plantuml.sh <where to put the jar>
set -euo pipefail

VERSION=1.2025.4
SHA256=26518e14a3a04100cd76c0d96cab2d1171f36152215edd9790a28d20268200c1

[ $# -eq 1 ] || { echo "usage: $0 <where to put the jar>" >&2; exit 2; }
target=$1

part=$(mktemp "${target}.XXXXXX")
trap 'rm -f "$part"' EXIT
curl --fail --silent --show-error --location --proto '=https' --retry 3 --output "$part" \
  "https://github.com/plantuml/plantuml/releases/download/v${VERSION}/plantuml-${VERSION}.jar"
echo "${SHA256}  ${part}" | sha256sum --check --quiet
mv "$part" "$target"
echo "PlantUML ${VERSION}: ${target}"
