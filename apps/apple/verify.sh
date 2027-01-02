#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")"
build=$(mktemp -d "${TMPDIR:-/tmp}/orbit.XXXXXXXX")
trap 'rm -rf "$build"' EXIT
xcodegen generate
for target in OrbitMac OrbitIOS; do
    if [[ $target = OrbitMac ]]; then dest='platform=macOS'; else dest='generic/platform=iOS Simulator'; fi
    xcodebuild -project Orbit.xcodeproj -scheme "$target" -destination "$dest" -derivedDataPath "$build/DD" CODE_SIGNING_ALLOWED=NO build
done
xcrun swiftc -module-cache-path "$build/cache" Orbit/Client.swift Orbit/Offline.swift Orbit/HealthRecords.swift Checks.swift -o "$build/checks"
"$build/checks"
