#!/usr/bin/env bash
# Package the direct-download Android APK. Only `sign` opens a release keystore.
# See native/android/README.md#direct-download-apk.
set -euo pipefail

usage() {
  cat >&2 <<'TEXT'
Usage:
  scripts/package-android.sh build registered|imap-pop [--with-writer] [--reuse-engine] [--offline]
  scripts/package-android.sh sign UNSIGNED_APK        registered builds, release key
  scripts/package-android.sh test-sign UNSIGNED_APK   IMAP/POP builds, discarded test key
  scripts/package-android.sh verify APK [--previous PREVIOUS_APK [--update-version VERSION]]
  scripts/package-android.sh verify-test TEST_APK

Use Python 3.11+ and set ANDROID_HOME and JAVA_HOME (JDK 21). SPOKE_ANDROID_OUTPUT replaces dist/android.

Public registration values:
  SPOKE_MICROSOFT_CLIENT_ID            Entra application ID (build; compared elsewhere if set)
  SPOKE_ANDROID_MICROSOFT_SIGNATURE    Base64 SHA-1 registered with Microsoft (same)
  SPOKE_ANDROID_GOOGLE_SHA1            SHA-1 fingerprint registered with Google (build, sign, verify)

Only for sign, all outside the repository:
  SPOKE_ANDROID_KEYSTORE               Keystore path
  SPOKE_ANDROID_KEY_ALIAS              Key alias
  SPOKE_ANDROID_KEYSTORE_PASSWORD_FILE Owner-only file with the password on one line
  SPOKE_ANDROID_KEY_PASSWORD_FILE      Only if the key has a different password
TEXT
  exit 2
}

fail() { echo "$*" >&2; exit 1; }
need() { [ -n "${!1:-}" ] || fail "Set $1."; }
absolute() { python3 -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$1"; }

# The command and its APK are resolved before changing directory.
[ $# -ge 2 ] || usage
command="$1"
subject="$2"
shift 2
previous=""
update_version=""
reuse=0
offline=0
with_writer=false
case "$command" in
  build)
    case "$subject" in registered|imap-pop) ;; *) usage ;; esac
    while [ $# -gt 0 ]; do
      case "$1" in
        --with-writer) with_writer=true ;;
        --reuse-engine) reuse=1 ;;
        --offline) offline=1 ;;
        *) usage ;;
      esac
      shift
    done ;;
  sign|test-sign|verify|verify-test)
    if [ "$command" = verify ] && [ $# -ge 2 ] && [ "$1" = "--previous" ]; then
      [ -f "$2" ] || fail "No previous APK at $2"
      previous="$(absolute "$2")"
      shift 2
      if [ $# -eq 2 ] && [ "$1" = "--update-version" ] && [ -n "$2" ]; then
        update_version="$2"
        shift 2
      fi
    fi
    [ $# -eq 0 ] || usage
    [ -f "$subject" ] || fail "No APK at $subject"
    subject="$(absolute "$subject")" ;;
  *) usage ;;
esac
python3 -c 'import sys; sys.exit(0 if sys.version_info >= (3, 11) else 1)' || fail "Use Python 3.11 or newer."
ANDROID_HOME="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}"
need ANDROID_HOME
need JAVA_HOME
output="$(absolute "${SPOKE_ANDROID_OUTPUT:-$(dirname "$0")/../dist/android}")"
cd "$(dirname "$0")/.."
root="$(pwd -P)"
tools="$ANDROID_HOME/build-tools/36.0.0"
for tool in aapt2 dexdump zipalign lib/apksigner.jar; do
  [ -f "$tools/$tool" ] || fail "Install Android build-tools 36.0.0."
done
[ -x "$JAVA_HOME/bin/java" ] || fail "JAVA_HOME has no Java."

work="$(mktemp -d "${TMPDIR:-/tmp}/spoke-package.XXXXXX")"
trap 'rm -rf "$work"' EXIT
# Keep paths and aliases out of build tools and child environments.
export -n SPOKE_ANDROID_KEYSTORE SPOKE_ANDROID_KEY_ALIAS \
  SPOKE_ANDROID_KEYSTORE_PASSWORD_FILE SPOKE_ANDROID_KEY_PASSWORD_FILE
trap 'exit 130' INT
trap 'exit 143' TERM

apksigner() { "$JAVA_HOME/bin/java" -jar "$tools/lib/apksigner.jar" "$@" </dev/null; }

# A fingerprint with or without colons, as Base64 for comparison with Microsoft's value.
fingerprint() {
  python3 -c '
import base64, re, sys
value = sys.argv[1].replace(":", "").strip()
if not re.fullmatch("[0-9A-Fa-f]{40}", value) or not int(value, 16):
    sys.exit("Expected a SHA-1 certificate fingerprint of 40 hexadecimal digits.")
print(base64.b64encode(bytes.fromhex(value)).decode())' "$1"
}

field() { # name type, from the compiled BuildConfig
  awk -v want="'$1'" '$1 == "name" { found = ($3 == want) }
    found && $1 == "value" { sub(/^[^:]*: /, ""); gsub(/^"|"$/, ""); print; exit }' "$work/config"
}

callback() { # attribute of MSAL's browser return activity
  sed -n "s|.*android:$1([^)]*)=||p" "$work/callback" | sed 's/ (Raw: .*//; s/^"//; s/"$//' | head -n 1
}

# Both APKs must identify the same registered release app. An older build can
# legitimately contain a different writer runtime, license notices and updater.
inspect_identity() { # apk [required providers]
  local apk="$1" badge identity code client google enabled address expected
  "$tools/aapt2" dump badging "$apk" > "$work/badging" || fail "Could not read the APK."
  "$tools/aapt2" dump xmltree --file AndroidManifest.xml "$apk" > "$work/manifest"
  "$tools/dexdump" "$apk" > "$work/dex" 2> "$work/dex-errors" || fail "Could not read the APK's code."
  # Strings in the code need not be valid UTF-8, which stops awk on macOS.
  LC_ALL=C awk '/Class descriptor/ { inside = /Lorg\/spoke\/mail\/BuildConfig;/ } inside' "$work/dex" > "$work/config"
  # Up to the next component. aapt2 lists a component's name before the attributes read here.
  awk '/ E: (activity|activity-alias|service|receiver|provider|meta-data|uses-library) / { inside = 0 }
    /:name\(.*="com\.microsoft\.identity\.client\.BrowserTabActivity"/ { inside = 1 }
    inside' "$work/manifest" > "$work/callback"

  badge="$(head -n 1 "$work/badging")"
  identity="$(sed -n "s/^package: name='\([^']*\)'.*/\1/p" <<< "$badge")"
  code="$(sed -n "s/.* versionCode='\([^']*\)'.*/\1/p" <<< "$badge")"
  version="$(sed -n "s/.* versionName='\([^']*\)'.*/\1/p" <<< "$badge")"
  case "$identity" in
    org.spoke.mail|org.spoke.mail.imaptest) ;;
    *) fail "Unexpected Android package name." ;;
  esac
  [[ "$version" =~ ^([1-9][0-9]{0,5})\.(0|[1-9][0-9]?)\.(0|[1-9][0-9]?)$ ]] || fail "Expected a release version such as 1.0.0."
  [ "$code" = "$((BASH_REMATCH[1] * 10000 + BASH_REMATCH[2] * 100 + BASH_REMATCH[3]))" ] || fail "Version code does not match $version."
  if grep -q '^application-debuggable\|^testOnly' "$work/badging" \
    || [ "$(field BUILD_TYPE)" != release ] || [ "$(field DEBUG)" != false ]; then
    fail "This is not a release build."
  fi
  [ "$(grep '^native-code:' "$work/badging")" = "native-code: 'arm64-v8a'" ] || fail "Expected only arm64-v8a libraries."
  "$tools/zipalign" -c -P 16 4 "$apk" > /dev/null || fail "The APK is not aligned for 16 KiB pages."

  version_code="$code"
  google="$(field GOOGLE_REGISTERED)"
  client="$(field MS_CLIENT)"
  signature="$(field MS_SIGNATURE)"
  enabled="$(callback enabled)"
  address="$(callback scheme)://$(callback host)$(callback path)"
  if [ "$google" = true ] && [ -n "$client" ] && [ -n "$signature" ] && [ "$enabled" = true ]; then
    providers=registered
    [ "$identity" = org.spoke.mail ] || fail "Expected package org.spoke.mail."
    [ "${2:-$providers}" = "$providers" ] || fail "The APK does not have the requested providers."
    [ "$address" = "msauth://org.spoke.mail/$signature" ] || fail "The Microsoft callback does not match the app's certificate setting."
    need SPOKE_ANDROID_GOOGLE_SHA1
    expected="$(fingerprint "$SPOKE_ANDROID_GOOGLE_SHA1")"
    [ "$signature" = "$expected" ] || fail "Google and Microsoft are configured with different certificates."
    [ "${SPOKE_ANDROID_MICROSOFT_SIGNATURE:-$signature}" = "$signature" ] || fail "The APK has another Microsoft signature."
    [ "${SPOKE_MICROSOFT_CLIENT_ID:-$client}" = "$client" ] || fail "The APK has another Microsoft client ID."
  elif [ "$google" = false ] && [ -z "$client$signature" ] && [ "$enabled" = false ]; then
    providers=imap-pop
    [ "$identity" = org.spoke.mail.imaptest ] || fail "Use the isolated IMAP/POP test package."
    [ "${2:-$providers}" = "$providers" ] || fail "The APK does not have the requested providers."
  else
    fail "Provider settings are incomplete or inconsistent."
  fi
}

inspect() { # apk [required providers]
  local apk="$1" writer
  inspect_identity "$@"
  if [ -n "$update_version" ]; then
    [ "$version" = "$update_version" ] || fail "The signed APK version differs from the update version."
    [ "$(field DIRECT_UPDATES)" = true ] || fail "The new APK must support direct updates."
  fi
  writer="$(field WRITER_INCLUDED)"
  [[ "$writer" = true || "$writer" = false ]] || fail "Missing WRITER_INCLUDED setting."
  if [ "$command" = build ] && [ "$writer" != "$with_writer" ]; then
    fail "The APK does not have the requested writer setting."
  fi
  # The NDK compiler path in OpenSSL bypasses Rust's path remapping.
  python3 -B - "$apk" "$work/manifest" "$writer" "$(field DIRECT_UPDATES)" <<'PYTHON'
import re
import sys
from pathlib import Path
from zipfile import ZipFile
from scripts.android_writer import check_apk

with ZipFile(sys.argv[1]) as apk:
    engine = apk.read("lib/arm64-v8a/libspoke.so")
if b"/Users/" in engine or b"compiler: /home/" in engine:
    sys.exit("The mail engine contains a builder's home path. Rebuild without --reuse-engine.")
manifest = Path(sys.argv[2]).read_text()
check_apk(Path(sys.argv[1]), manifest, sys.argv[3] == "true")
install = '="android.permission.REQUEST_INSTALL_PACKAGES"' in manifest
if sys.argv[4] == "true":
    providers = re.findall(r"(?m)^ +E: provider .*\n((?: +A: .*\n?)*)", manifest)
    providers = [dict(re.findall(r'android:(\w+)\([^)]*\)="?([^"\s]+)', item)) for item in providers]
    selected = [item for item in providers if item.get("name") == "org.spoke.mail.UpdateProvider"]
    if (not install or len(selected) != 1 or selected[0].get("exported") != "false"
            or selected[0].get("grantUriPermissions") != "true"
            or selected[0].get("authorities") != "org.spoke.mail.updates"
            or b"Java_org_spoke_mail_Native_updates\0" not in engine):
        sys.exit("Expected the private Spoke update provider, installer permission and update engine.")
    print("Direct updates verified.")
elif install:
    sys.exit("Unexpected installer permission in a build without direct updates.")
PYTHON
  echo "On-device writer included: $writer"
}

# Run inspect_identity or inspect first. The certificate comes from the APK, so no keystore is needed.
verify_signed() {
  local apk="$1" digest subject_name
  apksigner verify --verbose --print-certs --min-sdk-version 28 "$apk" > "$work/signer" 2> "$work/signer-errors" ||
    fail "The APK has no valid signature."
  grep -q '^Number of signers: 1$' "$work/signer" &&
    [ "$(grep -c 'certificate SHA-1 digest: ' "$work/signer")" = 1 ] || fail "Expected exactly one signing certificate."
  # Android 9 and later all use v3. The tool does not report v2 once v3 has passed.
  grep -q '(APK Signature Scheme v3): true$' "$work/signer" || fail "Expected a v3 signature."
  digest="$(sed -n 's/.*certificate SHA-1 digest: //p' "$work/signer")"
  subject_name="$(sed -n 's/.*certificate DN: //p' "$work/signer")"
  if [ "$providers" = registered ]; then
    case "$subject_name" in
      *"CN=Android Debug"*|*"CN=$test_name"*) fail "A registered build needs the release key." ;;
    esac
    [ "$(fingerprint "$digest")" = "$signature" ] ||
      fail "The signing certificate does not match the configured fingerprint."
    signer_sha256="$(sed -n 's/.*certificate SHA-256 digest: //p' "$work/signer")"
    [[ "$signer_sha256" =~ ^[[:xdigit:]]{64}$ ]] || fail "Missing signer digest."
    echo "Signer matches the configured Google fingerprint and Microsoft callback."
  else
    [ "$subject_name" = "CN=$test_name" ] || fail "An IMAP/POP test build must use the test key."
    echo "TEST BUILD: IMAP and POP only, no Google or Microsoft sign-in. Do not distribute."
  fi
  echo "Version $version, certificate SHA-1 $digest"
}

# Never replaces a file. Prints the finished path and writes its checksum.
publish() {
  local source="$1" name="$2"
  python3 - "$source" "$output/$name" <<'PYTHON'
import hashlib, os, shutil, sys, tempfile
from pathlib import Path

source, apk = map(Path, sys.argv[1:])
checksum = apk.with_suffix(".apk.sha256")
apk.parent.mkdir(parents=True, exist_ok=True)
for target in (apk, checksum):
    if os.path.lexists(target):
        sys.exit(f"Already exists: {target}")
with tempfile.TemporaryDirectory(dir=apk.parent) as tmp:
    copy = Path(tmp) / apk.name
    digest = Path(tmp) / checksum.name
    shutil.copyfile(source, copy)
    with copy.open("rb") as f:
        sha = hashlib.file_digest(f, "sha256").hexdigest()
    digest.write_text(f"{sha}  {apk.name}\n")
    copy.chmod(0o644)
    digest.chmod(0o644)
    os.link(digest, checksum)
    try:
        os.link(copy, apk)
    except OSError:
        if digest.samefile(checksum):
            checksum.unlink()
        raise
print(apk)
PYTHON
}

sign_with() { # keystore alias password-file [key-password-file]
  if apksigner verify --min-sdk-version 28 "$work/input.apk" > /dev/null 2>&1; then
    fail "Provide an unsigned APK."
  fi
  local options=(--ks "$1" --ks-key-alias "$2" --ks-pass "file:$3")
  if [ -n "${4:-}" ]; then options+=(--key-pass "file:$4"); fi
  # The tool's own messages can name the keystore and alias, so they are not shown.
  apksigner sign "${options[@]}" --v1-signing-enabled false --v2-signing-enabled true \
    --v3-signing-enabled true --v4-signing-enabled false --debuggable-apk-permitted false \
    --out "$work/signed.apk" "$work/input.apk" > "$work/signing" 2>&1 ||
    fail "Signing failed. Check the keystore, alias and password files."
}

private_file() { # variable name, prints the resolved path
  need "$1"
  local path
  path="$(absolute "${!1}")"
  [ -f "$path" ] && [ -r "$path" ] || fail "$1 does not name a readable file."
  case "$path" in "$root"/*) fail "Keep $1 outside the repository." ;; esac
  python3 - "$path" <<'PYTHON' || fail "Make $1 readable only by you, for example with chmod 600."
import os, sys
info = os.stat(sys.argv[1])
sys.exit(0 if info.st_uid == os.getuid() and not info.st_mode & 0o077 else 1)
PYTHON
  echo "$path"
}

test_name="Spoke IMAP POP throwaway test"
case "$command" in
  build)
    options=(-Pspoke.benchmark=false -Pspoke.probe=false "-Pspoke.writer=$with_writer")
    if [ "$subject" = registered ]; then
      need SPOKE_MICROSOFT_CLIENT_ID
      need SPOKE_ANDROID_MICROSOFT_SIGNATURE
      need SPOKE_ANDROID_GOOGLE_SHA1
      google="$(fingerprint "$SPOKE_ANDROID_GOOGLE_SHA1")"
      [ "$google" = "$SPOKE_ANDROID_MICROSOFT_SIGNATURE" ] || fail "Google and Microsoft are configured with different certificates."
      options+=(-Pspoke.directTest=false -Pspoke.distribution=true -Pspoke.googleRegistered=true
        "-Pspoke.microsoftClientId=$SPOKE_MICROSOFT_CLIENT_ID"
        "-Pspoke.microsoftSignature=$SPOKE_ANDROID_MICROSOFT_SIGNATURE")
    else
      for name in SPOKE_MICROSOFT_CLIENT_ID SPOKE_ANDROID_MICROSOFT_SIGNATURE SPOKE_ANDROID_GOOGLE_SHA1; do
        [ -z "${!name:-}" ] || fail "$name is set. Unset it for an IMAP/POP test build, or build registered."
      done
      echo "Building without Google and Microsoft sign-in, for testing only."
      # Explicit empty values also override any gradle.properties.
      options+=(-Pspoke.directTest=true -Pspoke.distribution=false -Pspoke.googleRegistered=false
        -Pspoke.microsoftClientId= -Pspoke.microsoftSignature=)
    fi
    [ "$offline" = 0 ] || options+=(--offline)
    [ ! -e native/android/app/src/main/jniLibs/arm64-v8a/libspoke.so ] ||
      fail "Remove the staged libspoke.so. It would replace the engine built here."
    if [ "$reuse" = 0 ]; then
      env -u SPOKE_BENCHMARK -u SPOKE_CALLBACK_PROBE scripts/build-rust.sh android
    fi
    (cd native/android &&
      ./gradlew --console=plain "${options[@]}" :app:verifyReleaseNative)
    cp native/android/app/build/outputs/apk/release/app-release-unsigned.apk "$work/input.apk"
    inspect "$work/input.apk" "$subject"
    publish "$work/input.apk" "Spoke-$version-android-arm64-$providers-unsigned.apk" ;;
  sign)
    cp "$subject" "$work/input.apk"
    inspect "$work/input.apk"
    [ "$providers" = registered ] || fail "This build has no Google or Microsoft sign-in. Use test-sign."
    need SPOKE_ANDROID_KEY_ALIAS
    keystore="$(private_file SPOKE_ANDROID_KEYSTORE)"
    password="$(private_file SPOKE_ANDROID_KEYSTORE_PASSWORD_FILE)"
    key_password=""
    if [ -n "${SPOKE_ANDROID_KEY_PASSWORD_FILE:-}" ]; then
      key_password="$(private_file SPOKE_ANDROID_KEY_PASSWORD_FILE)"
    fi
    sign_with "$keystore" "$SPOKE_ANDROID_KEY_ALIAS" "$password" "$key_password"
    inspect "$work/signed.apk"
    verify_signed "$work/signed.apk"
    publish "$work/signed.apk" "Spoke-$version-android-arm64.apk" ;;
  test-sign)
    cp "$subject" "$work/input.apk"
    inspect "$work/input.apk"
    [ "$providers" = imap-pop ] || fail "A test key would break Google and Microsoft sign-in. Use sign."
    python3 -c 'import secrets; print(secrets.token_hex(24))' > "$work/password"
    "$JAVA_HOME/bin/keytool" -genkeypair -keystore "$work/test.p12" -storetype PKCS12 -alias test \
      -keyalg RSA -keysize 3072 -validity 30 -dname "CN=$test_name" \
      -storepass:file "$work/password" </dev/null > "$work/keytool" 2>&1 || fail "Could not create the test key."
    sign_with "$work/test.p12" test "$work/password"
    inspect "$work/signed.apk"
    verify_signed "$work/signed.apk"
    publish "$work/signed.apk" "Spoke-$version-android-arm64-imap-pop-test.apk" ;;
  verify)
    if [ -n "$previous" ]; then
      inspect_identity "$previous" registered
      verify_signed "$previous"
      prior_code="$version_code"
      prior_signer="$signer_sha256"
    fi
    inspect "$subject" registered
    verify_signed "$subject"
    if [ -n "$previous" ]; then
      [ "$prior_signer" = "$signer_sha256" ] || fail "The APK signer changed."
      [ "$version_code" -gt "$prior_code" ] || fail "The version code must increase for an update."
    fi ;;
  verify-test)
    inspect "$subject" imap-pop
    verify_signed "$subject" ;;
esac
