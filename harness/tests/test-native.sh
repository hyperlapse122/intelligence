#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
export TEST_NATIVE_BIN="${CARGO_TARGET_DIR:-target}/debug/intelligence-native"
export TEST_JOBS_BIN="${CARGO_TARGET_DIR:-target}/debug/intelligence-jobs"
container=$(docker run --rm -d --name "native-test-$$" -e POSTGRES_PASSWORD=fixture -p 127.0.0.1::5432 pgvector/pgvector:0.8.1-pg17)
trap 'docker stop "$container" >/dev/null' EXIT
port=$(docker port "$container" 5432/tcp | cut -d: -f2)
export TEST_DATABASE_URL="postgres://postgres:fixture@127.0.0.1:$port/postgres"
deadline=$((SECONDS + 45))
until docker exec "$container" pg_isready -h 127.0.0.1 -U postgres >/dev/null; do
    if ((SECONDS >= deadline)); then
        docker logs "$container"
        exit 1
    fi
done
TEST_CONTAINER="$container" node --test "$@" tests/native-tests.mjs
