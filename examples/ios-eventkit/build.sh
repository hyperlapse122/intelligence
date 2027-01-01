#!/bin/sh
set -eu
cd "$(dirname "$0")"
out=${1:?Supply an absolute path for a new build directory}
case "$out" in /*) ;; *) exit 2;; esac
mkdir "$out"
mkdir "$out/EKProbe.app"
cp Info.plist "$out/EKProbe.app/"
xcrun --sdk iphonesimulator swiftc -swift-version 6 -target arm64-apple-ios17.0-simulator \
  -module-cache-path "$out/cache" Host.swift ../../packages/IntelligenceApple/Sources/IntelligenceApple/*.swift \
  -o "$out/EKProbe.app/EKProbe"
codesign -s - "$out/EKProbe.app"
