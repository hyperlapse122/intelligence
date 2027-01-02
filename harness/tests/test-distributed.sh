#!/usr/bin/env bash
# Test Rust workers against a disposable, loopback-only database.
set -euo pipefail
cd "$(dirname "$0")/.."
name="jobs-test-$$"
image="intelligence-jobs:$name"
network=$(docker network create "$name")
cleanup() {
    docker rm -f "$name-owner" "$name-replacement" "$name-db" >/dev/null 2>&1 || true
    docker network rm "$network" >/dev/null 2>&1 || true
    docker image rm "$image" >/dev/null 2>&1 || true
}
trap cleanup EXIT
docker build -q -f deploy/jobs.Dockerfile -t "$image" ..
docker run -d --name "$name-db" --network "$network" --network-alias db     -e POSTGRES_PASSWORD=fixture -p 127.0.0.1::5432 pgvector/pgvector:0.8.1-pg17 >/dev/null
deadline=$((SECONDS+45))
until docker exec "$name-db" pg_isready -h 127.0.0.1 -U postgres >/dev/null; do
    (( SECONDS < deadline )) || exit 1
done
port=$(docker port "$name-db" 5432/tcp | cut -d: -f2)
TEST_DATABASE_URL="postgres://postgres:fixture@127.0.0.1:$port/postgres" cargo test --locked -p intelligence-jobs
TEST_NAME="$name" TEST_IMAGE="$image" node --test "$@" tests/distributed-tests.mjs
