#!/usr/bin/env bash
set -euo pipefail
cd -P "$(dirname "$0")/.."

usage() { echo "Usage: scripts/run-macos.sh [--build-only]"; }
fail() { echo "$*" >&2; exit 1; }

build_only=0
for arg in "$@"; do
  case "$arg" in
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
  running=$(ps -ww -U "$(id -u)" -o comm=) || fail "Could not check whether Spoke is running."
  # The iPhone simulator also has a process called Spoke.
  while IFS= read -r executable; do
    case "$executable" in
      */Spoke.app/Contents/MacOS/Spoke)
        if [[ $build_only == 0 || "$executable" == "$app/Contents/MacOS/Spoke" ]]; then
          fail "Quit Spoke before continuing."
        fi ;;
    esac
  done <<< "$running"
}

unset SPOKE_BENCHMARK SPOKE_CALLBACK_PROBE SPOKE_DISTRIBUTION SPOKE_APPLE_SPEC CARGO_TARGET_DIR
if [[ -n "${SPOKE_GOOGLE_CLIENT_ID:-}${SPOKE_MICROSOFT_CLIENT_ID:-}" ]]; then
  export SPOKE_APPLE_SPEC=registered.yml
fi
python3 scripts/apple_registration.py macos Release
export SPOKE_RUST_PROFILE=release
derived=apple-Release
app="$PWD/target/$derived/Build/Products/Release/Spoke.app"

# Only one launcher may check the running app and hand off to Launch Services.
if [[ $build_only == 0 ]]; then
  user_temp="$(getconf DARWIN_USER_TEMP_DIR)"
  exec 9>>"${user_temp%/}/org.spoke.mail.launch.lock"
  /usr/bin/lockf -s -t 0 9 || fail "Spoke is already starting."
fi

require_quit
scripts/build-rust.sh macos release >&2 9>&-
require_quit
scripts/build-apple.sh macos Release >&2 9>&-
[[ -x "$app/Contents/MacOS/Spoke" ]] || fail "Missing executable in $app"
if [[ $build_only == 1 ]]; then
  printf '%s\n' "$app"
else
  require_quit
  open "$app"
fi
