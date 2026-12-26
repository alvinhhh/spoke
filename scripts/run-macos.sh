#!/usr/bin/env bash
set -euo pipefail
cd -P "$(dirname "$0")/.."

usage() { echo "Usage: scripts/run-macos.sh [--sample] [--build-only]"; }
fail() { echo "$*" >&2; exit 1; }

export SPOKE_SAMPLE=0
build_only=0
for arg in "$@"; do
  case "$arg" in
    --sample) SPOKE_SAMPLE=1 ;;
    --build-only) build_only=1 ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
  esac
done

[[ $(uname -s) == Darwin && $(uname -m) == arm64 ]] || fail "Run this in a native terminal on an Apple silicon Mac."
export PATH="$HOME/.cargo/bin:$PATH"
command -v cargo >/dev/null || fail "Install Rust with rustup to provide cargo."
command -v xcodegen >/dev/null || fail "Install XcodeGen (brew install xcodegen)."
command -v python3 >/dev/null || fail "Install Python 3 for the Apple build checks."
xcodebuild -version >/dev/null 2>&1 || fail "Install Xcode and select its command line tools in Xcode Settings > Locations."

require_quit() {
  local running
  running=$(ps -U "$(id -u)" -o comm=) || fail "Could not check whether Spoke is running."
  # The iPhone simulator also has a process called Spoke.
  while IFS= read -r executable; do
    case "$executable" in
      */Spoke.app/Contents/MacOS/Spoke)
        if [[ $build_only == 0 || "$executable" == "$app/Contents/MacOS/Spoke" ]]; then
          fail "Quit Spoke before continuing. Quitting discards temporary sample drafts."
        fi ;;
    esac
  done <<< "$running"
}

# Keep both development builds on the same optimized engine.
unset SPOKE_BENCHMARK SPOKE_CALLBACK_PROBE SPOKE_DISTRIBUTION SPOKE_APPLE_SPEC CARGO_TARGET_DIR
unset SPOKE_GOOGLE_CLIENT_ID SPOKE_GOOGLE_REVERSE_ID SPOKE_MICROSOFT_CLIENT_ID
export SPOKE_RUST_PROFILE=release
derived=apple-Release
if [[ $SPOKE_SAMPLE == 1 ]]; then derived=apple-sample-Release; fi
app="$PWD/target/$derived/Build/Products/Release/Spoke.app"

require_quit
scripts/build-rust.sh macos release >&2
require_quit
scripts/build-apple.sh macos Release >&2
[[ -x "$app/Contents/MacOS/Spoke" ]] || fail "Missing executable in $app"
if [[ $build_only == 1 ]]; then
  printf '%s\n' "$app"
else
  require_quit
  open "$app"
fi
