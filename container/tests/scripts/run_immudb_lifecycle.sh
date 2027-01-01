#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
# Production lifecycle, immudb entry-limit, HTTP service and server-restart E2E
# against a NEW owned local server. Never targets an existing server or database;
# the restart test stops and starts only this script's own server. Raw logs, generated
# keys and tokens stay in the private run directory and must never be
# uploaded; only this script's sanitized stdout is a public report.
set -euo pipefail
umask 077
readonly SERVER_IMAGE=codenotary/immudb@sha256:460cb34bb0a690ee743336a174c59f2f24edf79dd00c26d936717495db32d1cf
repo=$(cd "$(dirname "$0")/../../.." && pwd -P)
run_root=$(mktemp -d "${TMPDIR:-/tmp}/smallaios-audit-lifecycle.XXXXXXXX")
run_root=$(cd "$run_root" && pwd -P)
id=$(basename "$run_root" | tr '[:upper:]' '[:lower:]' | tr -cd '[:alnum:]')
name="smallaios-audit-lifecycle-$id"
service_name="smallaios-audit-http-$id"
started=false
service_created=false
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
  if "$service_created"; then docker stop --time 10 "$service_name" >/dev/null 2>&1 || true; fi
  if "$started"; then docker stop --time 10 "$name" >/dev/null 2>&1 || true; fi
  printf 'Private lifecycle fixture retained (do not upload): %s\n' "$run_root"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
fail() { printf 'LIFECYCLE_TEST_FAILED: %s; details remain private\n' "$1" >&2; exit 1; }
openssl_bin=${SMALLAIOS_SOAK_OPENSSL:-openssl}
for tool in docker cargo "$openssl_bin" python3; do command -v "$tool" >/dev/null; done
if ! "$openssl_bin" s_client -help 2>&1 | grep -- '-verify_hostname' >/dev/null; then
  fail 'OpenSSL hostname verification required (SMALLAIOS_SOAK_OPENSSL may select OpenSSL 3)'
fi
mkdir "$run_root/pki" "$run_root/server" "$run_root/http-data" "$run_root/http-models"
# The HTTP service test runs the real binary, whose data directory is always
# /data: a static Linux build, linked by the toolchain's own linker.
cd "$repo"
CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld cargo build --locked \
  -p smallaios-container --bin smallaios-container --no-default-features --features audit-export \
  --target x86_64-unknown-linux-musl >"$run_root/service-build.log" 2>&1 || fail 'HTTP service build'
cp "${CARGO_TARGET_DIR:-target}/x86_64-unknown-linux-musl/debug/smallaios-container" "$run_root/smallaios-container"
"$openssl_bin" ecparam -name prime256v1 -genkey -noout -out "$run_root/pki/ca-key.pem"
"$openssl_bin" req -new -x509 -sha256 -days 2 -key "$run_root/pki/ca-key.pem" \
  -out "$run_root/pki/ca.pem" -subj '/CN=SmallAIOS lifecycle test CA' \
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
# P-256 SPKI has a fixed 26-byte algorithm prefix followed by 65-byte SEC1.
"$openssl_bin" ec -in "$run_root/pki/signing-key.pem" -pubout -outform DER 2>/dev/null \
  | tail -c 65 >"$run_root/pki/signing-sec1.bin"
export SMALLAIOS_AUDIT_E2E_CA_PEM="$run_root/pki/ca.pem"
SMALLAIOS_AUDIT_E2E_TLS_PIN=$("$openssl_bin" dgst -sha256 "$run_root/pki/ca.der" | awk '{print $NF}')
SMALLAIOS_AUDIT_E2E_STATE_PIN=$("$openssl_bin" dgst -sha256 "$run_root/pki/signing-sec1.bin" | awk '{print $NF}')
export SMALLAIOS_AUDIT_E2E_TLS_PIN SMALLAIOS_AUDIT_E2E_STATE_PIN
printf 'LIFECYCLE_FIXTURE source_commit=f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc\nTLS_CA_SHA256=%s\nSTATE_SEC1_SHA256=%s\n' \
  "$SMALLAIOS_AUDIT_E2E_TLS_PIN" "$SMALLAIOS_AUDIT_E2E_STATE_PIN"
# --user keeps the 0600 keys readable and the 0700 data directory writable on
# rootful Linux Docker, where the image's own uid (3322) could not open them;
# -w /native gives the server a writable working directory.
started=true
docker run -d --name "$name" --platform linux/amd64 --user "$(id -u):$(id -g)" \
  --label "smallaios.disposable-lifecycle=$id" -w /native -p 127.0.0.1::3322 -p 127.0.0.1::8080 \
  --mount "type=bind,src=$run_root/pki,dst=/pki,readonly" \
  --mount "type=bind,src=$run_root/server,dst=/native" "$SERVER_IMAGE" \
  --certificate /pki/server.pem --pkey /pki/server-key.pem --signingKey /pki/signing-key.pem \
  --auth=true --devmode=false --pgsql-server=false --web-server=false --metrics-server=false --dir /native/data \
  >"$run_root/server.id" 2>"$run_root/server-start.log" || fail 'new owned server startup'
SMALLAIOS_AUDIT_E2E_PORT=$(docker port "$name" 3322/tcp | awk -F: '/^127.0.0.1:/ {print $NF}')
export SMALLAIOS_AUDIT_E2E_PORT
[[ "$SMALLAIOS_AUDIT_E2E_PORT" =~ ^[0-9]+$ ]] || fail 'loopback-only port'
ready=false
for ((attempt=0; attempt<60; attempt++)); do
  if python3 -c 'import subprocess, sys
try:
    result = subprocess.run(sys.argv[1:], timeout=3, check=False)
except subprocess.TimeoutExpired:
    sys.exit(124)
sys.exit(result.returncode)' "$openssl_bin" s_client -connect "127.0.0.1:$SMALLAIOS_AUDIT_E2E_PORT" \
    -servername localhost -verify_hostname localhost -verify_return_error -CAfile "$run_root/pki/ca.pem" \
    -tls1_3 -alpn h2 </dev/null >"$run_root/readiness.log" 2>&1; then ready=true; break; fi
  test "$(docker inspect -f '{{.State.Running}}' "$name")" = true || fail 'server exited'
  sleep 1
done
"$ready" || fail 'verified TLS readiness timeout'
# Created here, started and stopped by its test. It shares the server's network
# namespace, so immudb is on its localhost and its HTTP port is published above.
# The pinned server image only provides a root filesystem already on this host.
service_created=true
docker create --name "$service_name" --platform linux/amd64 --user "$(id -u):$(id -g)" \
  --label "smallaios.disposable-lifecycle=$id" --network "container:$name" --read-only --cap-drop ALL \
  --mount "type=bind,src=$run_root/smallaios-container,dst=/smallaios-container,readonly" \
  --mount "type=bind,src=$run_root/http-data,dst=/data" \
  --mount "type=bind,src=$run_root/http-models,dst=/models,readonly" \
  -e SMALLAIOS_PORT=8080 --entrypoint /smallaios-container "$SERVER_IMAGE" \
  >"$run_root/service.id" 2>"$run_root/service-create.log" || fail 'new owned HTTP service container'
SMALLAIOS_AUDIT_HTTP_PORT=$(docker port "$name" 8080/tcp | awk -F: '/^127.0.0.1:/ {print $NF}')
[[ "$SMALLAIOS_AUDIT_HTTP_PORT" =~ ^[0-9]+$ ]] || fail 'loopback-only HTTP port'
export SMALLAIOS_AUDIT_HTTP_PORT SMALLAIOS_AUDIT_HTTP_CONTAINER="$service_name"
export SMALLAIOS_AUDIT_HTTP_DATA="$run_root/http-data" SMALLAIOS_AUDIT_HTTP_MODELS="$run_root/http-models"
# One exact ignored test per invocation, in its own process group so cleanup
# can stop it. The lifecycle test uses defaultdb; each entry-limit test
# creates its own new database, so the order is fixed but not load-bearing.
run_exact() {
  local test_name=$1 marker=$2
  set -m
  cargo test --locked -p smallaios-container --no-default-features --features audit-export --test e2e_immudb \
    "$test_name" -- --ignored --exact --nocapture >"$run_root/$test_name.log" 2>&1 &
  test_pid=$!
  set +m
  wait "$test_pid" || fail "$test_name assertions"
  test_pid=
  grep -q '^test result: ok\. 1 passed;' "$run_root/$test_name.log" || fail "$test_name did not run exactly one test"
  grep "^$marker" "$run_root/$test_name.log" || fail "missing $test_name evidence"
}
run_exact production_lifecycle_exports_and_resumes 'native TLS lifecycle verified: '
run_exact production_batches_respect_server_entry_limit 'ENTRY_SPLIT_VERIFIED '
run_exact immudb_default_entry_limit_controls 'ENTRY_LIMIT_VERIFIED '
run_exact http_service_records_reach_immudb_across_restart 'HTTP_SERVICE_VERIFIED '
run_exact rotated_log_exports_every_record_once 'ROTATION_VERIFIED '
# Last: it restarts the server, whose published port may then differ, and the
# service container above shares the server's network namespace.
export SMALLAIOS_AUDIT_RESTART_CONTAINER="$name"
run_exact production_export_survives_server_restart 'SERVER_RESTART_VERIFIED '
test "$(docker inspect -f '{{.State.Running}}' "$name")" = true || fail 'server exited during the tests'
printf 'LIFECYCLE_PASS lifecycle=1 entry_split=1 entry_limit=1 http_service=1 rotation=1 server_restart=1 server_platform=linux/amd64\n'
