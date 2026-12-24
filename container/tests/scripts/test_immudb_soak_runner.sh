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

# Static check: every `docker run` and `docker create` in the fixture runners
# must pass --user. The keys and data they bind-mount are 0600/0700 files of the
# invoking user, which the image's own uid cannot open on rootful Linux Docker,
# and a root container would leave root-owned files behind. Comments are ignored
# and backslash-continued lines are joined into one command first.
docker_runs() {
  grep -v '^[[:space:]]*#' "$1" \
    | awk '{ if (sub(/\\$/, "")) { printf "%s ", $0 } else { print } }' \
    | grep -E '(^|[[:space:];&|(])docker[[:space:]]+(run|create)([[:space:]]|$)' || true
}
# The static immuclient cannot resolve an arbitrary --user uid without $USER.
if ! docker_runs "$runner" | grep '/tools/immuclient audit-mode' | grep -q -- '-e USER='; then
  printf 'FAIL the auditor container must set USER alongside --user\n' >&2
  exit 1
fi
check_docker_user() {
  local script=$1 runs count
  runs=$(docker_runs "$script")
  count=$(grep -c . <<<"$runs" || true)
  if [[ "$count" = 0 ]]; then
    printf 'FAIL no docker run/create found in %s\n' "$script" >&2
    return 1
  fi
  # -v with -q succeeds as soon as one command lacks the option.
  if grep -Evq -- '[[:space:]]--user[[:space:]=]' <<<"$runs"; then
    printf 'FAIL docker run/create without --user in %s\n' "$script" >&2
    return 1
  fi
  printf 'PASS docker --user: %s (%s docker run/create)\n' "$(basename "$script")" "$count"
}
# Self-test the checker on synthetic runners before trusting its verdicts.
user_check_root="$test_root/user-check"
mkdir -p "$user_check_root"
printf '%s\n' 'docker run -d --name x \' '  --mount "type=bind,src=/a,dst=/b" image' \
  >"$user_check_root/missing.sh"
printf '%s\n' '# docker run in a comment is ignored' 'docker run -d --name x \' \
  '  --user "$(id -u):$(id -g)" image' >"$user_check_root/present.sh"
if check_docker_user "$user_check_root/missing.sh" 2>/dev/null; then
  printf 'FAIL --user checker accepted a docker run without --user\n' >&2
  exit 1
fi
check_docker_user "$user_check_root/present.sh" >/dev/null
printf '%s\n' 'docker create --name x image' >"$user_check_root/create.sh"
if check_docker_user "$user_check_root/create.sh" 2>/dev/null; then
  printf 'FAIL --user checker accepted a docker create without --user\n' >&2
  exit 1
fi
scripts_dir=$(dirname "$runner")
for fixture_runner in run_immudb_soak.sh run_immudb_tamper.sh run_immudb_lifecycle.sh; do
  check_docker_user "$scripts_dir/$fixture_runner"
done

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
