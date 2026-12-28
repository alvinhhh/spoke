#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
project=native/apple/LocalSignIn
out=target/local-signin
dotnet publish "$project/SpokeSignIn.csproj" -c Release -p:RestoreLockedMode=true
dotnet publish "$project/Tests/SpokeSignIn.Tests.csproj" -c Release -p:RestoreLockedMode=true
python3 "$project/notices.py"
xcrun swiftc -warnings-as-errors -swift-version 5 -target arm64-apple-macos14 -parse-as-library \
  -D SPOKE_LOCAL_MAC native/apple/Spoke/Identity/{KeyVault,NativeIdentity,LocalMicrosoft}.swift \
  "$project/Tests/Interop.swift" -o "$out/interop"

# Foundation opens /dev/null for the helper's discarded diagnostics.
profile='(version 1)(allow default)(deny network*)(deny file-write*)(allow file-write* (literal "/dev/null"))(deny mach-lookup (global-name "com.apple.securityd") (global-name "com.apple.securityd.xpc"))'
/usr/bin/sandbox-exec -p "$profile" "$out/tests/publish/SpokeSignIn.Tests"
/usr/bin/sandbox-exec -p "$profile" "$out/interop" "${1:-$out/publish/SpokeSignIn}"
