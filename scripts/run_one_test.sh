#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# Run one ignored test by its full name, and fail unless exactly that test ran
# and passed. `cargo test -- --exact NAME` alone exits with 0 when no test has
# the name, so a renamed test would leave a green check that tests nothing.
#
#   scripts/run_one_test.sh NAME ARGUMENTS-OF-CARGO-TEST...
#
# The arguments must select one test binary (--lib, --test NAME).
set -euo pipefail

name=$1
shift
log=$(mktemp)
trap 'rm -f "$log"' EXIT

cargo test "$@" -- --ignored --exact --nocapture "$name" | tee "$log"

results=$(grep '^test result: ' "$log" || true)
if [[ $results != "test result: ok. 1 passed; 0 failed; "* || $results == *$'\n'* ]]; then
    echo "error: expected one passed test named $name, got: ${results:-no result line}" >&2
    exit 1
fi
