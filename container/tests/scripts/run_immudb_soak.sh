#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
# Isolated real-time soak with the unmodified, pinned upstream auditor.
# Raw logs, credentials, generated keys and audit cache are private and must
# never be uploaded. Only this script's sanitized stdout is a public report.
set -euo pipefail
umask 077

readonly SOURCE_PIN=f07d3ac01c068e3d6e760afaaf1f1db20b36d0bc
readonly SOURCE_SHA256=708d4b3acec9477f5fb59024b2550a0f62a77ecf2ee9a06da6fcd537258406fb
# The server digest is a linux/amd64 image, not a multi-platform index.
readonly SERVER_IMAGE=codenotary/immudb@sha256:460cb34bb0a690ee743336a174c59f2f24edf79dd00c26d936717495db32d1cf
readonly BUILDER_IMAGE=golang@sha256:f18a072054848d87a8077455f0ac8a25886f2397f88bfdd222d6fafbb5bba440
repo=$(cd "$(dirname "$0")/../../.." && pwd -P)
run_root=$(mktemp -d "${TMPDIR:-/tmp}/smallaios-audit-soak.XXXXXXXX")
run_root=$(cd "$run_root" && pwd -P)
suffix=$(basename "$run_root" | tr '[:upper:]' '[:lower:]' | tr -cd '[:alnum:]')
server_name="smallaios-audit-soak-server-$suffix"
audit_name="smallaios-audit-soak-cli-$suffix"
builder_name="smallaios-audit-soak-builder-$suffix"
server_started=false
audit_started=false
builder_started=false
soak_pid=
stop_soak() {
  [[ -n "$soak_pid" ]] || return 0
  # Only the separately created job-control group, never this shell's group.
  [[ "$soak_pid" =~ ^[1-9][0-9]*$ ]] && [[ "$soak_pid" != "$$" ]] || return 1
  kill -TERM -- "-$soak_pid" 2>/dev/null || true
  for ((grace=0; grace<50; grace++)); do
    if ! kill -0 -- "-$soak_pid" 2>/dev/null; then break; fi
    sleep 0.1
  done
  if kill -0 -- "-$soak_pid" 2>/dev/null; then
    kill -KILL -- "-$soak_pid" 2>/dev/null || true
  fi
  wait "$soak_pid" 2>/dev/null || true
  soak_pid=
}
cleanup() {
  # Names are generated above, never supplied by the caller. Do not touch any
  # pre-existing services or recursively delete data. Preserve private evidence.
  stop_soak
  if "$audit_started"; then docker stop --time 10 "$audit_name" >/dev/null 2>&1 || true; fi
  if "$server_started"; then docker stop --time 10 "$server_name" >/dev/null 2>&1 || true; fi
  if "$builder_started"; then docker stop --time 10 "$builder_name" >/dev/null 2>&1 || true; fi
  printf 'Private fixture retained (do not upload): %s\n' "$run_root"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
openssl_bin=${SMALLAIOS_SOAK_OPENSSL:-openssl}
for tool in docker curl tar "$openssl_bin" cargo awk python3; do command -v "$tool" >/dev/null; done
sha256_file() { "$openssl_bin" dgst -sha256 "$1" | awk '{print $NF}'; }
fail() { printf 'SOAK_FAILED: %s (raw evidence remains private)\n' "$1" >&2; exit 1; }
if ! "$openssl_bin" s_client -help 2>&1 | grep -- '-verify_hostname' >/dev/null; then
  fail 'OpenSSL with hostname verification required; set SMALLAIOS_SOAK_OPENSSL to OpenSSL 3'
fi
mkdir -p "$run_root/source" "$run_root/build" "$run_root/pki" "$run_root/cli/tmp" "$run_root/native/data"
printf 'Building immuclient v1.11.0 at %s with pinned Go 1.25.0\n' "$SOURCE_PIN"
curl --fail --silent --show-error --location --retry 3 \
  "https://codeload.github.com/codenotary/immudb/tar.gz/$SOURCE_PIN" -o "$run_root/upstream.tar.gz"
test "$(sha256_file "$run_root/upstream.tar.gz")" = "$SOURCE_SHA256" || fail 'upstream source archive digest'
tar -xzf "$run_root/upstream.tar.gz" --strip-components=1 -C "$run_root/source"
# Optional compiler/module cache only; the CLI is always rebuilt from the
# checked archive. Never accept an externally supplied executable.
# Every container below runs as the invoking user (--user), so bind-mounted
# private files stay readable, writable and owned by that user on rootful
# Linux Docker. A cache populated by an older root-run builder holds
# read-only, root-owned Go module files: clear it once (sudo may be needed).
build_cache=${SMALLAIOS_IMMUCLIENT_BUILD_CACHE:-$run_root/build}
mkdir -p "$build_cache"
build_cache=$(cd "$build_cache" && pwd -P)
builder_started=true
docker run --name "$builder_name" --rm --cpus=4 --read-only --tmpfs /tmp \
  --user "$(id -u):$(id -g)" -e HOME=/tmp \
  --mount "type=bind,src=$run_root/source,dst=/src,readonly" \
  --mount "type=bind,src=$build_cache,dst=/cache" \
  --mount "type=bind,src=$run_root/build,dst=/out" \
  -w /src -e CGO_ENABLED=0 -e GOTOOLCHAIN=local \
  -e GOCACHE=/cache/cache -e GOMODCACHE=/cache/modules "$BUILDER_IMAGE" \
  go build -mod=readonly -trimpath -buildvcs=false -p 4 \
  -ldflags "-X github.com/codenotary/immudb/cmd/version.Version=v1.11.0 -X github.com/codenotary/immudb/cmd/version.Commit=$SOURCE_PIN" \
  -o /out/immuclient ./cmd/immuclient >"$run_root/build.log" 2>&1 || fail 'pinned upstream CLI build'
builder_started=false
printf 'CLI_BINARY_SHA256=%s\n' "$(sha256_file "$run_root/build/immuclient")"

# Generated fixture PKI: native Rust sends an empty client Certificate; the
# upstream CLI exposes TLS only through --mtls and gets its own client cert.
# VerifyClientCertIfGiven accepts both; no trust or hostname check is disabled.
"$openssl_bin" ecparam -name prime256v1 -genkey -noout -out "$run_root/pki/ca-key.pem"
"$openssl_bin" req -new -x509 -sha256 -days 2 -key "$run_root/pki/ca-key.pem" \
  -out "$run_root/pki/ca.pem" -config /dev/stdin <<'CA'
[req]
distinguished_name=dn
x509_extensions=ca
prompt=no
[dn]
CN=SmallAIOS isolated soak CA
[ca]
basicConstraints=critical,CA:TRUE
keyUsage=critical,keyCertSign,cRLSign
subjectKeyIdentifier=hash
CA
for identity in server client; do
  "$openssl_bin" ecparam -name prime256v1 -genkey -noout -out "$run_root/pki/$identity-key.pem"
  "$openssl_bin" req -new -sha256 -key "$run_root/pki/$identity-key.pem" \
    -subj "/CN=localhost" -out "$run_root/pki/$identity.csr"
done
"$openssl_bin" x509 -req -sha256 -days 2 -set_serial 2 -in "$run_root/pki/server.csr" \
  -CA "$run_root/pki/ca.pem" -CAkey "$run_root/pki/ca-key.pem" \
  -out "$run_root/pki/server.pem" -extfile /dev/stdin <<'SERVER'
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature
extendedKeyUsage=serverAuth
subjectAltName=DNS:localhost,IP:127.0.0.1
SERVER
"$openssl_bin" x509 -req -sha256 -days 2 -set_serial 3 -in "$run_root/pki/client.csr" \
  -CA "$run_root/pki/ca.pem" -CAkey "$run_root/pki/ca-key.pem" \
  -out "$run_root/cli/client.pem" -extfile /dev/stdin <<'CLIENT'
basicConstraints=critical,CA:FALSE
keyUsage=critical,digitalSignature
extendedKeyUsage=clientAuth
CLIENT
cp "$run_root/pki/client-key.pem" "$run_root/cli/client-key.pem"
"$openssl_bin" ecparam -name prime256v1 -genkey -noout -out "$run_root/pki/signing-key.pem"
"$openssl_bin" pkey -in "$run_root/pki/signing-key.pem" -pubout -out "$run_root/cli/signing-public.pem"
"$openssl_bin" x509 -in "$run_root/pki/ca.pem" -outform DER -out "$run_root/pki/ca.der"
# P-256 SPKI has a fixed 26-byte algorithm prefix followed by 65-byte SEC1.
"$openssl_bin" ec -in "$run_root/pki/signing-key.pem" -pubout -outform DER 2>/dev/null \
  | tail -c 65 >"$run_root/pki/signing-sec1.bin"
export SMALLAIOS_AUDIT_E2E_CA_PEM="$run_root/pki/ca.pem"
SMALLAIOS_AUDIT_E2E_TLS_PIN=$(sha256_file "$run_root/pki/ca.der")
SMALLAIOS_AUDIT_E2E_STATE_PIN=$(sha256_file "$run_root/pki/signing-sec1.bin")
export SMALLAIOS_AUDIT_E2E_TLS_PIN SMALLAIOS_AUDIT_E2E_STATE_PIN
printf 'TLS_CA_SHA256=%s\nSTATE_SEC1_SHA256=%s\n' "$SMALLAIOS_AUDIT_E2E_TLS_PIN" "$SMALLAIOS_AUDIT_E2E_STATE_PIN"

server_started=true
# The image runs as uid 3322 with WorkingDir /. Under umask 077 the keys are
# 0600 and native/ is 0700, so on rootful Linux only the invoking user can
# use them: run the server as that user, in a working directory it can write.
docker run -d --name "$server_name" --platform linux/amd64 \
  --user "$(id -u):$(id -g)" -w /native -p 127.0.0.1::3322 \
  --mount "type=bind,src=$run_root/pki/ca.pem,dst=/pki/ca.pem,readonly" \
  --mount "type=bind,src=$run_root/pki/server.pem,dst=/pki/server.pem,readonly" \
  --mount "type=bind,src=$run_root/pki/server-key.pem,dst=/pki/server-key.pem,readonly" \
  --mount "type=bind,src=$run_root/pki/signing-key.pem,dst=/pki/signing-key.pem,readonly" \
  --mount "type=bind,src=$run_root/native,dst=/native" "$SERVER_IMAGE" \
  --certificate /pki/server.pem --pkey /pki/server-key.pem --mtls --clientcas /pki/ca.pem \
  --signingKey /pki/signing-key.pem --auth=true --devmode=false \
  --pgsql-server=false --web-server=false --metrics-server=false --dir /native/data \
  >"$run_root/server.id" 2>"$run_root/server-start.log" || fail 'isolated server startup'
SMALLAIOS_AUDIT_E2E_PORT=$(docker port "$server_name" 3322/tcp | awk -F: '/^127.0.0.1:/ {print $NF}')
export SMALLAIOS_AUDIT_E2E_PORT
[[ "$SMALLAIOS_AUDIT_E2E_PORT" =~ ^[0-9]+$ ]] || fail 'loopback-only server port'
server_ready=false
for ((attempt=0; attempt<60; attempt++)); do
  if python3 -c 'import subprocess, sys
try:
    result = subprocess.run(sys.argv[1:], timeout=3, check=False)
except subprocess.TimeoutExpired:
    sys.exit(124)
sys.exit(result.returncode)' "$openssl_bin" s_client -connect "127.0.0.1:$SMALLAIOS_AUDIT_E2E_PORT" \
    -servername localhost -verify_hostname localhost -verify_return_error \
    -CAfile "$run_root/pki/ca.pem" -tls1_3 -alpn h2 </dev/null \
    >"$run_root/readiness.log" 2>&1; then server_ready=true; break; fi
  test "$(docker inspect -f '{{.State.Running}}' "$server_name")" = true || fail 'server exited early'
  sleep 1
done
"$server_ready" || fail 'server readiness timeout'
cd "$repo"
cargo_args=(test --locked -p smallaios-container --no-default-features --features audit-export --test e2e_immudb)
# Exact native prepare test creates a nonempty authenticated baseline database.
cargo "${cargo_args[@]}" prepare_soak_fixture -- --ignored --exact --nocapture \
  >"$run_root/prepare.log" 2>&1 || fail 'native baseline preparation'
grep '^SOAK_BASELINE_READY ' "$run_root/prepare.log" || fail 'missing native baseline evidence'

# Public defaults exist only inside this isolated development server. Passing
# names to Docker inherits values without putting passwords in argv or output.
IMMUCLIENT_AUDIT_USERNAME=$(awk -F '"' '/SysAdminUsername = / {print $2; exit}' "$run_root/source/pkg/auth/user.go")
IMMUCLIENT_AUDIT_PASSWORD=$IMMUCLIENT_AUDIT_USERNAME
export IMMUCLIENT_AUDIT_USERNAME IMMUCLIENT_AUDIT_PASSWORD
audit_started=true
# immuclient is built without cgo and looks up its own user: with a --user uid
# that the image's passwd file lacks, it exits at once unless USER is set.
docker run -d --name "$audit_name" --init --read-only \
  --user "$(id -u):$(id -g)" -e USER=auditor -e HOME=/audit/tmp \
  --network "container:$server_name" \
  --mount "type=bind,src=$run_root/build/immuclient,dst=/tools/immuclient,readonly" \
  --mount "type=bind,src=$run_root/cli,dst=/audit" \
  --mount "type=bind,src=$run_root/pki/ca.pem,dst=/ca.pem,readonly" \
  -e TMPDIR=/audit/tmp -e audit-agent-interval=5s \
  -e IMMUCLIENT_AUDIT_USERNAME -e IMMUCLIENT_AUDIT_PASSWORD "$BUILDER_IMAGE" \
  /tools/immuclient audit-mode --immudb-address localhost --immudb-port 3322 \
  --mtls --servername localhost --certificate /audit/client.pem \
  --pkey /audit/client-key.pem --clientcas /ca.pem \
  --server-signing-pub-key /audit/signing-public.pem \
  --audit-databases smallaios_audit --audit-monitoring-host 127.0.0.1 \
  --audit-monitoring-port 0 --audit-notification-url '' --dir /audit \
  >"$run_root/audit.id" 2>"$run_root/audit-start.log" || fail 'auditor startup'
unset IMMUCLIENT_AUDIT_USERNAME IMMUCLIENT_AUDIT_PASSWORD
audit_log_clean() {
  docker logs "$audit_name" >"$run_root/audit.log" 2>&1
  # Do not print raw remote messages. Any error or fallback-key warning fails.
  if grep -Eiq 'ERROR|aborted|tampering|consistent:[[:space:]]*false|WARN' "$run_root/audit.log"; then
    fail 'upstream auditor reported an error or warning'
  fi
}
audit_snapshot() {
  audit_log_clean
  test "$(docker inspect -f '{{.State.Running}}' "$audit_name")" = true || fail 'auditor exited early'
}
baseline_ready=false
for ((attempt=0; attempt<45; attempt++)); do
  audit_snapshot
  cycles=$(grep -Ec 'db: smallaios_audit, consistent:[[:space:]]*true' "$run_root/audit.log" || true)
  if ((cycles >= 2)); then baseline_ready=true; break; fi
  sleep 1
done
"$baseline_ready" || fail 'two baseline consistency cycles did not complete'
printf 'UPSTREAM_AUDIT_BASELINE cycles=%s signed_state_verification=static_pinned_key\n' "$cycles"

# Keep the auditor live throughout all five real minutes and exhaustive replay.
# Bash job control establishes the group before returning the background PID;
# Cargo and its Rust test child inherit it on both Linux and macOS.
set -m
cargo "${cargo_args[@]}" production_soak_10000_records_over_five_minutes \
  -- --ignored --exact --nocapture >"$run_root/soak.log" 2>&1 &
soak_pid=$!
set +m
elapsed=0
while kill -0 "$soak_pid" 2>/dev/null; do
  sleep 5
  audit_snapshot
  elapsed=$((elapsed + 5))
  if ((elapsed % 30 == 0)); then printf 'SOAK_RUNNING elapsed_seconds=%s\n' "$elapsed"; fi
  if ((elapsed > 1200)); then stop_soak; fail 'soak exceeded 20-minute bound'; fi
done
wait "$soak_pid" || fail 'native production soak or exhaustive verification'
soak_pid=
grep '^SOAK_VERIFIED ' "$run_root/soak.log" || fail 'missing exhaustive soak evidence'
final_tx=$(awk '/^SOAK_VERIFIED / {for(i=1;i<=NF;i++) if($i ~ /^final_tx_id=/) {sub(/^final_tx_id=/,"",$i); print $i}}' "$run_root/soak.log")
[[ "$final_tx" =~ ^[0-9]+$ ]] || fail 'missing final transaction id'
final_ready=false
for ((attempt=0; attempt<45; attempt++)); do
  audit_snapshot
  # Each successful result line follows the configured static-key signature
  # verifier; the subsequent current-state line carries the verified target.
  stats=$(awk -v target="$final_tx" '
    /db: smallaios_audit, consistent:[[:space:]]*true/ {previous=$NF; pending=1; count++}
    pending && /current state:/ {if($NF>previous) advances++; if($NF==target) final++; pending=0}
    END {print count+0, advances+0, final+0}' "$run_root/audit.log")
  read -r total advances final_cycles <<<"$stats"
  if ((advances >= 2 && final_cycles >= 2)); then final_ready=true; break; fi
  sleep 1
done
"$final_ready" || fail 'auditor did not verify advancing states and final head twice'
# Foreground upstream audit-mode has no finite-run flag or signal handler.
# SIGTERM is supervisor termination, not the cryptographic success criterion.
docker stop --time 10 "$audit_name" >/dev/null
audit_exit=$(docker inspect -f '{{.State.ExitCode}}' "$audit_name")
test "$audit_exit" = 143 || fail 'unexpected supervised auditor exit'
audit_log_clean
audit_started=false
printf 'UPSTREAM_AUDIT_VERIFIED consistent_cycles=%s advancing_cycles=%s final_cycles=%s final_tx_id=%s static_signing_key=true supervisor_exit=%s\n' \
  "$total" "$advances" "$final_cycles" "$final_tx" "$audit_exit"
printf 'SOAK_PASS source_commit=%s server_platform=linux/amd64\n' "$SOURCE_PIN"
