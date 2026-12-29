#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
target="${1:-macos}"
mode="${2:-release}"
opts=(-p spoke-bridge --locked)
if [ "${SPOKE_CALLBACK_PROBE:-0}" = 1 ]; then
  case "$target" in
    ios|simulator|android) ;;
    *) echo "The callback check is for mobile builds." >&2; exit 2 ;;
  esac
  if [ "${SPOKE_BENCHMARK:-0}" != 0 ] || [ "${SPOKE_DISTRIBUTION:-0}" != 0 ]; then
    echo "The callback check cannot be part of a benchmark or distribution." >&2
    exit 2
  fi
  opts+=(--features spoke-bridge/callback-probe --target-dir "$PWD/target/probe-rust")
fi
if [ "$target" = android-emulator ] && {
    [ "${SPOKE_BENCHMARK:-0}" != 0 ] || [ "${SPOKE_DISTRIBUTION:-0}" != 0 ]
}; then
  echo "The emulator engine is for instrumentation tests only." >&2
  exit 2
fi
if [ "${SPOKE_BENCHMARK:-0}" = 1 ]; then
  opts+=(--features spoke-bridge/benchmark)
  # Never replace libraries linked into normal client builds.
  case "$target" in
    macos|ios|simulator|android|windows) opts+=(--target-dir "$PWD/target/benchmark-rust") ;;
  esac
fi
case "$mode" in
  release)
    opts+=(--release)
    # Panic locations in dependencies can otherwise expose the builder's home
    # directory in distributed binaries. Preserve spaces in checkout names.
    flags=()
    if [ -n "${CARGO_ENCODED_RUSTFLAGS:-}" ]; then
      IFS=$'\x1f' read -r -a flags <<< "$CARGO_ENCODED_RUSTFLAGS"
    elif [ -n "${RUSTFLAGS:-}" ]; then
      read -r -a flags <<< "$RUSTFLAGS"
    fi
    flags+=("--remap-path-prefix=$HOME=/home/build" "--remap-path-prefix=$PWD=/source")
    case "$target" in
      android|android-emulator) flags+=("-Clink-arg=-Wl,-z,max-page-size=16384") ;;
    esac
    CARGO_ENCODED_RUSTFLAGS="$(IFS=$'\x1f'; echo "${flags[*]}")"
    export CARGO_ENCODED_RUSTFLAGS
    ;;
  debug) ;;
  *) echo "Use debug or release" >&2; exit 2 ;;
esac
case "$target" in
  macos) MACOSX_DEPLOYMENT_TARGET=14.0 cargo build "${opts[@]}" -p spoke-handoff ;;
  simulator) IPHONEOS_DEPLOYMENT_TARGET=17.0 cargo build "${opts[@]}" --target aarch64-apple-ios-sim ;;
  ios) IPHONEOS_DEPLOYMENT_TARGET=17.0 cargo build "${opts[@]}" --target aarch64-apple-ios ;;
  windows)
    export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
    export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc
    export AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar
    cargo build "${opts[@]}" --target x86_64-pc-windows-gnu -p spoke-handoff ;;
  android|android-emulator)
    export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-${ANDROID_HOME:?Set ANDROID_HOME}/ndk/28.2.13676358}"
    export ANDROID_NDK_ROOT="$ANDROID_NDK_HOME"
    case "$(uname -s)" in
      Darwin) platform=darwin-x86_64 ;;
      Linux) platform=linux-x86_64 ;;
      *) echo "Run the Android build on macOS or Linux" >&2; exit 2 ;;
    esac
    bin="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$platform/bin"
    if [ ! -x "$bin/clang" ]; then
      echo "Install the Android NDK or set ANDROID_NDK_HOME to its root." >&2
      exit 2
    fi
    export PATH="$bin:$PATH"
    export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384"
    abi=arm64-v8a
    arch=aarch64
    if [ "$target" = android-emulator ]; then abi=x86_64; arch=x86_64; fi
    # OpenSSL embeds CC in its version string. Resolve clang from the NDK
    # above without embedding the SDK owner's home directory in libspoke.
    cc="env.CC_$arch-linux-android"
    cargo ndk -t "$abi" -P 28 build "${opts[@]}" \
      --config "$cc.value=\"clang\"" --config "$cc.force=true" ;;
  *) echo "Target must be macos, simulator, ios, windows, android or android-emulator" >&2; exit 2 ;;
esac
