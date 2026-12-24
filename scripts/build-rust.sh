#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
target="${1:-macos}"
mode="${2:-release}"
opts=(-p spoke-bridge)
case "$mode" in
  release) opts+=(--release) ;;
  debug) ;;
  *) echo "Use debug or release" >&2; exit 2 ;;
esac
case "$target" in
  macos) MACOSX_DEPLOYMENT_TARGET=14.0 cargo build "${opts[@]}" ;;
  simulator) IPHONEOS_DEPLOYMENT_TARGET=17.0 cargo build "${opts[@]}" --target aarch64-apple-ios-sim ;;
  ios) IPHONEOS_DEPLOYMENT_TARGET=17.0 cargo build "${opts[@]}" --target aarch64-apple-ios ;;
  windows)
    export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
    export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc
    export AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar
    cargo build "${opts[@]}" --target x86_64-pc-windows-gnu ;;
  android)
    export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-${ANDROID_HOME:?Set ANDROID_HOME}/ndk/28.2.13676358}"
    export ANDROID_NDK_ROOT="$ANDROID_NDK_HOME"
    case "$(uname -s)" in
      Darwin) platform=darwin-x86_64 ;;
      Linux) platform=linux-x86_64 ;;
      *) echo "Run the Android build on macOS or Linux" >&2; exit 2 ;;
    esac
    export PATH="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$platform/bin:$PATH"
    export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"
    cargo ndk -t arm64-v8a -P 28 build "${opts[@]}" ;;
  *) echo "Target must be macos, simulator, ios, windows or android" >&2; exit 2 ;;
esac
