#!/usr/bin/env bash
# Runs the storage contract on PostgreSQL 18 and on D1 in a local workerd.
#   run.sh [postgres|d1]...   without an argument both, at the same time
# Needs docker for PostgreSQL. Needs worker-build, wasm-bindgen and wrangler for D1.
# CONTRACT_PORT (50700) and the eight ports after it must be free.
set -euo pipefail
cd "$(dirname "$0")/../.."
export CI=1 WRANGLER_SEND_METRICS=false CONTRACT_KEY
CONTRACT_KEY=$(od -An -N24 -tx1 /dev/urandom | tr -d ' \n')
port=${CONTRACT_PORT:-50700} container=${CONTRACT_CONTAINER:-platform-contract-pg}
target=${CARGO_TARGET_DIR:-$PWD/target} parts=4 d1_parts=3
run=$(mktemp -d)
worker_group=
targets=("$@")
[ $# -gt 0 ] || targets=(postgres d1)

stop_worker() {
  [ -z "$worker_group" ] || kill -KILL -- "-$worker_group" 2>/dev/null || true
  worker_group=
}
cleanup() {
  stop_worker
  docker rm -f "$container" >/dev/null 2>&1 || true
  rm -rf "$run"
}
# ready <what> <command...>: asks every 0.1 s, for at most a minute.
ready() {
  local what=$1 i
  shift
  for ((i = 0; i < 600; i++)); do
    if "$@" >/dev/null 2>&1; then return; fi
    sleep 0.1
  done
  echo "$what is not ready" >&2
  return 1
}
# together <name> <command...> -- <name> <command...> ...: fails if one fails, prints all.
together() {
  local names=() pids=() name failed=0 i command
  while [ $# -gt 0 ]; do
    name=$1 command=()
    shift
    while [ $# -gt 0 ] && [ "$1" != -- ]; do command+=("$1"); shift; done
    [ $# -eq 0 ] || shift
    "${command[@]}" >"$run/$name.log" 2>&1 &
    names+=("$name") pids+=($!)
  done
  for i in "${!pids[@]}"; do
    wait "${pids[$i]}" || failed=1
    sed "s/^/${names[$i]}: /" "$run/${names[$i]}.log"
  done
  return $failed
}
contract() { "$target/debug/platform-contract" "$@"; }

postgres() {
  local url="postgres://postgres@127.0.0.1:$port/postgres" i jobs=()
  trap 'docker rm -f "$container" >/dev/null 2>&1 || true' EXIT
  docker run -d --rm --name "$container" -p "127.0.0.1:$port:5432" --shm-size=512m \
    -e POSTGRES_HOST_AUTH_METHOD=trust postgres:18 >/dev/null
  # Over TCP: the first server of a new container listens on its socket only.
  ready PostgreSQL docker exec "$container" pg_isready -q -h 127.0.0.1 -U postgres
  for ((i = 1; i <= parts; i++)); do jobs+=("pg$i" contract postgres "$url" cases "$i/$parts" --); done
  jobs+=(pgkill contract postgres "$url" kill)
  if command -v faketime >/dev/null; then
    # The database keeps its own clock. `-f` shifts only this process.
    for offset in +45s -45s; do
      jobs+=(-- "pg$offset" faketime -f "$offset" "$target/debug/platform-contract" postgres "$url" cases)
    done
  else
    echo "faketime is missing: the cases did not run with a wrong host clock" >&2
    [ -z "${GITHUB_ACTIONS:-}" ] || return 1
  fi
  local refused failed=0
  together "${jobs[@]}" || failed=1
  # A runner that waits long enough still passes, so the server says whether it had to.
  refused=$(docker logs "$container" 2>&1 | grep -c "too many clients" || true)
  echo "PostgreSQL refused $refused connections"
  [ "$failed" -eq 0 ] && [ "$refused" -eq 0 ]
}

# start_worker <number>: each has its own ports and database.
start_worker() {
  local at=$((port + 1 + 2 * $1))
  url="http://127.0.0.1:$at"
  (cd platform/contract-worker && exec setsid wrangler dev --local --port "$at" --inspector-port $((at + 1)) \
    --persist-to "$run/d1-$1" --var "CONTRACT_KEY:$CONTRACT_KEY" --show-interactive-dev-session=false) >>"$run/worker-$1.log" 2>&1 &
  worker_group=$!
  ready workerd curl -s "$url/"
}
d1_part() {
  trap stop_worker EXIT
  start_worker "$1"
  curl -sf -X POST -H "x-contract-key: $CONTRACT_KEY" "$url/schema" >/dev/null
  if [ "$1" -gt 0 ]; then
    contract d1 "$url" cases "$1/$d1_parts"
    return
  fi
  contract d1 "$url" kill "$worker_group"
  worker_group=
  ready "the free port" bash -c "! curl -s $url/"
  start_worker "$1"
  contract d1 "$url" recover
}
d1() {
  local i jobs=()
  for ((i = 0; i <= d1_parts; i++)); do jobs+=("d1-$i" d1_part "$i" --); done
  together "${jobs[@]}"
}
build_native() { cargo build --locked -p platform-contract; }
# Its own target directory, so the two builds do not wait for one lock.
build_worker() { (cd platform/contract-worker && CARGO_TARGET_DIR="$target/contract-worker" worker-build --release -- --locked); }

trap cleanup EXIT
builds=(build-native build_native)
[[ " ${targets[*]} " != *" d1 "* ]] || builds+=(-- build-worker build_worker)
together "${builds[@]}"
jobs=()
for name in "${targets[@]}"; do jobs+=("$name" "$name" --); done
together "${jobs[@]}"
