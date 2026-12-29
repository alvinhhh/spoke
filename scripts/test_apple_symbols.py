"""Verify MSAL symbol attachment without Xcode, credentials or network access."""

import hashlib
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile

from apple_symbols import SYMBOLS, attach


class AppleSymbolTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.archive = self.root / "Spoke.xcarchive"
        self.symbols = self.archive / "dSYMs"
        self.symbols.mkdir(parents=True)
        self.target = self.symbols / "MSAL.framework.dSYM"
        self.dwarf = "Contents/Resources/DWARF/MSAL"

    def package(self, platform):
        name, _ = SYMBOLS[platform]
        path = self.root / name
        with zipfile.ZipFile(path, "w") as package:
            package.writestr(f"build/{platform}.xcarchive/dSYMs/{self.target.name}/{self.dwarf}", b"symbols")
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        return patch.dict(SYMBOLS, {platform: (name, digest)})

    def test_each_archived_slice_is_covered_and_repeat_skips_download(self):
        for platform in ("ios", "macos"):
            with self.subTest(platform=platform), self.package(platform), \
                    patch("apple_symbols.uuids") as uuids, patch("apple_symbols.subprocess.run") as run:
                app = self.archive / "Products/Applications/Spoke.app"
                if platform == "macos":
                    app /= "Contents"
                binary = app / "Frameworks/MSAL.framework/MSAL"
                uuids.side_effect = lambda path: ({"arm64": "device"} if path == binary
                                                  else {"arm64": "device", "x86_64": "intel"})
                attach(self.archive, platform, self.root)
                self.assertEqual((self.target / self.dwarf).read_bytes(), b"symbols")
                self.assertEqual(list(self.symbols.iterdir()), [self.target])
                self.assertEqual(uuids.call_args_list[0].args, (binary,))
                uuids.reset_mock()
                attach(self.archive, platform)
                run.assert_not_called()
                self.target.rename(self.root / platform)

    def test_corrupt_download_stays_out_of_archive(self):
        name, _ = SYMBOLS["ios"]
        (self.root / name).write_bytes(b"corrupt")
        with patch("apple_symbols.uuids", return_value={"arm64": "device"}), self.assertRaisesRegex(ValueError, "SHA-256"):
            attach(self.archive, "ios", self.root)
        self.assertEqual(list(self.symbols.iterdir()), [])

    def test_default_fetch_uses_the_platform_release_archive(self):
        def download(args, *, check):
            self.assertTrue(check)
            name = SYMBOLS["ios"][0]
            self.assertTrue(args[-1].endswith(f"/{name}"))
            Path(args[args.index("-o") + 1]).write_bytes((self.root / name).read_bytes())

        with self.package("ios"), patch("apple_symbols.uuids", return_value={"arm64": "device"}), \
                patch("apple_symbols.subprocess.run", side_effect=download) as run:
            attach(self.archive, "ios")
            run.assert_called_once()
            self.assertEqual((self.target / self.dwarf).read_bytes(), b"symbols")

    def test_reject_unmatched_or_missing_uuid(self):
        for app, symbols in [({}, {}), ({"arm64": "a"}, {"arm64": "b"}),
                             ({"arm64": "a", "x86_64": "b"}, {"arm64": "a"})]:
            with self.subTest(app=app), self.package("macos"), patch("apple_symbols.uuids", side_effect=[app, symbols]):
                with self.assertRaisesRegex(ValueError, "do not match"):
                    attach(self.archive, "macos", self.root)
                self.assertEqual(list(self.symbols.iterdir()), [])

    def test_existing_symbols_are_checked_and_never_replaced(self):
        self.target.mkdir()
        with patch("apple_symbols.uuids", side_effect=[{"arm64": "a"}, {"arm64": "b"}]), \
                self.assertRaisesRegex(ValueError, "do not match"):
            attach(self.archive, "ios")
        self.assertEqual(list(self.target.iterdir()), [])
