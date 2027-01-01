#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# Checks `--health-check` of a built container binary:
#   1. without a server it fails and prints no "ok",
#   2. beside a running server it passes,
#   3. after the server stopped it fails again.
#
# Usage: health-check-smoke.sh <path to smallaios-container> [port]
set -euo pipefail

bin="${1:?usage: health-check-smoke.sh <binary> [port]}"
export SMALLAIOS_PORT="${2:-18089}"
work="$(mktemp -d)"
server=""
cleanup() {
    if [ -n "$server" ]; then kill "$server" 2>/dev/null || true; fi
    rm -rf "$work"
}
trap cleanup EXIT

fail() {
    echo "FAIL: $1"
    if [ -f "$work/server.log" ]; then
        echo "--- server log ---"
        cat "$work/server.log"
    fi
    exit 1
}

# 1. No server.
if out="$("$bin" --health-check 2>"$work/check.err")"; then
    fail "--health-check passed although no server runs"
fi
[ -z "$out" ] || fail "--health-check printed '$out' although no server runs"
grep -q "health check failed" "$work/check.err" \
    || fail "no reason given: $(cat "$work/check.err")"
echo "PASS: fails without a server: $(cat "$work/check.err")"

# 2. Beside a running server.
mkdir "$work/models"
SMALLAIOS_MODEL_DIR="$work/models" SMALLAIOS_GPU_BACKEND=cpu \
    "$bin" >"$work/server.log" 2>&1 &
server=$!
passed=0
for _ in $(seq 1 100); do
    kill -0 "$server" 2>/dev/null || fail "the server ended by itself"
    if out="$("$bin" --health-check 2>/dev/null)"; then
        passed=1
        break
    fi
    sleep 0.1
done
[ "$passed" = 1 ] || fail "--health-check never passed beside a running server"
[ "$out" = "ok" ] || fail "expected 'ok', got '$out'"
echo "PASS: passes beside a running server"

# 3. Server stopped.
kill "$server"
wait "$server" 2>/dev/null || true
server=""
if "$bin" --health-check >/dev/null 2>&1; then
    fail "--health-check passed after the server stopped"
fi
echo "PASS: fails after the server stopped"
