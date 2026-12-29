"""Offline checks for preparing a native app with public OAuth identifiers."""

import plistlib
import tempfile
import unittest
from pathlib import Path

from apple_registration import check


def settings(ios=False):
    google = "123456-" + "example.apps.googleusercontent.com"
    values = dict(
        SPOKE_DISTRIBUTION="1",
        SPOKE_APPLE_SPEC="registered.yml",
        SPOKE_GOOGLE_CLIENT_ID=google,
        SPOKE_MICROSOFT_CLIENT_ID="a0000000-0000-4000-8000-000000000001",
        DEVELOPMENT_TEAM="TESTSIGN01",
    )
    if ios:
        values["SPOKE_GOOGLE_REVERSE_ID"] = ".".join(reversed(google.split(".")))
    return values


class RegistrationTests(unittest.TestCase):
    def test_callback_probe_is_mobile_and_isolated(self):
        options = {"SPOKE_CALLBACK_PROBE": "1"}
        check("simulator", "Release", options)
        check("ios", "Debug", options)
        for target, overrides in [
            ("macos", {}), ("simulator", {"SPOKE_BENCHMARK": "1"}),
            ("simulator", {"SPOKE_APPLE_SPEC": "registered.yml"}),
            ("ios", settings(ios=True)), ("ios", {"SPOKE_SAMPLE": "1"}),
        ]:
            with self.assertRaises(ValueError):
                check(target, "Release", {**options, **overrides})

    def test_development_without_ids(self):
        for env in ({}, {"SPOKE_APPLE_SPEC": "registered.yml"}):
            for platform in ("simulator", "macos", "test", "ios"):
                check(platform, "Debug", env)

    def test_removed_sample_build_never_opens_saved_mail(self):
        for target in ("macos", "ios", "simulator", "test"):
            for value in ("1", "true", ""):
                with self.subTest(target=target, value=value), self.assertRaises(ValueError):
                    check(target, "Debug", {"SPOKE_SAMPLE": value})

    def test_distribution_excludes_test_modes(self):
        for platform, config in (("simulator", "Release"), ("macos", "Debug"), ("test", "Release")):
            with self.subTest(platform=platform), self.assertRaises(ValueError):
                check(platform, config, settings(platform == "simulator"))
        for name, invalid in (
            ("SPOKE_SAMPLE", "1"), ("SPOKE_BENCHMARK", "1"),
            ("SPOKE_RUST_PROFILE", "debug"), ("SPOKE_APPLE_SPEC", "project.yml"),
            ("SPOKE_DISTRIBUTION", "true"), ("DEVELOPMENT_TEAM", "a"),
        ):
            with self.subTest(name=name), self.assertRaises(ValueError):
                check("macos", "Release", {**settings(), name: invalid})

    def test_rejects_malformed_identifiers(self):
        for name, bad in (
            ("SPOKE_GOOGLE_CLIENT_ID", ""),
            ("SPOKE_GOOGLE_CLIENT_ID", "1-test.apps.googleusercontent.com.invalid"),
            ("SPOKE_GOOGLE_CLIENT_ID", "1-$(FOO).apps.googleusercontent.com"),
            ("SPOKE_MICROSOFT_CLIENT_ID", ""),
            ("SPOKE_MICROSOFT_CLIENT_ID", "00000000-0000-0000-0000-000000000000"),
            ("SPOKE_MICROSOFT_CLIENT_ID", "not-a-uuid"),
            ("DEVELOPMENT_TEAM", ""),
        ):
            with self.subTest(name=name, value=bad), self.assertRaises(ValueError):
                check("macos", "Release", {**settings(), name: bad})
        with self.assertRaises(ValueError):
            check("macos", "Debug", {"SPOKE_GOOGLE_CLIENT_ID": settings()["SPOKE_GOOGLE_CLIENT_ID"]})

    def test_callbacks_are_platform_specific(self):
        with self.assertRaises(ValueError):
            check("ios", "Release", settings())
        with self.assertRaises(ValueError):
            check("ios", "Release", {**settings(True), "SPOKE_GOOGLE_REVERSE_ID": "com.example.wrong"})
        env = settings(True)
        env["SPOKE_GOOGLE_CLIENT_ID"] = "123-invalid_scheme.apps.googleusercontent.com"
        env["SPOKE_GOOGLE_REVERSE_ID"] = ".".join(reversed(env["SPOKE_GOOGLE_CLIENT_ID"].split(".")))
        with self.assertRaisesRegex(ValueError, "scheme"):
            check("ios", "Release", env)
        with self.assertRaises(ValueError):
            check("macos", "Release", settings(True))

    def test_check_finished_app_not_just_build_settings(self):
        for ios in (False, True):
            with self.subTest(ios=ios), tempfile.TemporaryDirectory() as directory:
                env = settings(ios)
                app = Path(directory) / "Spoke.app"
                bundle = app if ios else app / "Contents"
                resources = bundle if ios else bundle / "Resources"
                resources.mkdir(parents=True)
                identifier = "org.spoke.mail" if ios else "org.spoke.mail.mac"
                schemes = ["msauth." + identifier]
                if ios:
                    schemes.append(env["SPOKE_GOOGLE_REVERSE_ID"])
                info = dict(
                    CFBundleIdentifier=identifier,
                    CFBundleExecutable="Spoke",
                    CFBundleURLTypes=[dict(CFBundleURLSchemes=schemes)],
                    SpokeGoogleClientID=env["SPOKE_GOOGLE_CLIENT_ID"],
                    SpokeMicrosoftClientID=env["SPOKE_MICROSOFT_CLIENT_ID"],
                )

                def verify(**replace):
                    (bundle / "Info.plist").write_bytes(plistlib.dumps({**info, **replace}))
                    check("ios" if ios else "macos", "Release", env, app)

                executable = bundle / "Spoke" if ios else bundle / "MacOS/Spoke"
                files = {
                    executable: b"spoke.v1.mail",
                    bundle / "Frameworks/MSAL.framework/MSAL": b"test",
                    resources / "ThirdPartyNotices.txt": b"test",
                    resources / "PrivacyInfo.xcprivacy": (
                        Path(__file__).resolve().parents[1] / "native/apple/Spoke/PrivacyInfo.xcprivacy"
                    ).read_bytes(),
                }
                if not ios:
                    files[bundle / "MacOS/spoke-handoff"] = b"test"
                for path, data in files.items():
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_bytes(data)
                verify()
                manifest = resources / "PrivacyInfo.xcprivacy"
                privacy = plistlib.loads(files[manifest])
                manifest.write_bytes(plistlib.dumps(privacy, fmt=plistlib.FMT_BINARY))
                verify()
                privacy["NSPrivacyAccessedAPITypes"][0].pop("NSPrivacyAccessedAPITypeReasons")
                manifest.write_bytes(plistlib.dumps(privacy))
                with self.assertRaisesRegex(ValueError, "PrivacyInfo"):
                    verify()
                manifest.write_bytes(files[manifest])
                if not ios:
                    helper = bundle / "MacOS/spoke-signin"
                    notices = resources / "LocalSignInNotices.txt"
                    env["SPOKE_DISTRIBUTION"] = "0"
                    with self.assertRaisesRegex(ValueError, "helper"):
                        verify()
                    helper.write_bytes(b"test")
                    helper.chmod(0o755)
                    with self.assertRaisesRegex(ValueError, "notices"):
                        verify()
                    notices.write_bytes(b"test")
                    verify()
                    env["SPOKE_DISTRIBUTION"] = "1"
                    with self.assertRaisesRegex(ValueError, "Unexpected local"):
                        verify()
                    helper.unlink()
                    notices.unlink()
                for invalid in (b"", b"spoke.v1.benchmark", b"spoke.v1.callback",
                                b"spoke.v1.mail:benchmarkSeed", b"spoke.v1.mail:synthetic-probe-client"):
                    executable.write_bytes(invalid)
                    with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                        verify()
                executable.write_bytes(files[executable])
                for patch in (
                    {"CFBundleExecutable": "Test"},
                    {"SpokeGoogleClientID": ""}, {"SpokeMicrosoftClientID": "unexpected"},
                    {"SpokeBenchmarkBuild": "test"}, {"SpokeBenchmarkFixture": "test"},
                    {"CFBundleIdentifier": "org.spoke.mail.sample"},
                    {"CFBundleURLTypes": [{"CFBundleURLSchemes": schemes + schemes}]},
                    {"CFBundleURLTypes": [{"CFBundleURLSchemes": schemes[:-1]}]},
                ):
                    with self.subTest(patch=patch), self.assertRaises(ValueError):
                        verify(**patch)
                for path, data in files.items():
                    path.unlink()
                    with self.subTest(missing=path.name), self.assertRaises(ValueError):
                        verify()
                    path.write_bytes(data)


if __name__ == "__main__":
    unittest.main()
