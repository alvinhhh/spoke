"""Synthetic publish, restore and cache. No SDK, network or real mailbox needed."""
import base64
import hashlib
import io
import json
import tempfile
import unittest
import zipfile
from contextlib import redirect_stdout
from pathlib import Path

if __package__:
    from . import windows_package_files as verifier
else:
    import windows_package_files as verifier


def archive(files):
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w") as output:
        for name, data in files.items():
            output.writestr(name, data)
    return buffer.getvalue()


class WindowsPackageTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.inventory = dict(app="windows", target="x86_64-pc-windows-msvc",
                              bundle_sha256=hashlib.sha256(b"notices").hexdigest(), parts=[])
        self.assets = {"packageFolders": {str(self.root): {}}, "libraries": {}, "targets": {"net/win-x64": {}},
                       "project": {"frameworks": {"net": {"downloadDependencies": []}}}}
        self.deps = {"libraries": {}, "targets": {"net/win-x64": {}}}
        self.files = {name: b"project" for name in verifier.PROJECT}
        self.files.update({"ThirdPartyNotices.txt": b"notices", "Dependency.dll": b"managed",
                           "Host.dll": b"runtime", "resources.pri": b"index",
                           "de-DE/Controls.dll.mui": b"translation", "Metadata.winmd": b"metadata"})
        self.package(verifier.RUNTIME, {verifier.MSIX: archive({
            "resources.pri": b"index", "de-DE/Controls.dll.mui": b"translation", "Dependency.dll": b"wrong"
        })})
        self.package("Lib", {"lib/net/Dependency.dll": b"managed", "metadata/Metadata.winmd": b"metadata"})
        self.package("Runtime", {"data/RuntimeList.xml": b'<FileList><File Path="native/Host.dll" /></FileList>',
                                 "native/Host.dll": b"runtime"}, pack=True)
        self.deps["libraries"]["Lib/1.0"] = {"type": "package", "sha512": "sha512-restore"}
        self.deps["libraries"]["runtimepack.Runtime/1.0"] = {"type": "runtimepack"}
        managed = {"lib/net/Dependency.dll": {}}
        self.assets["targets"]["net/win-x64"]["Lib/1.0"]["runtime"] = managed
        self.deps["targets"]["net/win-x64"]["Lib/1.0"] = {"runtime": managed}
        self.deps["targets"]["net/win-x64"]["runtimepack.Runtime/1.0"] = {"native": {"Host.dll": {}}}

    def package(self, name, files, pack=False):
        self.inventory["parts"].append(dict(kind="nuget", name=name, version="1.0"))
        if pack:
            self.assets["project"]["frameworks"]["net"]["downloadDependencies"].append(
                {"name": name, "version": "[1.0, 1.0]"})
        else:
            self.assets["targets"]["net/win-x64"][name + "/1.0"] = {"type": "package"}
            self.assets["libraries"][name + "/1.0"] = {"sha512": "restore"}
        folder = self.root / name.lower() / "1.0"
        folder.mkdir(parents=True)
        (folder / ".nupkg.metadata").write_text('{"contentHash":"restore"}')
        files[name + ".nuspec"] = f"<package><metadata><id>{name}</id><version>1.0</version></metadata></package>"
        data = archive(files)
        path = folder / f"{name.lower()}.1.0.nupkg"
        path.write_bytes(data)
        path.with_suffix(".nupkg.sha512").write_text(base64.b64encode(hashlib.sha512(data).digest()).decode())

    def check(self):
        self.files[verifier.DEPS] = json.dumps(self.deps)
        package, assets, inventory = (self.root / p for p in ("app.zip", "project.assets.json", "inventory.json"))
        package.write_bytes(archive(self.files))
        assets.write_text(json.dumps(self.assets))
        inventory.write_text(json.dumps(self.inventory))
        return verifier.audit(package, assets, inventory)

    def test_matches_include_nested_resources_and_restore_paths(self):
        report = self.check()
        self.assertEqual(report["counts"], {"declared": 2, "msix": 2, "additional": 1})
        self.assertEqual(report["missing"] + report["uncovered"], [])
        files = {item["file"]: item for item in report["matches"]}
        self.assertEqual(files["Host.dll"]["source"], "native/Host.dll")
        self.assertEqual(files["resources.pri"]["source"], verifier.MSIX + "!resources.pri")

    def test_wrong_bytes_cannot_fall_back_to_another_package(self):
        self.files["Dependency.dll"] = b"wrong"  # Identical file in the MSIX, wrong declared owner.
        self.files["SpokeMail.other.dll"] = b"extra"
        self.files["fr-FR/Controls.dll.mui"] = b"translation"
        del self.files["Host.dll"]
        report = self.check()
        self.assertEqual(report["missing"], ["host.dll"])
        self.assertEqual({item["file"] for item in report["uncovered"]},
                         {"Dependency.dll", "SpokeMail.other.dll", "fr-FR/Controls.dll.mui"})

    def test_duplicate_or_unsafe_paths(self):
        for name in ("dependency.DLL", "../Dependency.dll", "Alias.dll.", "subdir\\file.dll", "File.dll:stream"):
            with self.subTest(name=name), self.assertRaises(ValueError):
                self.files[name] = b"managed"
                self.check()
            del self.files[name]

    def test_changed_notice(self):
        self.files["ThirdPartyNotices.txt"] += b"changed"
        with self.assertRaisesRegex(ValueError, "ThirdPartyNotices"):
            self.check()

    def test_inventory_does_not_cover_restored_version(self):
        self.inventory["parts"][1]["version"] = "2.0"
        with self.assertRaisesRegex(ValueError, "Not restored"):
            self.check()

    def test_uninventoried_dependency(self):
        del self.inventory["parts"][1]
        with self.assertRaisesRegex(ValueError, "Uninventoried"):
            self.check()

    def test_runtime_pack_requires_an_exact_restore_version(self):
        self.assets["project"]["frameworks"]["net"]["downloadDependencies"][0]["version"] = "[1.0, 2.0]"
        with self.assertRaisesRegex(ValueError, "Not restored"):
            self.check()

    def test_ci_fails_on_altered_nested_resource(self):
        self.files["resources.pri"] = b"changed"
        self.check()
        output = io.StringIO()
        with redirect_stdout(output):
            status = verifier.main([str(self.root / "app.zip"), "--assets", str(self.root / "project.assets.json"),
                                    "--inventory", str(self.root / "inventory.json"), "--json"])
        self.assertEqual(status, 1)
        self.assertEqual([entry["file"] for entry in json.loads(output.getvalue())["uncovered"]], ["resources.pri"])

    def test_restore_and_publish_must_agree(self):
        self.deps["libraries"]["Lib/1.0"]["sha512"] = "sha512-changed"
        with self.assertRaisesRegex(ValueError, "Published hash"):
            self.check()

    def test_cache_and_restore_must_agree(self):
        self.assets["libraries"]["Lib/1.0"]["sha512"] = "changed"
        with self.assertRaisesRegex(ValueError, "Restore hash"):
            self.check()

    def test_package_archive_integrity(self):
        with (self.root / "lib/1.0/lib.1.0.nupkg").open("ab") as package:
            package.write(b"changed")
        with self.assertRaisesRegex(ValueError, "Archive hash"):
            self.check()


if __name__ == "__main__":
    unittest.main()
