import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


class AppleBuildTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        (self.root / "native/apple").mkdir(parents=True)
        scripts = self.root / "scripts"
        scripts.mkdir()
        self.build = scripts / "build-apple.sh"
        shutil.copyfile(Path(__file__).with_name(self.build.name), self.build)
        (scripts / "apple_registration.py").touch()

        # Only expose the tools needed by this fixture, even on a Mac with Xcode.
        (scripts / "python3").symlink_to(sys.executable)
        for tool in ("dirname", "rm", "cmp", "shasum"):
            if path := shutil.which(tool):
                (scripts / tool).symlink_to(path)
        for name in ("build-rust.sh", "xcodegen", "xcodebuild"):
            stub = scripts / name
            stub.write_text(
                '#!/bin/sh\n'
                'printf "%s %s\\n" "${0##*/}" "$*" >> "$LOG"\n'
                'if [ "${0##*/}" = build-rust.sh ]; then\n'
                '  [ "$CARGO_TARGET_DIR" = "$EXPECTED_TARGET" ] || exit 1\n'
                '  exit "${RUST_STATUS:-0}"\n'
                'fi\n'
            )
            stub.chmod(0o755)

        for target in ("", "aarch64-apple-ios", "aarch64-apple-ios-sim"):
            for profile in ("release", "debug"):
                library = self.root / "target" / target / profile / "libspoke.a"
                library.parent.mkdir(parents=True)
                library.write_bytes(b"stale")

    def invoke(self, *args, **settings):
        log = self.root / "calls"
        log.write_text("")
        env = {
            "PATH": str(self.build.parent),
            "LOG": str(log),
            "CARGO_TARGET_DIR": str(self.root / "unrelated"),
            "EXPECTED_TARGET": str(self.root / "target"),
            "SPOKE_SIMULATOR_ID": "12345678-1234-1234-1234-123456789abc",
            **settings,
        }
        result = subprocess.run(
            ["/bin/bash", self.build, *args], cwd=self.root, env=env,
            capture_output=True, text=True,
        )
        return result, [line.split() for line in log.read_text().splitlines()]

    def test_refreshes_existing_library_before_project_generation(self):
        for platform, rust, suite in (
            ("macos", "macos", None),
            ("ios", "ios", None),
            ("simulator", "simulator", None),
            ("test", "macos", "SpokeTests"),
            ("test-simulator", "simulator", "SpokeMobileTests"),
        ):
            for profile in ("release", "debug"):
                with self.subTest(platform=platform, profile=profile):
                    settings = {} if profile == "release" else {"SPOKE_RUST_PROFILE": profile}
                    args = ["Debug", "Example/testOne"] if suite else ["Release"]
                    result, calls = self.invoke(platform, *args, **settings)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(
                        [c[0] for c in calls], ["build-rust.sh", "xcodegen", "xcodebuild"]
                    )
                    self.assertEqual(calls[0][1:], [rust, profile])
                    self.assertIn(f"SPOKE_RUST_PROFILE={profile}", calls[-1])
                    self.assertEqual(calls[-1][-1], "test" if suite else "build")
                    if suite:
                        self.assertIn(f"-only-testing:{suite}/Example/testOne", calls[-1])

    def test_rust_failure_stops_before_xcode(self):
        result, calls = self.invoke("ios", RUST_STATUS="17")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(calls, [["build-rust.sh", "ios", "release"]])

    def test_rejects_invalid_test_inputs_before_building(self):
        for args, settings in (
            (("test", "Debug", "Bad/name/extra"), {}),
            (("macos", "Debug", "Example"), {}),
            (("test-simulator", "Release"), {}),
            (("test-simulator", "Debug"), {"SPOKE_SIMULATOR_ID": "invalid"}),
        ):
            with self.subTest(args=args):
                result, calls = self.invoke(*args, **settings)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertEqual(calls, [])


if __name__ == "__main__":
    unittest.main()
