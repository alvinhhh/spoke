#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../native/apple"
platform="${1:-macos}"
config="${2:-Release}"
spec="${SPOKE_APPLE_SPEC:-project.yml}"
# scripts/build-apple.sh {test|test-simulator} Debug [TestClass[/testMethod] ...]
case "$platform" in
  test) test_target=SpokeTests ;;
  test-simulator) test_target=SpokeMobileTests ;;
  *) test_target= ;;
esac
for selector in "${@:3}"; do
  if [[ -z "$test_target" || ! "$selector" =~ ^[[:alnum:]_]+(/[[:alnum:]_]+)?$ ]]; then
    echo "Use test or test-simulator with a configuration and optional TestClass[/testMethod] arguments." >&2
    exit 2
  fi
done
python3 ../../scripts/apple_registration.py "$platform" "$config"
archive="${SPOKE_ARCHIVE_PATH:-}"
sign="${SPOKE_SIGN_ARCHIVE:-0}"
provision="${SPOKE_ALLOW_PROVISIONING:-0}"
if [[ -n "$archive" ]]; then
  if [[ "${SPOKE_DISTRIBUTION:-0}" != 1 || "$archive" != /*.xcarchive ||
        -e "$archive" || -L "$archive" ]]; then
    echo "Set SPOKE_DISTRIBUTION=1 and choose a new absolute .xcarchive path." >&2
    exit 2
  fi
  case "$sign:$provision" in
    0:0|1:0|1:1) ;;
    *) echo "Provisioning requires a signed archive. Signing switches must be 0 or 1." >&2; exit 2 ;;
  esac
elif [[ "$sign" != 0 || "$provision" != 0 ]]; then
  echo "Set SPOKE_ARCHIVE_PATH to sign an archive." >&2
  exit 2
fi
project_spec="$spec"
if [[ "$platform" = macos && "$spec" = registered.yml && "${SPOKE_DISTRIBUTION:-0}" = 0 && -n "${SPOKE_MICROSOFT_CLIENT_ID:-}" ]]; then
  if ! command -v dotnet >/dev/null; then
    echo "Install the .NET 11 SDK for Microsoft sign-in on a locally signed Mac." >&2
    exit 2
  fi
  dotnet publish LocalSignIn/SpokeSignIn.csproj -c Release -p:RestoreLockedMode=true
  python3 LocalSignIn/notices.py
  project_spec=registered-local.yml
fi
if [ "$platform" = test-simulator ]; then
  if [ "$config" != Debug ] || [ "$spec" != project.yml ] || [ "${SPOKE_BENCHMARK:-0}" != 0 ]; then
    echo "iPhone tests use the Debug development project without benchmarks." >&2
    exit 2
  fi
  if [[ ! "${SPOKE_SIMULATOR_ID:-}" =~ ^[[:xdigit:]]{8}(-[[:xdigit:]]{4}){3}-[[:xdigit:]]{12}$ ]]; then
    echo "Set SPOKE_SIMULATOR_ID to an iPhone simulator UUID." >&2
    exit 2
  fi
fi
# Xcode links a fixed path. A direct Cargo build may have put a different
# minimum OS or feature set there. Cargo reuses matching dependencies.
case "$platform" in
  test|macos) rust_target=macos ;;
  test-simulator|simulator) rust_target=simulator ;;
  ios) rust_target=ios ;;
  *) echo "Use macos, ios, simulator, test or test-simulator." >&2; exit 2 ;;
esac
CARGO_TARGET_DIR="$(cd ../.. && pwd)/target" \
  ../../scripts/build-rust.sh "$rust_target" "${SPOKE_RUST_PROFILE:-release}"
if [[ -n "$test_target" && "$config" = Debug && "$spec" = project.yml ]]; then
  # XcodeGen tracks spec and source changes. Also check the outputs because
  # registered.yml and direct XcodeGen runs can replace the same project.
  cache=../../target/apple-xcodegen.cache
  project_checksums() {
    shasum -a 256 "$cache" Spoke.xcodeproj/project.pbxproj Spoke.xcodeproj/xcshareddata/xcschemes/*.xcscheme
  }
  if ! project_checksums 2>/dev/null | cmp -s - "$cache.sha256"; then
    rm -f "$cache"
  fi
  xcodegen generate --spec "$spec" --use-cache --cache-path "$cache"
  if [ -f "$cache" ]; then
    project_checksums > "$cache.sha256"
  fi
else
  xcodegen generate --spec "$project_spec"
fi
derived="../../target/apple-$config"
if [ "$platform" = test ]; then
  derived="../../target/apple-mac-tests-$config"
fi
if [ "$platform" = test-simulator ]; then
  derived="../../target/apple-mobile-tests-$config"
fi
if [ "${SPOKE_BENCHMARK:-0}" = 1 ]; then
  derived="../../target/apple-benchmark-$config"
fi
if [ "${SPOKE_CALLBACK_PROBE:-0}" = 1 ]; then
  derived="../../target/apple-probe-$config"
fi
args=(-project Spoke.xcodeproj -derivedDataPath "$derived" -configuration "$config" -jobs "${SPOKE_BUILD_JOBS:-2}" SPOKE_RUST_PROFILE="${SPOKE_RUST_PROFILE:-release}")
# Keep hosted test names in the log even if the test host stops responding.
if [[ -z "$test_target" || "${GITHUB_ACTIONS:-}" != true || "$spec" != project.yml ]]; then
  args+=(-quiet)
fi
if [ "${SPOKE_BENCHMARK:-0}" = 1 ]; then
  lib="../../target/benchmark-rust"
  case "$platform" in
    simulator) lib="$lib/aarch64-apple-ios-sim" ;;
    ios) lib="$lib/aarch64-apple-ios" ;;
  esac
  lib="$lib/${SPOKE_RUST_PROFILE:-release}/libspoke.a"
  test -s "$lib" || { echo "Build the benchmark Rust library first" >&2; exit 1; }
  fixture=$(cd ../.. && shasum -a 256 crates/{mail-fixture/src/lib.rs,core/src/benchmark.rs,store/src/{schema.sql,mail.rs}} | shasum -a 256 | cut -d' ' -f1)
  build=$({ find Spoke -name '*.swift' -print | LC_ALL=C sort | while read -r file; do shasum -a 256 "$file"; done
            shasum -a 256 "$lib" "$spec" Info.plist; } | shasum -a 256 | cut -d' ' -f1)
  args+=("SPOKE_BENCHMARK_BUILD=$build" "SPOKE_BENCHMARK_FIXTURE=$fixture")
  args+=("SWIFT_ACTIVE_COMPILATION_CONDITIONS=\$(inherited) SPOKE_DEVELOPMENT SPOKE_BENCHMARK" PRODUCT_BUNDLE_IDENTIFIER=org.spoke.benchmark "SPOKE_RUST_ROOT=\$(SRCROOT)/../../target/benchmark-rust")
fi
if [ "${SPOKE_CALLBACK_PROBE:-0}" = 1 ]; then
  args+=("SWIFT_ACTIVE_COMPILATION_CONDITIONS=\$(inherited) SPOKE_CALLBACK_PROBE"
         PRODUCT_BUNDLE_IDENTIFIER=org.spoke.mail.probe INFOPLIST_FILE=CallbackInfo.plist "SPOKE_RUST_ROOT=\$(SRCROOT)/../../target/probe-rust")
fi
if [ "$platform" = test-simulator ]; then
  args+=("SWIFT_ACTIVE_COMPILATION_CONDITIONS=\$(inherited) SPOKE_TEST_HOST")
fi
if [ -n "$test_target" ]; then
  if [ "${GITHUB_ACTIONS:-}" = true ]; then
    # Identify a stalled test before CI has to stop the entire job.
    args+=(-test-timeouts-enabled YES -default-test-execution-time-allowance 120 -maximum-test-execution-time-allowance 300)
  fi
  for selector in "${@:3}"; do
    args+=("-only-testing:$test_target/$selector")
  done
fi
if [ "$spec" = registered.yml ]; then
  if [[ "$platform" = macos && "${SPOKE_DISTRIBUTION:-0}" = 0 ]]; then
    args+=("SWIFT_ACTIVE_COMPILATION_CONDITIONS=\$(inherited) SPOKE_LOCAL_MAC")
  fi
  resolved=Spoke.xcodeproj/project.xcworkspace/xcshareddata/swiftpm
  mkdir -p "$resolved"
  cp Package.resolved "$resolved/"
  args+=(-disableAutomaticPackageResolution -onlyUsePackageVersionsFromResolvedFile)
  for setting in SPOKE_GOOGLE_CLIENT_ID SPOKE_GOOGLE_REVERSE_ID SPOKE_MICROSOFT_CLIENT_ID DEVELOPMENT_TEAM; do
    if [ -n "${!setting:-}" ]; then args+=("$setting=${!setting}"); fi
  done
fi
if [[ -n "$archive" ]]; then
  # Limit signing settings to Spoke. SDK targets have their own signing rules.
  args+=(-archivePath "$archive" "DEBUG_INFORMATION_FORMAT=dwarf-with-dsym")
  if [[ "$platform" = macos ]]; then
    args+=(-scheme SpokeMac -destination 'generic/platform=macOS')
  else
    args+=(-scheme SpokeMobile -destination 'generic/platform=iOS')
  fi
  if [[ "$sign" = 1 ]]; then
    args+=(SPOKE_SIGNING_ENTITLEMENTS=Spoke.entitlements "CODE_SIGN_IDENTITY=Apple Development")
    if [[ "$provision" = 1 ]]; then args+=(-allowProvisioningUpdates); fi
  else
    args+=(CODE_SIGNING_ALLOWED=NO)
  fi
  xcodebuild "${args[@]}" archive
  app="$archive/Products/Applications/Spoke.app"
else
  case "$platform" in
    macos) xcodebuild "${args[@]}" -scheme SpokeMac -destination 'platform=macOS,arch=arm64' build ;;
    simulator) xcodebuild "${args[@]}" -scheme SpokeMobile -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' build ;;
    ios) xcodebuild "${args[@]}" -scheme SpokeMobile -sdk iphoneos -destination 'generic/platform=iOS' CODE_SIGNING_ALLOWED=NO build ;;
    test) xcodebuild "${args[@]}" -scheme SpokeTest -destination 'platform=macOS,arch=arm64' test ;;
    test-simulator)
      xcodebuild "${args[@]}" -scheme SpokeMobileTest -sdk iphonesimulator \
        -destination "platform=iOS Simulator,id=$SPOKE_SIMULATOR_ID" -parallel-testing-enabled NO \
        SPOKE_MOBILE_IDENTIFIER=org.spoke.mail.testhost test ;;
    *) echo "Expected macos, simulator, ios, test or test-simulator" >&2; exit 2 ;;
  esac
fi

if [ "$spec" = registered.yml ] && [ "$platform" != test ]; then
  case "$platform" in
    macos) suffix= ;;
    simulator) suffix=-iphonesimulator ;;
    ios) suffix=-iphoneos ;;
  esac
  if [[ -z "$archive" ]]; then app="$derived/Build/Products/$config$suffix/Spoke.app"; fi
  python3 ../../scripts/apple_registration.py "$platform" "$config" "$app"
  python3 ../../scripts/check_msal.py "$derived/SourcePackages" --platform "$platform" --app "$app"
  if [[ -n "$archive" ]]; then
    python3 ../../scripts/apple_symbols.py "$platform" "$archive" \
      ${SPOKE_MSAL_SYMBOLS:+--source "$SPOKE_MSAL_SYMBOLS"}
  fi
fi
