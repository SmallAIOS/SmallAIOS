#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
# Explicitly authorized defensive test, with a NEW disposable local database.
# Keeps its complete pre-mutation backup. Never targets a caller's database.
set -euo pipefail
umask 077
[[ $# = 1 && $1 = --authorized-disposable-fixture ]] || {
  printf 'Usage: %s --authorized-disposable-fixture\n' "$0" >&2; exit 2;
}
readonly SERVER_IMAGE=codenotary/immudb@sha256:460cb34bb0a690ee743336a174c59f2f24edf79dd00c26d936717495db32d1cf
repo=$(cd "$(dirname "$0")/../../.." && pwd -P)
run_root=$(mktemp -d "${TMPDIR:-/tmp}/smallaios-audit-tamper.XXXXXXXX")
run_root=$(cd "$run_root" && pwd -P)
id=$(basename "$run_root" | tr '[:upper:]' '[:lower:]' | tr -cd '[:alnum:]')
name="smallaios-audit-tamper-$id"
started=false
test_pid=
cleanup() {
  if [[ -n "$test_pid" ]]; then
    kill -TERM -- "-$test_pid" 2>/dev/null || true
    for ((grace=0; grace<50; grace++)); do
      if ! kill -0 -- "-$test_pid" 2>/dev/null; then break; fi
      sleep 0.1
    done
    if kill -0 -- "-$test_pid" 2>/dev/null; then kill -KILL -- "-$test_pid" 2>/dev/null || true; fi
    wait "$test_pid" 2>/dev/null || true
  fi
  if "$started"; then docker stop --time 10 "$name" >/dev/null 2>&1 || true; fi
  printf 'Private disposable fixture and backup retained (do not upload): %s\n' "$run_root"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
fail() { printf 'TAMPER_TEST_FAILED: %s; details remain private\n' "$1" >&2; exit 1; }
openssl_bin=${SMALLAIOS_SOAK_OPENSSL:-openssl}
for tool in docker cargo "$openssl_bin" python3; do command -v "$tool" >/dev/null; done
if ! "$openssl_bin" s_client -help 2>&1 | grep -- '-verify_hostname' >/dev/null; then
  fail 'OpenSSL hostname verification required (SMALLAIOS_SOAK_OPENSSL may select OpenSSL 3)'
fi
mkdir "$run_root/pki" "$run_root/server"
printf '%s' "$id" >"$run_root/owned.marker"
"$openssl_bin" ecparam -name prime256v1 -genkey -noout -out "$run_root/pki/ca-key.pem"
"$openssl_bin" req -new -x509 -sha256 -days 2 -key "$run_root/pki/ca-key.pem" \
  -out "$run_root/pki/ca.pem" -subj '/CN=SmallAIOS disposable tree test CA' \
  -addext 'basicConstraints=critical,CA:TRUE' -addext 'keyUsage=critical,keyCertSign,cRLSign'
"$openssl_bin" ecparam -name prime256v1 -genkey -noout -out "$run_root/pki/server-key.pem"
"$openssl_bin" req -new -sha256 -key "$run_root/pki/server-key.pem" \
  -subj '/CN=localhost' -out "$run_root/pki/server.csr"
"$openssl_bin" x509 -req -sha256 -days 2 -set_serial 2 -in "$run_root/pki/server.csr" \
  -CA "$run_root/pki/ca.pem" -CAkey "$run_root/pki/ca-key.pem" \
  -out "$run_root/pki/server.pem" -extfile /dev/stdin <<'CERT'
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature
extendedKeyUsage=serverAuth
subjectAltName=DNS:localhost,IP:127.0.0.1
CERT
"$openssl_bin" ecparam -name prime256v1 -genkey -noout -out "$run_root/pki/signing-key.pem"
"$openssl_bin" x509 -in "$run_root/pki/ca.pem" -outform DER -out "$run_root/pki/ca.der"
"$openssl_bin" ec -in "$run_root/pki/signing-key.pem" -pubout -outform DER 2>/dev/null \
  | tail -c 65 >"$run_root/pki/signing-sec1.bin"
export SMALLAIOS_AUDIT_TAMPER_ROOT="$run_root" SMALLAIOS_AUDIT_TAMPER_CONTAINER="$name"
export SMALLAIOS_AUDIT_E2E_CA_PEM="$run_root/pki/ca.pem"
SMALLAIOS_AUDIT_E2E_TLS_PIN=$("$openssl_bin" dgst -sha256 "$run_root/pki/ca.der" | awk '{print $NF}')
SMALLAIOS_AUDIT_E2E_STATE_PIN=$("$openssl_bin" dgst -sha256 "$run_root/pki/signing-sec1.bin" | awk '{print $NF}')
export SMALLAIOS_AUDIT_E2E_TLS_PIN SMALLAIOS_AUDIT_E2E_STATE_PIN
printf 'DISPOSABLE_TREE_TEST source_commit=f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc\nTLS_CA_SHA256=%s\nSTATE_SEC1_SHA256=%s\n' \
  "$SMALLAIOS_AUDIT_E2E_TLS_PIN" "$SMALLAIOS_AUDIT_E2E_STATE_PIN"
started=true
docker run -d --name "$name" --platform linux/amd64 --user "$(id -u):$(id -g)" \
  --label "smallaios.disposable-tamper=$id" -w /native -p 127.0.0.1::3322 \
  --mount "type=bind,src=$run_root/pki,dst=/pki,readonly" \
  --mount "type=bind,src=$run_root/server,dst=/native" "$SERVER_IMAGE" \
  --certificate /pki/server.pem --pkey /pki/server-key.pem --signingKey /pki/signing-key.pem \
  --auth=true --devmode=false --pgsql-server=false --web-server=false --metrics-server=false --dir /native/data \
  >"$run_root/server.id" 2>"$run_root/server-start.log" || fail 'new owned server startup'
port=$(docker port "$name" 3322/tcp | awk -F: '/^127.0.0.1:/ {print $NF}')
[[ "$port" =~ ^[0-9]+$ ]] || fail 'loopback-only port'
ready=false
for ((attempt=0; attempt<60; attempt++)); do
  if python3 -c 'import subprocess, sys
try:
    result = subprocess.run(sys.argv[1:], timeout=3, check=False)
except subprocess.TimeoutExpired:
    sys.exit(124)
sys.exit(result.returncode)' "$openssl_bin" s_client -connect "127.0.0.1:$port" \
    -servername localhost -verify_hostname localhost -verify_return_error -CAfile "$run_root/pki/ca.pem" \
    -tls1_3 -alpn h2 </dev/null >"$run_root/readiness.log" 2>&1; then ready=true; break; fi
  test "$(docker inspect -f '{{.State.Running}}' "$name")" = true || fail 'server exited'
  sleep 1
done
"$ready" || fail 'verified TLS readiness timeout'
cd "$repo"
set -m
cargo test --locked -p smallaios-container --no-default-features --features audit-export --test e2e_immudb \
  production_detects_disposable_tree_tamper -- --ignored --exact --nocapture >"$run_root/test.log" 2>&1 &
test_pid=$!
set +m
wait "$test_pid" || fail 'production detection assertions'
test_pid=
grep '^TAMPER_VERIFIED ' "$run_root/test.log" || fail 'missing authenticated failure evidence'
test "$(docker inspect -f '{{.State.Running}}' "$name")" = false || fail 'test did not stop its fixture'
printf 'DISPOSABLE_TREE_TEST_PASS backup_preserved=true existing_databases_untouched=true\n'
