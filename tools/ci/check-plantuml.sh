#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# Check the syntax of every .puml file in the repository. Draws nothing.
#
# Usage: tools/ci/check-plantuml.sh <plantuml.jar>
set -euo pipefail

[ $# -eq 1 ] || { echo "usage: $0 <plantuml.jar>" >&2; exit 2; }
jar=$1
cd "$(dirname "$(readlink -f "$0")")/../.."

# "-checkonly" does not say which file is wrong, so check one at a time.
mapfile -d '' files < <(git ls-files -z -- '*.puml')
[ "${#files[@]}" -gt 0 ] || { echo "error: found no .puml files" >&2; exit 1; }
failed=0
for file in "${files[@]}"; do
  if java -Djava.awt.headless=true -jar "$jar" -checkonly "$file"; then
    echo "ok: $file"
  else
    echo "error: $file: PlantUML reports a syntax error" >&2
    failed=1
  fi
done
exit "$failed"
