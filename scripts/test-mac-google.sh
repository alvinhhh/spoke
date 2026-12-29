#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/../native/apple"
xcodegen generate --spec registered.yml
packages=Spoke.xcodeproj/project.xcworkspace/xcshareddata/swiftpm
mkdir -p "$packages"
cp Package.resolved "$packages/"
derived="$PWD/../../target/apple-Debug"
xcodebuild -project Spoke.xcodeproj -scheme MacGoogleChecks -configuration Debug \
    -derivedDataPath "$derived" -destination "platform=macOS,arch=$(uname -m)" \
    -onlyUsePackageVersionsFromResolvedFile -disableAutomaticPackageResolution build

# Run the callback and refresh tests with no network, persistent files or Keychain.
profile='(version 1)(allow default)(deny network*)(deny file-write*)(allow file-write* (literal "/dev/null"))(deny mach-lookup (global-name "com.apple.securityd") (global-name "com.apple.securityd.xpc"))'
/usr/bin/sandbox-exec -p "$profile" "$derived/Build/Products/Debug/MacGoogleChecks"
