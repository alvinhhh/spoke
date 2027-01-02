"""Checks for Android packaging with a small synthetic APK and temporary keys. Nothing is built with Gradle or Cargo."""

import base64
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from zipfile import ZIP_STORED, ZipFile

SCRIPT = Path(__file__).with_name("package-android.sh")
ANDROID = Path(os.environ.get("ANDROID_HOME") or os.environ.get("ANDROID_SDK_ROOT") or Path.home() / "Library/Android/sdk")
java_home = os.environ.get("JAVA_HOME")
if not java_home and sys.platform != "darwin" and shutil.which("javac"):
    java_home = Path(shutil.which("javac")).resolve().parents[1]
JAVA = Path(java_home or "/opt/homebrew/opt/openjdk@21")
TOOLS = ANDROID / "build-tools/36.0.0"
PLATFORM = ANDROID / "platforms/android-36/android.jar"
READY = all(path.is_file() for path in (TOOLS / "aapt2", TOOLS / "lib/d8.jar", PLATFORM, JAVA / "bin/javac"))
CLIENT = "12345678-1234-4234-8234-123456789abc"
PASSWORD = "synthetic-password-51"
ALIAS = "synthetic-alias-52"


def run(*args, **options):
    return subprocess.run([str(arg) for arg in args], check=True, capture_output=True, text=True, **options).stdout


@unittest.skipUnless(READY, "Needs JDK 21, Android platform 36 and build-tools 36.0.0")
class PackageAndroidTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.shared = Path(cls.enterClassContext(tempfile.TemporaryDirectory())).resolve()
        cls.key, cls.sha1 = cls.make_key("release", "CN=Synthetic release")
        cls.other, _ = cls.make_key("other", "CN=Synthetic other")
        cls.signature = base64.b64encode(bytes.fromhex(cls.sha1.replace(":", ""))).decode()
        cls.registered = cls.make_apk("registered", True, CLIENT, cls.signature)
        cls.standard = cls.make_apk("standard")

    @classmethod
    def make_key(cls, name, subject):
        store = cls.shared / f"{name}.p12"
        tool = JAVA / "bin/keytool"
        run(tool, "-genkeypair", "-keystore", store, "-storetype", "PKCS12", "-alias", ALIAS, "-keyalg", "RSA",
            "-keysize", "2048", "-validity", "2", "-dname", subject, "-storepass", PASSWORD)
        store.chmod(0o600)
        listing = run(tool, "-list", "-v", "-keystore", store, "-storepass", PASSWORD)
        return store, next(line.split(": ")[1].strip() for line in listing.splitlines() if "SHA1: " in line)

    @classmethod
    def make_apk(cls, name, google=False, client="", signature="", *, path=None, enabled=None,
                 version="1.0.0", code=10000, package=None, debug=False, abi="arm64-v8a",
                 engine=b"synthetic engine", writer=False, worker_enabled=None, isolated=True, exported=False,
                 updates=False, installer=False, public_updates=False):
        folder = cls.shared / name
        source = folder / "org/spoke/mail/BuildConfig.java"
        source.parent.mkdir(parents=True)
        writer_field = "" if writer is None else f"public static final boolean WRITER_INCLUDED = {str(writer).lower()};"
        source.write_text(f'''package org.spoke.mail;
public final class BuildConfig {{
  public static final String ABSENT = "\\ud800";
  public static final String BUILD_TYPE = "{"debug" if debug else "release"}";
  public static final boolean DEBUG = {str(debug).lower()};
  public static final boolean DIRECT_UPDATES = {str(updates).lower()};
  public static final boolean GOOGLE_REGISTERED = {str(google).lower()};
  {writer_field}
  public static final String MS_CLIENT = "{client}";
  public static final String MS_SIGNATURE = "{signature}";
}}''')
        enabled = bool(client) if enabled is None else enabled
        worker_enabled = bool(writer) if worker_enabled is None else worker_enabled
        if package is None:
            package = "org.spoke.mail" if google or client else "org.spoke.mail.imaptest"
        permission = '<uses-permission android:name="android.permission.REQUEST_INSTALL_PACKAGES" />' if installer else ""
        provider = (f'<provider android:name="org.spoke.mail.UpdateProvider" android:authorities="org.spoke.mail.updates" '
                    f'android:grantUriPermissions="true" android:exported="{str(public_updates).lower()}" />' if updates else "")
        manifest = folder / "AndroidManifest.xml"
        manifest.write_text(f'''<manifest xmlns:android="http://schemas.android.com/apk/res/android"
  package="{package}" android:versionCode="{code}" android:versionName="{version}">
  <uses-sdk android:minSdkVersion="28" android:targetSdkVersion="36" />
  {permission}
  <application android:debuggable="{str(debug).lower()}">
    {provider}
    <service android:name="org.spoke.mail.IsolatedWriterService" android:enabled="{str(worker_enabled).lower()}"
        android:exported="{str(exported).lower()}" android:isolatedProcess="{str(isolated).lower()}" android:process=":writer" />
    <activity android:name="com.microsoft.identity.client.BrowserTabActivity"
      android:enabled="{str(enabled).lower()}" android:exported="true"><intent-filter>
      <action android:name="android.intent.action.VIEW" />
      <data android:scheme="msauth" android:host="org.spoke.mail" android:path="/{path or signature or 'disabled'}" />
    </intent-filter></activity>
    <activity android:name="org.spoke.mail.Later" android:enabled="true" />
  </application></manifest>''')
        run(JAVA / "bin/javac", "--release", "17", "-d", folder / "classes", source)
        run(JAVA / "bin/java", "-cp", TOOLS / "lib/d8.jar", "com.android.tools.r8.D8", "--min-api", "28",
            "--output", folder, folder / "classes/org/spoke/mail/BuildConfig.class")
        run(TOOLS / "aapt2", "link", "-I", PLATFORM, "--manifest", manifest, "-o", folder / "raw.apk")
        with ZipFile(folder / "raw.apk", "a", ZIP_STORED) as archive:
            archive.write(folder / "classes.dex", "classes.dex")
            archive.writestr(f"lib/{abi}/libspoke.so", engine)
        run(TOOLS / "zipalign", "-P", "16", "4", folder / "raw.apk", folder / "app.apk")
        return folder / "app.apk"

    def setUp(self):
        self.folder = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.temporary = self.folder / "tmp"
        self.temporary.mkdir()
        self.output = self.folder / "out"
        self.password = self.folder / "password"
        self.password.write_text(PASSWORD + "\n")
        self.password.chmod(0o600)
        self.env = {name: value for name, value in os.environ.items() if not name.startswith("SPOKE_")}
        self.env.update(ANDROID_HOME=str(ANDROID), JAVA_HOME=str(JAVA), TMPDIR=str(self.temporary),
                        SPOKE_ANDROID_OUTPUT=str(self.output), SPOKE_ANDROID_GOOGLE_SHA1=self.sha1)
        self.signing = dict(SPOKE_ANDROID_KEYSTORE=str(self.key), SPOKE_ANDROID_KEY_ALIAS=ALIAS,
                            SPOKE_ANDROID_KEYSTORE_PASSWORD_FILE=str(self.password))

    def package(self, *args, script=SCRIPT, error=None, **extra):
        result = subprocess.run([str(script), *map(str, args)], env=self.env | extra, capture_output=True,
                                text=True, errors="replace", stdin=subprocess.DEVNULL, timeout=120)
        text = result.stdout + result.stderr
        for private in (PASSWORD, ALIAS, str(self.key), str(self.password), CLIENT):
            self.assertNotIn(private, text)
        self.assertEqual(list(self.temporary.iterdir()), [], "Temporary files were left behind")
        if error is None:
            self.assertEqual(result.returncode, 0, text)
        else:
            self.assertNotEqual(result.returncode, 0, text)
            self.assertIn(error, text)
        return text

    def test_signs_and_verifies_a_registered_build(self):
        before = self.registered.read_bytes()
        self.assertIn("Signer matches", self.package("sign", self.registered, **self.signing))
        apk = self.output / "Spoke-1.0.0-android-arm64.apk"
        self.assertEqual(self.registered.read_bytes(), before)
        self.assertEqual((self.output / f"{apk.name}.sha256").read_text().split(),
                         [hashlib.sha256(apk.read_bytes()).hexdigest(), apk.name])
        self.assertIn("Version 1.0.0", self.package("verify", apk))
        self.package("verify", apk, SPOKE_ANDROID_GOOGLE_SHA1="AB" * 20, error="different certificates")
        self.package("verify", apk, SPOKE_ANDROID_GOOGLE_SHA1="", error="Set SPOKE_ANDROID_GOOGLE_SHA1")
        self.package("sign", self.registered, **self.signing, error="Already exists")

    def test_rejects_the_wrong_key_or_password(self):
        self.package("sign", self.registered, **self.signing | {"SPOKE_ANDROID_KEYSTORE": str(self.other)},
                     error="does not match the configured fingerprint")
        self.password.write_text("wrong\n")
        self.package("sign", self.registered, **self.signing, error="Signing failed")
        self.assertFalse(self.output.exists())

    def test_requires_private_files(self):
        self.password.chmod(0o644)
        self.package("sign", self.registered, **self.signing, error="readable only by you")
        self.package("sign", self.registered, error="Set SPOKE_ANDROID_KEY_ALIAS")
        inside = self.signing | {"SPOKE_ANDROID_KEYSTORE": str(SCRIPT)}
        self.package("sign", self.registered, **inside, error="outside the repository")

    def test_test_key_is_only_for_builds_without_providers(self):
        self.assertIn("Do not distribute", self.package("test-sign", self.standard))
        apk = self.output / "Spoke-1.0.0-android-arm64-imap-pop-test.apk"
        self.package("verify", apk, error="does not have the requested providers")
        first = self.package("verify-test", apk)
        self.package("test-sign", apk, error="Provide an unsigned APK")
        apk.unlink()
        checksum = apk.with_suffix(".apk.sha256")
        original = checksum.read_bytes()
        self.package("test-sign", self.standard, error="Already exists")
        self.assertEqual(checksum.read_bytes(), original)
        self.assertFalse(apk.exists())
        checksum.unlink()
        self.package("test-sign", self.standard)
        self.assertNotEqual(first, self.package("verify-test", apk), "Each test build has its own key")
        self.package("test-sign", self.registered, error="would break Google and Microsoft")
        self.package("sign", self.standard, **self.signing, error="Use test-sign")
        self.package("verify-test", self.standard, error="no valid signature")
        other = self.make_apk("unsafe-test", package="org.spoke.mail")
        self.package("test-sign", other, error="isolated IMAP/POP test package")

    def test_update_keeps_signer_and_advances_version(self):
        self.package("sign", self.registered, **self.signing)
        old = self.output / "Spoke-1.0.0-android-arm64.apk"
        update = self.make_apk("update", True, CLIENT, self.signature, version="1.0.1", code=10001,
                               updates=True, installer=True, engine=b"Java_org_spoke_mail_Native_updates\0")
        self.package("sign", update, **self.signing)
        new = self.output / "Spoke-1.0.1-android-arm64.apk"
        self.assertIn("Direct updates verified.", self.package("verify", new, "--previous", old))
        self.package("verify", new, "--previous", old, "--update-version", "1.0.1")
        self.package("verify", new, "--previous", old, "--update-version", "1.0.2", error="differs from the update version")
        self.package("verify", old, "--previous", old, "--update-version", "1.0.0", error="must support direct updates")
        self.package("verify", old, "--previous", old, error="must increase")
        self.package("verify", old, "--previous", new, error="must increase")
        self.package("verify-test", new, error="does not have the requested providers")

    def test_previous_release_can_predate_writer_packaging_but_must_match_the_signer(self):
        legacy = self.make_apk("legacy", True, CLIENT, self.signature, writer=None)
        update = self.make_apk("next", True, CLIENT, self.signature, version="1.0.1", code=10001,
                               updates=True, installer=True, engine=b"Java_org_spoke_mail_Native_updates\0")
        self.package("sign", update, **self.signing)
        new = self.output / "Spoke-1.0.1-android-arm64.apk"
        for key, error in [(self.key, None), (self.other, "signing certificate does not match")]:
            old = self.folder / (key.stem + ".apk")
            run(JAVA / "bin/java", "-jar", TOOLS / "lib/apksigner.jar", "sign", "--ks", key,
                "--ks-pass", f"file:{self.password}", "--out", old, legacy)
            self.package("verify", old, error="Missing WRITER_INCLUDED")
            self.package("verify", new, "--previous", old, "--update-version", "1.0.1", error=error)

    def test_rejects_incomplete_or_exposed_update_provider(self):
        for name, options, reason in [
            ("public", dict(updates=True, installer=True, public_updates=True,
                            engine=b"Java_org_spoke_mail_Native_updates\0"), "private Spoke update provider"),
            ("missing-entry", dict(updates=True, installer=True), "update engine"),
            ("unneeded", dict(installer=True), "Unexpected installer permission"),
        ]:
            apk = self.make_apk(name, True, CLIENT, self.signature, **options)
            self.package("sign", apk, **self.signing, error=reason)

    def test_rejects_unsuitable_packages(self):
        good = dict(google=True, client=CLIENT, signature=self.signature)
        for name, options, error in [
            ("callback", good | {"path": "other"}, "callback does not match"),
            ("disabled", good | {"enabled": False}, "incomplete or inconsistent"),
            ("google-only", {"google": True}, "incomplete or inconsistent"),
            ("microsoft-only", good | {"google": False}, "incomplete or inconsistent"),
            ("debug", good | {"debug": True}, "not a release build"),
            ("old-version", good | {"version": "0.1"}, "release version"),
            ("code", good | {"version": "1.0.1"}, "Version code"),
            ("x86", good | {"abi": "x86_64"}, "arm64-v8a"),
            ("mac-path", good | {"engine": b"compiler: /Users/example/sdk/clang -Os"}, "home path"),
            ("linux-path", good | {"engine": b"compiler: /home/example/ndk/clang -Os"}, "home path"),
            ("worker-enabled", good | {"worker_enabled": True}, "service does not match"),
            ("worker-disabled", good | {"writer": True, "worker_enabled": False}, "service does not match"),
            ("worker-shared", good | {"writer": True, "isolated": False}, "isolated writer"),
            ("worker-exported", good | {"writer": True, "exported": True}, "isolated writer"),
            ("missing-runtime", good | {"writer": True}, "liblitert-lm.so does not match"),
        ]:
            with self.subTest(name):
                self.package("sign", self.make_apk(name, **options), **self.signing, error=error)

    def test_build_passes_explicit_settings_without_the_key(self):
        root = self.folder / "repo"
        script = root / "scripts/package-android.sh"
        script.parent.mkdir(parents=True)
        shutil.copy(SCRIPT, script)
        shutil.copy(SCRIPT.with_name("android_writer.py"), script.parent)
        log = self.folder / "log"
        built = root / "native/android/app/build/outputs/apk/release/app-release-unsigned.apk"
        built.parent.mkdir(parents=True)
        for path, name in [(script.with_name("build-rust.sh"), "rust"), (root / "native/android/gradlew", "gradle")]:
            path.write_text(f'#!/bin/sh\necho "{name} $* key=${{SPOKE_ANDROID_KEYSTORE:-}} '
                            f'benchmark=${{SPOKE_BENCHMARK:-}}" >> "{log}"\n')
            path.chmod(0o755)
        values = dict(SPOKE_MICROSOFT_CLIENT_ID=CLIENT, SPOKE_ANDROID_MICROSOFT_SIGNATURE=self.signature)

        self.package("build", "registered", script=script, error="Set SPOKE_MICROSOFT_CLIENT_ID")
        self.package("build", "registered", script=script, **values, SPOKE_ANDROID_GOOGLE_SHA1="AB" * 20,
                     error="different certificates")
        self.package("build", "imap-pop", script=script, error="SPOKE_ANDROID_GOOGLE_SHA1 is set")
        self.assertFalse(log.exists())

        shutil.copy(self.registered, built)
        self.package("build", "registered", script=script, **values, **self.signing, SPOKE_BENCHMARK="1")
        rust, gradle = log.read_text().splitlines()
        self.assertEqual(rust.split()[:2], ["rust", "android"])
        self.assertTrue(rust.endswith("benchmark="))
        self.assertIn(" key= ", gradle)
        for option in ("distribution=true", "googleRegistered=true", f"microsoftClientId={CLIENT}",
                       f"microsoftSignature={self.signature}", "benchmark=false", "probe=false", "writer=false"):
            self.assertIn(f" -Pspoke.{option} ", gradle)
        self.assertTrue((self.output / "Spoke-1.0.0-android-arm64-registered-unsigned.apk").is_file())

        self.package("build", "registered", "--with-writer", script=script, **values,
                     error="requested writer setting")
        self.assertIn(" -Pspoke.writer=true ", log.read_text().splitlines()[-1])

        log.unlink()
        self.package("build", "imap-pop", "--reuse-engine", script=script, SPOKE_ANDROID_GOOGLE_SHA1="",
                     error="does not have the requested providers")
        shutil.copy(self.standard, built)
        self.package("build", "imap-pop", "--reuse-engine", "--offline", script=script, SPOKE_ANDROID_GOOGLE_SHA1="")
        self.assertNotIn("rust", log.read_text())
        self.assertIn(" -Pspoke.googleRegistered=false -Pspoke.microsoftClientId= -Pspoke.microsoftSignature= --offline ",
                      log.read_text())


if __name__ == "__main__":
    if not READY or sys.version_info < (3, 11):
        sys.exit("Install Python 3.11+, JDK 21, Android platform 36 and build-tools 36.0.0.")
    unittest.main()
