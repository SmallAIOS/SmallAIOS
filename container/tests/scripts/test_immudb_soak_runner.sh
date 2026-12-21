#!/usr/bin/env bash
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
# Exercise the exact production cleanup functions with harmless child processes
# and a fake Docker command: no network, containers, credentials or Rust build.
set -euo pipefail
runner=$(cd "$(dirname "$0")" && pwd -P)/run_immudb_soak.sh
if [[ "${1-}" = internal ]]; then
  test_root=$3
else
  test_root=$(mktemp -d "${TMPDIR:-/tmp}/smallaios-soak-cleanup.XXXXXXXX")
fi
cleanup_source=$(sed -n '/^cleanup() {/,/^}/p' "$runner")
stop_source=$(sed -n '/^stop_soak() {/,/^}/p' "$runner")
test -n "$cleanup_source"
test -n "$stop_source"

scenario() {
  mode=$1
  run_root="$test_root/$mode"
  mkdir "$run_root"
  server_name=owned-server
  audit_name=owned-auditor
  builder_name=owned-builder
  server_started=true
  audit_started=true
  builder_started=true
  soak_pid=
  docker() { printf '%s\n' "$*" >>"$run_root/docker.calls"; }
  # Source only named functions from the actual runner, never copies of them.
  eval "$stop_source"
  eval "$cleanup_source"
  trap cleanup EXIT
  trap 'exit 130' INT
  trap 'exit 143' TERM
  set -m
  if [[ "$mode" = stubborn ]]; then
    bash -c 'trap "" TERM; sleep 60 & printf "%s\n" "$!" >"$1"; wait' _ "$run_root/child.pid" &
  else
    bash -c 'sleep 60 & printf "%s\n" "$!" >"$1"; wait' _ "$run_root/child.pid" &
  fi
  soak_pid=$!
  set +m
  printf '%s\n' "$soak_pid" >"$run_root/group.pid"
  for ((n=0; n<100; n++)); do
    if [[ -f "$run_root/child.pid" ]]; then break; fi
    sleep 0.01
  done
  test -f "$run_root/child.pid"
  kill -0 -- "-$soak_pid"
  case "$mode" in
    failure) exit 17 ;;
    interrupt) kill -INT "$$"; exit 99 ;;
    terminate) kill -TERM "$$"; exit 99 ;;
    stubborn) exit 23 ;;
    explicit) stop_soak; test -z "$soak_pid"; exit 0 ;;
  esac
}

if [[ "${1-}" = internal ]]; then scenario "$2"; exit; fi

# Unrelated background work must remain untouched by every cleanup scenario.
sleep 60 &
unrelated_pid=$!
trap 'kill "$unrelated_pid" 2>/dev/null || true; wait "$unrelated_pid" 2>/dev/null || true' EXIT
for mode in failure interrupt terminate stubborn explicit; do
  status=0
  bash "$0" internal "$mode" "$test_root" >"$test_root/$mode.log" 2>&1 || status=$?
  case "$mode" in
    failure) test "$status" = 17 ;;
    interrupt) test "$status" = 130 ;;
    terminate) test "$status" = 143 ;;
    stubborn) test "$status" = 23 ;;
    explicit) test "$status" = 0 ;;
  esac
  group_pid=$(<"$test_root/$mode/group.pid")
  child_pid=$(<"$test_root/$mode/child.pid")
  # Reparenting/reaping may lag the delivered signal briefly on the host.
  for ((n=0; n<100; n++)); do
    if ! kill -0 -- "-$group_pid" 2>/dev/null && ! kill -0 "$child_pid" 2>/dev/null; then break; fi
    sleep 0.01
  done
  if kill -0 -- "-$group_pid" 2>/dev/null; then exit 1; fi
  if kill -0 "$child_pid" 2>/dev/null; then exit 1; fi
  kill -0 "$unrelated_pid"
  test "$(wc -l <"$test_root/$mode/docker.calls" | tr -d ' ')" = 3
  grep -qx 'stop --time 10 owned-server' "$test_root/$mode/docker.calls"
  grep -qx 'stop --time 10 owned-auditor' "$test_root/$mode/docker.calls"
  grep -qx 'stop --time 10 owned-builder' "$test_root/$mode/docker.calls"
  printf 'PASS soak cleanup: %s\n' "$mode"
done
printf 'Cleanup test evidence retained: %s\n' "$test_root"
