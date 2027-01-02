#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
export TEST_NATIVE_BIN="${CARGO_TARGET_DIR:-target}/debug/intelligence-native"
export TEST_JOBS_BIN="${CARGO_TARGET_DIR:-target}/debug/intelligence-jobs"
container=$(docker run --rm -d --name "native-test-$$" -e POSTGRES_PASSWORD=fixture -p 127.0.0.1::5432 pgvector/pgvector:0.8.1-pg17)
TEST_TLS=$(mktemp -d)
export TEST_TLS
trap 'docker stop "$container" >/dev/null; rm -r "$TEST_TLS"' EXIT
# The service calls models over HTTPS only. The mock gets a certificate from an authority of this run.
docker exec "$container" bash -ceu '
    mkdir /tmp/tls
    cd /tmp/tls
    new="openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -days 2"
    $new -subj "/CN=test authority" -keyout ca.key -out ca.pem -addext keyUsage=critical,keyCertSign
    $new -subj "/CN=test provider" -keyout server.key -out server.pem -CA ca.pem -CAkey ca.key \
        -addext subjectAltName=IP:127.0.0.1 -addext basicConstraints=critical,CA:FALSE
    chmod a+r server.key
' 2>/dev/null
docker cp -q "$container:/tmp/tls/." "$TEST_TLS"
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
