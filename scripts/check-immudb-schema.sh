#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0

# Compare the complete reference schema with its immutable upstream commit.
# --upstream-file is an explicitly offline test mode: it compares an already
# retrieved reference and does not assert that reference's network provenance.
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_dir="$(dirname -- "$script_dir")"
pin_file="$repo_dir/audit-export/vendor/IMMUDB_SCHEMA_SHA"
schema_file="$repo_dir/audit-export/vendor/schema.proto"
upstream_file=""
scratch=""

fail() { printf 'immudb schema pin check: %s\n' "$*" >&2; exit 1; }
cleanup() {
    if [[ -n "$scratch" ]]; then
        rm -f -- "$scratch/upstream.proto"
        rmdir -- "$scratch"
    fi
}
trap cleanup EXIT

while [[ $# -gt 0 ]]; do
    case "$1" in
        --pin-file|--schema-file|--upstream-file)
            [[ $# -ge 2 && -n "$2" ]] || fail "missing value for $1"
            case "$1" in
                --pin-file) pin_file="$2" ;;
                --schema-file) schema_file="$2" ;;
                --upstream-file) upstream_file="$2" ;;
            esac
            shift 2
            ;;
        *) fail "unknown argument: $1" ;;
    esac
done

[[ -f "$pin_file" ]] || fail "pin file missing: $pin_file"
[[ -f "$schema_file" ]] || fail "schema file missing: $schema_file"
# Exactly one non-comment, nonempty record is allowed. The lowercase full SHA
# prevents tags, branches, paths, query parameters, or shell text in the URL.
pin_record="$(sed '/^[[:space:]]*#/d; /^[[:space:]]*$/d' "$pin_file")"
pin_pattern='^([0-9a-f]{40})  # tag: v[0-9]+\.[0-9]+\.[0-9]+$'
[[ "$pin_record" =~ $pin_pattern ]] || fail "expected one full lowercase commit SHA followed by '  # tag: vX.Y.Z'"
commit="${BASH_REMATCH[1]}"

if [[ -z "$upstream_file" ]]; then
    scratch="$(mktemp -d "${TMPDIR:-/tmp}/smallaios-immudb-schema.XXXXXX")"
    upstream_file="$scratch/upstream.proto"
    url="https://raw.githubusercontent.com/codenotary/immudb/$commit/pkg/api/schema/schema.proto"
    curl --fail --silent --show-error --location --proto '=https' \
        --proto-redir '=https' --connect-timeout 10 --max-time 30 --retry 2 \
        --output "$upstream_file" "$url" || fail "cannot retrieve schema at pinned commit $commit"
else
    [[ -f "$upstream_file" ]] || fail "offline reference missing: $upstream_file"
fi

[[ -s "$upstream_file" ]] || fail "upstream reference is empty"
if ! cmp -s -- "$schema_file" "$upstream_file"; then
    printf 'immudb schema pin check: vendored schema differs from commit %s\n' "$commit" >&2
    diff -u -- "$upstream_file" "$schema_file" >&2 || true
    exit 1
fi
printf 'immudb schema pin check: exact match at %s\n' "$commit"
