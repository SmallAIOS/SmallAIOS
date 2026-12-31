#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
#
# Connect our TLS client, with require_pqc = true, to the TLS 1.3 server of the
# Go standard library, which accepts only the group X25519MLKEM768.
# Needs Go 1.24 or later (GO=/path/to/go).
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
server=
trap '[ -z "$server" ] || kill "$server" 2>/dev/null || true; rm -rf "$work"' EXIT

"${GO:-go}" version
(cd "$work" && GOTOOLCHAIN=local GO111MODULE=off "${GO:-go}" build -o server "$repo/tools/tls-interop/server.go")
"$work/server" "$work/root.pem" "$work/port" &
server=$!
for _ in $(seq 100); do [ -e "$work/port" ] && break; sleep 0.1; done

TLS_PQC_SERVER="localhost:$(cat "$work/port")" TLS_PQC_TRUST_PEM="$work/root.pem" \
    cargo test --manifest-path "$repo/Cargo.toml" -p smallaios-tls-client --features std \
    --test pqc_interop -- --ignored --exact --nocapture hybrid_handshake_and_data

wait "$server" # its exit code says whether it saw a clean session
server=
echo "TLS interoperability: OK"
