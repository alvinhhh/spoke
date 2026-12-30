"""Synthetic publish, restore and cache. No SDK, network or real mailbox needed."""
import base64
import hashlib
import io
import json
import struct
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


def apphost(*, code=b"host", strings=b".NET 1.0", resources=b""):
    image = bytearray(512)
    image[:2] = b"MZ"
    struct.pack_into("<I", image, 60, 64)
    struct.pack_into("<4sHH", image, 64, b"PE\0\0", 0x8664, 3)
    struct.pack_into("<H", image, 84, 240)
    for index, (name, content) in enumerate(((b".text", code), (b".rdata", strings), (b".rsrc", resources))):
        struct.pack_into("<8sIIII", image, 328 + index * 40, name, len(content), (1 + index) * 4096,
                         len(content), len(image))
        image.extend(content)
    return bytes(image)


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
        self.package("Microsoft.NETCore.App.Runtime.win-x64", {
            "data/RuntimeList.xml": b'<FileList><File Path="native/Host.dll" /></FileList>',
            "native/Host.dll": b"runtime"}, pack=True)
        self.package("Microsoft.NETCore.App.Host.win-x64", {
            "runtimes/win-x64/native/apphost.exe": apphost()}, pack=True)
        self.files["SpokeMail.exe"] = apphost(resources=b"Spoke icon")
        self.runtime = {"tfm": "net1.0", "includedFrameworks": [{"name": "Microsoft.NETCore.App", "version": "1.0"}]}
        self.deps["libraries"]["Lib/1.0"] = {"type": "package", "sha512": "sha512-restore"}
        self.deps["libraries"]["runtimepack.Microsoft.NETCore.App.Runtime.win-x64/1.0"] = {"type": "runtimepack"}
        managed = {"lib/net/Dependency.dll": {}}
        self.assets["targets"]["net/win-x64"]["Lib/1.0"]["runtime"] = managed
        self.deps["targets"]["net/win-x64"]["Lib/1.0"] = {"runtime": managed}
        runtime_pack = "runtimepack.Microsoft.NETCore.App.Runtime.win-x64/1.0"
        self.deps["targets"]["net/win-x64"][runtime_pack] = {"native": {"Host.dll": {}}}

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
        self.files["SpokeMail.runtimeconfig.json"] = json.dumps({"runtimeOptions": self.runtime})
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

    def test_apphost_must_match_the_restored_host_pack_except_for_resources(self):
        for image in (apphost(code=b"stale code"), apphost(strings=b".NET 0.9"), b"", apphost()[:-1]):
            with self.subTest(size=len(image)):
                self.files["SpokeMail.exe"] = image
                with self.assertRaisesRegex(ValueError, "apphost"):
                    self.check()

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

    def test_required_component_resources_cannot_disappear(self):
        self.package("Microsoft.WindowsAppSDK.WinUI", {
            "runtimes-framework/win-x64/native/de-DE/Controls.dll.mui": b"translation",
            "metadata/Metadata.winmd": b"metadata",
            "runtimes-framework/win-x64/native/restartAgent.exe": b"helper",
            "runtimes-framework/win-x64/native/DeploymentAgent.exe": b"not for app-local use",
            "runtimes-framework/win-arm64/native/Foo.dll": b"other architecture",
        })
        self.files["restartAgent.exe"] = b"helper"
        self.assertEqual(self.check()["missing"], [])
        for name in ("de-DE/Controls.dll.mui", "Metadata.winmd", "restartAgent.exe"):
            with self.subTest(name=name):
                content = self.files.pop(name)
                self.assertEqual(self.check()["missing"], [name.casefold()])
                self.files[name] = content

    def test_unlisted_rust_crate_in_either_binary(self):
        self.inventory["parts"].append(dict(kind="crate", name="mail-parser", version="1.0.0"))
        for binary in ("spoke.dll", "spoke-handoff.exe"):
            with self.subTest(binary=binary):
                self.files[binary] = rb"registry\src\index.crates.io-test\mail-parser-1.0.0\src\lib.rs"
                self.check()
                self.files[binary] += b"\0registry/src/index.crates.io-test/mail-parser-1.0.1/src/lib.rs"
                with self.assertRaisesRegex(ValueError, binary + ".*mail-parser 1.0.1"):
                    self.check()
                self.files[binary] = b"project"

    def test_runtime_config_must_use_the_published_runtime(self):
        self.runtime["includedFrameworks"][0]["version"] = "1.1"
        with self.assertRaisesRegex(ValueError, "runtimeconfig"):
            self.check()

    def test_runtime_config_cannot_use_an_installed_framework(self):
        self.runtime["framework"] = self.runtime.pop("includedFrameworks")[0]
        with self.assertRaisesRegex(ValueError, "runtimeconfig"):
            self.check()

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
