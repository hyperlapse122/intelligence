#!/bin/sh
# Install the skills in agents.toml without refetching commits already cached.
set -eu
cd "$(dirname "$0")/.."
DOTAGENTS_REAL_GIT=$(command -v git)
export DOTAGENTS_REAL_GIT
PATH="$PWD/scripts/dotagents-git:$PATH" exec npx --yes @sentry/dotagents@3.5.0 --project install
