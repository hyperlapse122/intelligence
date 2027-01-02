#!/bin/sh
set -eu
prefix=${1:?Supply a new absolute installation directory}
case "$prefix" in /*) ;; *) exit 2;; esac
case "$prefix" in *[!A-Za-z0-9_./-]*) exit 2;; esac
cd "$(dirname "$0")/../../../.."
if [ -z "${LIFE_HOST:-}" ]; then
    cargo build --locked --release -p intelligence-life-host
    LIFE_HOST="${CARGO_TARGET_DIR:-target}/release/life_host"
fi
test -x "$LIFE_HOST"
mkdir -m 755 "$prefix"
dest="$prefix/deploy/sources"
mkdir -p "$dest/apple" "$prefix/bin" "$prefix/systemd"
mkdir -p "$dest/workspace"
install -m 755 "$LIFE_HOST" "$prefix/bin/life_host"
units="$PWD/apps/orbit/legacy/deploy"
cd apps/orbit/legacy
install -m 644 workspace/index.html workspace/*.js workspace/style.css "$dest/workspace/"
for file in *.py *.md requirements.txt; do
    case "$file" in test_*) continue;; esac
    install -m 644 "$file" "$dest/"
done
install -m 644 apple/Notes.js "$dest/apple/"
for unit in life@.service life@.timer; do
    sed "s|/srv/brain|$prefix|g" "$units/$unit" > "$prefix/systemd/$unit"
done
if command -v uv >/dev/null; then
    uv venv "$prefix/venv"
    uv pip install --python "$prefix/venv/bin/python" -r requirements.txt
else
    python3 -m venv "$prefix/venv"
    "$prefix/venv/bin/python" -m pip install -r requirements.txt
fi
