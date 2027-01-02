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
args=(--network "$network" --read-only --cap-drop ALL
    -e JOB_DATABASE_URL=postgres://postgres:fixture@db/postgres -e JOB_TENANT=a
    -e JOB_TOKEN=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa -e JOB_ENDPOINT=http://127.0.0.1:8080
    -e JOB_DAILY_MICROS=1000 -e JOB_CALL_MICROS=10 -e JOB_MODE=conversations)
docker run -d --name "$name-owner" "${args[@]}" "$image" >/dev/null
deadline=$((SECONDS+30))
until docker exec "$name-db" psql -U postgres -tAc "SELECT to_regclass('agent_jobs.turns') IS NOT NULL" | grep -qx t; do
    if (( SECONDS >= deadline )) || [[ $(docker inspect -f '{{.State.Running}}' "$name-owner") != true ]]; then
        docker logs "$name-owner"
        exit 1
    fi
done
docker kill "$name-owner" >/dev/null
docker run -d --name "$name-replacement" "${args[@]}" "$image" >/dev/null
deadline=$((SECONDS+30))
until [[ $(docker inspect -f '{{.State.Running}}' "$name-replacement") == true ]] &&     docker exec "$name-db" psql -U postgres -tAc "SELECT count(*) FROM agent_jobs.conversation_owner" | grep -qx 1; do
    if (( SECONDS >= deadline )); then
        docker logs "$name-replacement"
        exit 1
    fi
done
docker stop -t 15 "$name-replacement" >/dev/null
echo "Rust jobs and conversation worker recovery passed"
