"""Check Mac downloads without invoking Apple services."""

import importlib.util
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
from unittest.mock import call, patch

spec = importlib.util.spec_from_file_location("mac_download", Path(__file__).with_name("package-macos.py"))
download = importlib.util.module_from_spec(spec)
spec.loader.exec_module(download)


class DirectDownload(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.app = self.root / "Spoke.app"
        self.app.mkdir()
        (self.app / "Spoke").write_bytes(b"program")
        (self.app / "Spoke").chmod(0o755)
        self.output = self.root / "Spoke.zip"

    def ditto(self, args, *, check):
        self.assertTrue(check)
        self.assertEqual(args[0], "ditto")
        if args[1] == "-c":
            args[-1].write_bytes(b"zip")
        else:
            shutil.copytree(self.app, args[-1] / "Spoke.app")

    @patch.object(download, "verify", return_value=("1.0.0", "1"))
    def test_zip_assesses_the_extracted_copy(self, verify):
        with patch.object(subprocess, "run") as run:
            def command(args, *, check):
                if args[0] == "ditto":
                    self.ditto(args, check=check)

            run.side_effect = command
            download.package_zip(self.app, self.output, {})
            extracted = verify.call_args.args[0]
            self.assertNotEqual(extracted, self.app)
            self.assertEqual(run.call_args_list[-2:], [
                call(["xcrun", "stapler", "validate", extracted], check=True),
                call(["spctl", "--assess", "--type", "execute", "--verbose=4", extracted], check=True),
            ])
            self.assertEqual(self.output.read_bytes(), b"zip")
            with self.assertRaises(ValueError):
                download.package_zip(self.app, self.output, {})

    @patch.object(download, "verify", return_value=("1.0.0", "1"))
    def test_rejected_or_changed_copy_leaves_no_zip(self, _verify):
        for mode in ("changed", "extra", "stapler", "spctl"):
            with self.subTest(mode=mode), patch.object(subprocess, "run") as run:
                def command(args, *, check):
                    if args[0] == "ditto":
                        self.ditto(args, check=check)
                        if args[1] == "-x" and mode == "changed":
                            (args[-1] / "Spoke.app" / "Spoke").write_bytes(b"different")
                        if args[1] == "-x" and mode == "extra":
                            (args[-1] / "other").touch()
                    elif mode in args:
                        raise subprocess.CalledProcessError(1, args)

                run.side_effect = command
                error = ValueError if mode in ("changed", "extra") else subprocess.CalledProcessError
                with self.assertRaises(error):
                    download.package_zip(self.app, self.output, {})
                self.assertEqual(list(self.root.iterdir()), [self.app])

    def test_image_requires_its_own_ticket(self):
        image = self.root / "Spoke.dmg"
        with patch.object(subprocess, "run") as run:
            download.check_policy(image, image=True)
            self.assertEqual(run.call_args_list, [
                call(["xcrun", "stapler", "validate", image], check=True),
                call(["spctl", "--assess", "--type", "open", "--context", "context:primary-signature",
                      "--verbose=4", image], check=True),
            ])
