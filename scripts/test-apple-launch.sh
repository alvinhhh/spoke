#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT

compile() {
  xcrun swiftc -warnings-as-errors -swift-version 5 -target arm64-apple-macos14 -parse-as-library \
    -D SPOKE_DEVELOPMENT "$@" native/apple/Spoke/Identity/KeyVault.swift \
    native/apple/Smoke/LaunchIsolation.swift -o "$out/launch"
}

compile
"$out/launch"
"$out/launch" --sample
"$out/launch" --fresh-sample
for flag in SPOKE_SAMPLE SPOKE_BENCHMARK SPOKE_TEST_HOST; do
  compile -D "$flag"
  "$out/launch"
done
