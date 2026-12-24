#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../native/apple"
platform="${1:-macos}"
config="${2:-Release}"
spec="${SPOKE_APPLE_SPEC:-project.yml}"
xcodegen generate --spec "$spec"
args=(-project Spoke.xcodeproj -derivedDataPath "../../target/apple-$config" -configuration "$config" -quiet)
case "$platform" in
  macos) xcodebuild "${args[@]}" -scheme SpokeMac -destination 'platform=macOS,arch=arm64' build ;;
  simulator) xcodebuild "${args[@]}" -scheme SpokeMobile -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' build ;;
  ios) xcodebuild "${args[@]}" -scheme SpokeMobile -sdk iphoneos -destination 'generic/platform=iOS' CODE_SIGNING_ALLOWED=NO build ;;
  test) xcodebuild "${args[@]}" -scheme SpokeTest -destination 'platform=macOS,arch=arm64' test ;;
  *) echo "Expected macos, simulator, ios or test" >&2; exit 2 ;;
esac
