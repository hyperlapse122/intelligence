#!/usr/bin/env bash
# Builds the Rust library for this machine, writes its Swift bindings and tests them.
# Arguments go to `swift test`.
set -euo pipefail
cd "$(dirname "$0")"
target="${CARGO_TARGET_DIR:-$PWD/../../../target}/debug"
cargo build --locked -p probe-uniffi -p probe-bindgen
rm -rf Generated
mkdir -p Generated/probe_notesFFI Generated/ProbeNotes
"$target/probe-bindgen" generate "$target/libprobe_uniffi.a" --crate probe_notes --language swift --no-format --out-dir Generated
mv Generated/probe_notes.swift Generated/ProbeNotes
mv Generated/probe_notesFFI.h Generated/probe_notesFFI
mv Generated/probe_notesFFI.modulemap Generated/probe_notesFFI/module.modulemap
# Alone in its folder, because a linker would prefer the dynamic library next to it.
cp "$target/libprobe_uniffi.a" Generated
swift test -Xlinker "-L$PWD/Generated" "$@"
