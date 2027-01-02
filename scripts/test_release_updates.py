"""Release metadata checks using fictional packages. Never opens a real signing key."""
import base64
import hashlib
import json
import os
from pathlib import Path
import plistlib
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as XML
import zipfile

import release_updates as updates


class TestSigner:
    def sign(self, path):
        if path.name != updates.FEED:
            return base64.b64encode(hashlib.sha512(path.read_bytes()).digest()).decode()


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.version = "1.0.10"
        self.notes = ["Fix search when a name contains < or &.", "Keep drafts after an update."]
        self.output = self.root / "assets"
        self.mac = self.root / updates.MAC
        self.setup = self.root / updates.WINDOWS
        self.setup.write_bytes(b"fixture")

    def make_mac(self, path=None, **overrides):
        info = {"CFBundleIdentifier": "org.spoke.mail.mac", "CFBundleVersion": "20",
                "CFBundleShortVersionString": self.version, "SUPublicEDKey": updates.KEY,
                "SUFeedURL": "https://github.com/alvinhhh/spoke/releases/latest/download/Spoke-mac.xml",
                "SUVerifyUpdateBeforeExtraction": True, "SURequireSignedFeed": True,
                "SURequireFeedBundleIdentifier": True, "SUEnableAutomaticChecks": True,
                "SUAutomaticallyUpdate": True, "SUScheduledCheckInterval": 21600,
                "SUSignedFeedFailureExpirationInterval": 0.0, **overrides}
        with zipfile.ZipFile(path or self.mac, "w") as archive:
            archive.writestr("Spoke.app/Contents/Info.plist", plistlib.dumps(info))
            archive.writestr("Spoke.app/Contents/Frameworks/Sparkle.framework/Versions/B/Sparkle", b"fixture")

    def test_only_dated_stable_entries(self):
        text = "# Changes\n\n## 1.0.10 - 2027-01-13\n\n- " + "\n- ".join(self.notes)
        self.assertEqual(self.notes, updates.changes(self.version, text + "\n## 1.0.9 - 2027-01-02\n- Older.\n"))
        for bad in ["Unreleased", "1.0.10-preview", "1.0.09", "1.0.70000", "1.0.10/other"]:
            with self.assertRaises(ValueError):
                updates.changes(bad, text.replace(self.version, bad))
        for broken in [text + "\nextra", text.replace("- 2027-01-13", "- 2027-02-29"), text.split("\n-")[0]]:
            with self.assertRaises(ValueError):
                updates.changes(self.version, broken)

    def test_release_must_be_newer_than_the_embedded_history(self):
        text = "# Changes\n\n## 1.0.10 - 2027-01-13\n\n- New release.\n"
        self.assertEqual(updates.changes(self.version, text + "\n## 1.0.9 - 2027-01-13\n- Earlier today."), ["New release."])
        with self.assertRaisesRegex(ValueError, "date"):
            updates.changes(self.version, text + "\n## 1.0.9 - 2027-01-14\n- Previous.")
        for prior in ("1.0.10", "1.0.11", "1.1.0", "2.0.0"):
            with self.subTest(prior=prior), self.assertRaisesRegex(ValueError, "newest first"):
                updates.changes(self.version, text + f"\n## {prior} - 2027-01-11\n- Previous.\n")
        for prior in ("1.0.09 - 2027-01-12\n- Note.", "1.0.9 - 2027-02-30\n- Note.",
                      "1.0.9 - 2027-01-12\n", "1.0.9 - 2027-01-12\n- One.\n## 1.0.9 - 2027-01-12\n- Two."):
            with self.subTest(history=prior), self.assertRaises(ValueError):
                updates.changes(self.version, text + "\n## " + prior)

    def test_signed_files_contain_only_verified_names_and_escaped_notes(self):
        self.make_mac()
        updates.prepare(self.version, [self.setup, self.mac], self.notes, self.output, TestSigner())
        envelope = json.loads((self.output / updates.MANIFEST).read_bytes())
        payload = json.loads(envelope["payload"])
        self.assertEqual(payload["changes"], self.notes)
        self.assertEqual(payload["packages"][0]["sha256"], hashlib.sha256(b"fixture").hexdigest())
        self.assertNotIn(str(self.root), envelope["payload"])
        tree = XML.parse(self.output / updates.FEED)
        tag = "{" + updates.SPARKLE + "}"
        self.assertEqual(tree.findtext("channel/" + tag + "bundleIdentifier"), "org.spoke.mail.mac")
        self.assertEqual(tree.findtext("channel/item/" + tag + "version"), "20")
        self.assertIn("&lt; or &amp;", tree.findtext("channel/item/description"))
        self.assertEqual(tree.find("channel/item/enclosure").attrib["url"],
                         "https://github.com/alvinhhh/spoke/releases/download/v1.0.10/Spoke-mac-arm64.zip")

    def test_publisher_matches_the_signed_bridge_fixture(self):
        fixture = updates.ROOT / "crates/bridge/src/updates/test-release.json"
        example = json.loads(fixture.read_bytes())
        portable = self.root / updates.PORTABLE
        apk = self.root / "Spoke-1.0.10-android-arm64.apk"
        self.setup.write_bytes(b"test")
        portable.write_bytes(b"zip")
        apk.write_bytes(b"apk")
        updates.prepare(self.version, [self.setup, portable, apk],
                        ["Keep drafts after an update.", "What’s new works offline."], self.output, TestSigner())
        actual = json.loads((self.output / updates.MANIFEST).read_bytes())
        self.assertEqual(actual["payload"], example["payload"])

    def test_decline_missing_and_changed_packages(self):
        for paths in [[], [self.setup, self.setup], [self.root / "test.apk"], [self.mac]]:
            with self.assertRaises(ValueError):
                updates.prepare(self.version, paths, self.notes, self.output, TestSigner())

        class Writer:
            def sign(_, path):
                self.setup.write_bytes(b"changed")

        with self.assertRaisesRegex(ValueError, "changed while signing"):
            updates.prepare(self.version, [self.setup], self.notes, self.output, Writer())
        self.assertFalse(self.output.exists())

    def test_windows_setup_matches_the_portable_release(self):
        with self.assertRaisesRegex(ValueError, "matching portable ZIP"):
            updates.verify_packages(self.version, [self.setup])
        portable = self.root / updates.PORTABLE
        for version in ("1.0.9", self.version):
            with zipfile.ZipFile(portable, "w") as archive:
                archive.writestr("SpokeMail.deps.json", json.dumps({"runtimeTarget": {"name": "fixture/win-x64"},
                                  "libraries": {"SpokeMail/" + version: {}}}))
                for name in ("SpokeMail.exe", "spoke.dll", "ThirdPartyNotices.txt"):
                    archive.writestr(name, b"fixture")
            if version != self.version:
                with self.assertRaisesRegex(ValueError, "Wrong portable"):
                    updates.verify_packages(self.version, [self.setup, portable])
        with patch.object(subprocess, "run") as verify:
            files = updates.verify_packages(self.version, [self.setup, portable])
        self.assertIn(updates.WINDOWS, files)
        self.assertIn("verify.ps1", str(verify.call_args.args[0]))
        self.setup.write_bytes(b"rebuilt")
        with self.assertRaisesRegex(ValueError, "after verification"):
            updates.prepare(self.version, [self.setup, portable], self.notes, self.output, TestSigner(), files)

    def test_android_signs_only_after_checking_the_installed_app_and_new_version(self):
        apk = self.root / f"Spoke-{self.version}-android-arm64.apk"
        apk.write_bytes(b"fixture")
        previous = self.root / "previous.apk"
        for missing in (None, apk, previous):
            with self.assertRaisesRegex(ValueError, "previous public Android"):
                updates.verify_packages(self.version, [apk], previous_apk=missing)
        previous.write_bytes(b"older build")
        with self.assertRaisesRegex(ValueError, "only with a new Android"):
            updates.verify_packages(self.version, [self.setup], previous_apk=previous)
        with patch.object(subprocess, "run") as verify:
            files = updates.verify_packages(self.version, [apk], previous_apk=previous)
            verify.assert_called_once_with([updates.ROOT / "scripts/package-android.sh", "verify", apk.resolve(),
                                            "--previous", previous.resolve(), "--update-version", self.version],
                                           cwd=updates.ROOT, check=True)
        self.assertEqual(list(files), [apk.name])
        with patch.object(subprocess, "run", side_effect=subprocess.CalledProcessError(1, "verify")):
            with self.assertRaises(subprocess.CalledProcessError):
                updates.verify_packages(self.version, [apk], previous_apk=previous)

    def test_mac_signing_checks_the_previous_public_zip(self):
        self.make_mac()
        previous = self.root / "previous.zip"
        for missing in (None, self.mac, previous):
            with self.assertRaisesRegex(ValueError, "previous public Mac"):
                updates.verify_packages(self.version, [self.mac], previous_mac=missing)
        with self.assertRaisesRegex(ValueError, "only with a new Mac"):
            updates.verify_packages(self.version, [self.setup], previous_mac=self.mac)
        # The first public Mac ZIP predates Sparkle and reports 1.0.0, build 4.
        with zipfile.ZipFile(previous, "w") as archive:
            archive.writestr("Spoke.app/Contents/Info.plist", plistlib.dumps({
                "CFBundleIdentifier": "org.spoke.mail.mac", "CFBundleVersion": "4",
                "CFBundleShortVersionString": "1.0.0"}))
        with patch.object(subprocess, "run") as verify:
            self.assertIn(updates.MAC, updates.verify_packages(self.version, [self.mac], previous_mac=previous))
            self.assertEqual([call.args[0][0] for call in verify.call_args_list], ["ditto", "codesign", "xcrun"])
        old = {"CFBundleVersion": "19", "CFBundleShortVersionString": "1.0.9"}
        self.make_mac(previous, **old)
        with patch.object(subprocess, "run"):
            self.assertIn(updates.MAC, updates.verify_packages(self.version, [self.mac], previous_mac=previous))
        for wrong in ({"CFBundleVersion": "20"}, {"CFBundleVersion": "21"}, {"CFBundleVersion": "2.0"},
                      {"CFBundleIdentifier": "org.example.unrelated"}, {"SUPublicEDKey": "different"},
                      {"CFBundleShortVersionString": self.version}, {"CFBundleShortVersionString": "1.0.11"}):
            self.make_mac(previous, **(old | wrong))
            with self.subTest(previous=wrong), patch.object(subprocess, "run") as verify:
                with self.assertRaises(ValueError):
                    updates.verify_packages(self.version, [self.mac], previous_mac=previous)
                verify.assert_not_called()

    def test_mismatched_mac_builds_are_refused(self):
        for wrong in [{"CFBundleShortVersionString": "1.0.1"}, {"SUPublicEDKey": "other"},
                      {"CFBundleVersion": "4"}, {"SURequireSignedFeed": False}, {"SUAutomaticallyUpdate": False},
                      {"SUSignedFeedFailureExpirationInterval": 60}, {"SUScheduledCheckInterval": 1}]:
            self.make_mac(**wrong)
            with self.assertRaises(ValueError):
                updates.prepare(self.version, [self.mac], self.notes, self.output, TestSigner())
        self.assertFalse(self.output.exists())

    @unittest.skipUnless(os.environ.get("SPARKLE_TEST_BIN"), "Requires the Sparkle tools")
    def test_sparkle_sign_and_verify_with_ephemeral_key(self):
        seed = self.root / "fixture"
        seed.write_bytes(base64.b64encode(os.urandom(32)))
        signer = updates.Signer.__new__(updates.Signer)
        signer.command = [Path(os.environ["SPARKLE_TEST_BIN"]) / "sign_update", "--ed-key-file", seed]
        self.make_mac()
        updates.prepare(self.version, [self.mac, self.setup], self.notes, self.output, signer)
        envelope = json.loads((self.output / updates.MANIFEST).read_bytes())
        copy = self.root / "unchanged.json"
        copy.write_bytes(envelope["payload"].encode())
        subprocess.run([*signer.command, "--verify", copy, envelope["signature"]], check=True)
        copy.write_bytes(copy.read_bytes() + b" ")
        self.assertNotEqual(subprocess.run([*signer.command, "--verify", copy, envelope["signature"]],
                                          capture_output=True).returncode, 0)


if __name__ == "__main__":
    unittest.main()
