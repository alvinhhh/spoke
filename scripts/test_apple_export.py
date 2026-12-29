"""Offline distribution checks. No certificates, Apple account or Xcode required."""

from datetime import datetime, timedelta, timezone
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from apple_export import export, options, validated_entitlements, verify_profile
from test_registration import settings


class AppleExportTests(unittest.TestCase):
    team = "TESTSIGN01"
    certificate = b"fixture"
    identifier = "org.spoke.mail"
    application = f"{team}.{identifier}"

    def test_exports_stay_local_and_preserve_version(self):
        for platform, method in (("macos", "developer-id"), ("ios", "app-store-connect")):
            config = options(platform, self.team)
            self.assertEqual(config["destination"], "export")
            self.assertEqual(config["method"], method)
            self.assertFalse(config["uploadSymbols"])
            self.assertFalse(config["manageAppVersionAndBuildNumber"])

    def test_refuse_existing_directory_and_missing_distribution_config(self):
        with tempfile.TemporaryDirectory() as directory, patch("apple_export.subprocess.run") as run:
            path = Path(directory)
            with self.assertRaisesRegex(ValueError, "new export directory"):
                export("ios", path, path, True, settings(True))
            with self.assertRaisesRegex(ValueError, "DISTRIBUTION"):
                export("macos", path, path / "out", False, {})
            run.assert_not_called()

    def test_entitlements_are_limited_to_one_app(self):
        for platform, key in (("ios", "application-identifier"), ("macos", "com.apple.application-identifier")):
            valid = {key: self.application, "com.apple.developer.team-identifier": self.team,
                     "keychain-access-groups": [self.application]}
            validated_entitlements(valid, platform, self.team, self.identifier)
            for change in [
                {key: self.team + ".other"},
                {"com.apple.developer.team-identifier": "OTHER"},
                {"keychain-access-groups": [self.application, "group.other"]},
                {"keychain-access-groups": [self.team + ".*"]},
                {"get-task-allow": True},
                {"com.apple.security.get-task-allow": True},
                {"com.apple.security.cs.disable-library-validation": True},
            ]:
                with self.subTest(platform=platform, change=change), self.assertRaises(ValueError):
                    validated_entitlements(valid | change, platform, self.team, self.identifier)

    def test_profile_must_cover_this_release(self):
        now = datetime.now(timezone.utc).replace(tzinfo=None)
        for platform in ("ios", "macos"):
            mac = platform == "macos"
            key = "com.apple.application-identifier" if mac else "application-identifier"
            permissions = {key: self.application, "com.apple.developer.team-identifier": self.team,
                           "keychain-access-groups": [self.team + ".*"]}
            profile = {
                "TeamIdentifier": [self.team], "DeveloperCertificates": [self.certificate],
                "Platform": ["OSX" if mac else "iOS"], "ExpirationDate": now + timedelta(days=10),
                "Entitlements": permissions,
            }
            if mac:
                profile["ProvisionsAllDevices"] = True
            verify_profile(profile, platform, self.team, self.identifier, self.certificate)
            for change in [
                {"Platform": []}, {"TeamIdentifier": ["OTHER"]}, {"DeveloperCertificates": [b"another"]},
                {"ExpirationDate": now - timedelta(days=1)}, {"ProvisionedDevices": []},
                {"ProvisionsAllDevices": not mac}, {"Entitlements": permissions | {key: "other"}},
                {"Entitlements": permissions | {"get-task-allow": True}},
                {"Entitlements": permissions | {"keychain-access-groups": ["OTHER.*"]}},
            ]:
                with self.subTest(platform=platform, change=change), self.assertRaises(ValueError):
                    verify_profile(profile | change, platform, self.team, self.identifier, self.certificate)


if __name__ == "__main__":
    unittest.main()
