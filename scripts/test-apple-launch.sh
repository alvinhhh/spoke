#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT

compile() {
  xcrun swiftc -warnings-as-errors -swift-version 5 -target arm64-apple-macos14 -parse-as-library \
    "$@" native/apple/Spoke/Identity/KeyVault.swift \
    native/apple/Smoke/LaunchIsolation.swift -o "$out/launch"
}

compile -D SPOKE_DEVELOPMENT
"$out/launch"
"$out/launch" --sample
"$out/launch" --fresh-sample
for flag in SPOKE_BENCHMARK SPOKE_TEST_HOST; do
  compile -D SPOKE_DEVELOPMENT -D "$flag"
  "$out/launch"
done

# Neither probe touches a credential. Compare an ad hoc registered app
# with the store required by the signed distribution build.
compile -D SPOKE_LOCAL_MAC
"$out/launch"
"$out/launch" --sample
compile
"$out/launch"
"$out/launch" --sample
