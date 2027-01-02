#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/.."
mode="${1:-debug}"
lib="$PWD/target/$mode"
mkdir -p "$lib"
xcrun swiftc -D SPOKE_TEST_HOST -swift-version 5 -target arm64-apple-macos14 -parse-as-library \
    -I crates/bridge/include -L "$lib" -lspoke -Xlinker -rpath -Xlinker "$lib" \
    native/apple/Spoke/Mail/{MailEngine,MailWindow,Models,SearchMatch}.swift \
    native/apple/Spoke/Composer/{ComposeDraft,DraftFormat,RecipientFieldState}.swift \
    native/apple/Smoke/{Recovery,Smoke}.swift -o "$lib/swift-smoke"
"$lib/swift-smoke"
