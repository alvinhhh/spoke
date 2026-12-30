"""Offline checks for the notices that each installed app can actually read."""
import hashlib
import json
import os
from pathlib import Path, PureWindowsPath
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

if __package__:
    from . import notices
else:
    import notices


class NoticeTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)

    def test_nuget_notice_order_matches_on_windows_and_posix(self):
        class PackagePath(type(self.root)):
            def __lt__(self, other):
                return PureWindowsPath(self) < PureWindowsPath(other)

        (self.root / "example.nuspec").write_text(
            '<package><metadata><license type="expression">MIT</license></metadata></package>')
        (self.root / "tools").mkdir()
        paths = ["NOTICE.txt", "license.txt", "tools/NOTICE.txt"]
        for path in reversed(paths):
            (self.root / path).write_text(path)
        audit = notices.Audit("windows")
        notices.add_nuget(audit, "Example", "1.0.0", PackagePath(self.root), True)
        self.assertEqual([title for title, _ in audit.parts[0].texts],
                         [f"{path} in Example 1.0.0" for path in paths])

    def test_bundled_notices_must_be_at_the_lookup_path(self):
        name = "ThirdPartyNotices.txt"
        for app, prefix in (("macos", "Spoke.app/Contents/Resources/"),
                            ("ios", "Payload/Spoke.app/"), ("windows", "")):
            with self.subTest(app=app):
                audit = notices.Audit(app)
                package = self.root / ("Spoke.ipa" if app == "ios" else "Spoke.zip")

                def check(*paths):
                    with ZipFile(package, "w") as archive:
                        for path in paths:
                            archive.writestr(path + name, b"notices")
                    return notices.check_package(audit, package, "notices")

                self.assertEqual(check(prefix), [])
                self.assertTrue(check("unused/"))
                self.assertTrue(check(prefix, "unused/"))

    def test_unpacked_apple_products(self):
        for app, prefix in (("macos", "Contents/Resources"), ("ios", "")):
            with self.subTest(app=app):
                bundle = self.root / app / "Spoke.app"
                folder = bundle / prefix
                folder.mkdir(parents=True)
                (folder / "ThirdPartyNotices.txt").write_text("notices")
                self.assertEqual(notices.check_package(notices.Audit(app), bundle, "notices"), [])

    def test_android_resolved_versions_and_platform(self):
        project = self.root / "native/android/app"
        report = project / "build/outputs/sdk-dependencies/release/sdkDependencies.txt"
        report.parent.mkdir(parents=True)
        script = project / "build.gradle.kts"
        script.write_text('val bom = platform("androidx.compose:compose-bom:1.0")\nimplementation("example:widget")\n')
        license_text = (notices.ROOT / "LICENSE").read_bytes()

        def resolve(version):
            folder = self.root / "caches/modules-2/files-2.1/example/widget" / version / "artifacts"
            folder.mkdir(parents=True)
            artifact = folder / "widget.jar"
            with ZipFile(artifact, "w") as jar:
                jar.writestr("LICENSE", license_text)
                jar.writestr("version", version)
            (folder / "widget.pom").write_text(
                "<project><licenses><license><name>Apache 2.0</name></license></licenses></project>")
            digest = "".join(f"\\{b:03o}" for b in hashlib.sha256(artifact.read_bytes()).digest())
            report.write_text(
                'library {\n  groupId: "androidx.compose"\n  artifactId: "compose-bom"\n  version: "1.0"\n}\n'
                'library {\n  groupId: "example"\n  artifactId: "widget"\n'
                f'  version: "{version}"\n  sha256: "{digest}"\n}}\n')
            return artifact

        def inspect():
            audit = notices.Audit("android")
            with patch.object(notices, "ROOT", self.root), patch.dict(os.environ, GRADLE_USER_HOME=str(self.root)):
                notices.add_android(audit)
            return audit

        resolve("1.0")
        previous = inspect()
        self.assertEqual(previous.problems, [])
        artifact = resolve("1.1")
        current = inspect()
        self.assertEqual(current.problems, [])
        old, new = (json.loads(notices.render(audit)[1]) for audit in (previous, current))
        errors, _ = notices.compare(old, new, release=False)
        self.assertIn("example:widget 1.1 is new", errors)

        script.write_text(script.read_text().replace("compose-bom:1.0", "compose-bom:2.0"))
        self.assertTrue(any("compose-bom:2.0" in issue for issue in inspect().problems))
        artifact.write_bytes(b"changed")
        with self.assertRaisesRegex(notices.Problem, "example:widget:1.1"):
            inspect()


if __name__ == "__main__":
    unittest.main()
