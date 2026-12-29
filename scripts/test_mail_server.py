"""Exercise GreenMail downloads without network access or a JDK."""

import hashlib
import importlib.util
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("mail_server", Path(__file__).parent / "mail-server/test.py")
server = importlib.util.module_from_spec(spec)
spec.loader.exec_module(server)


class MailServerDownload(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.work = root / "work"
        self.work.mkdir()
        self.jar = root / server.JAR.name
        self.calls = []
        config = patch.multiple(server, JAR=self.jar, DIGEST=hashlib.sha256(b"verified").hexdigest())
        config.start()
        self.addCleanup(config.stop)

    def fetch(self, *responses):
        replies = iter(responses)

        def download(args):
            self.calls.append(args[-3])
            path = Path(args[-1])
            self.assertFalse(path.exists())
            code, payload = next(replies)
            path.write_bytes(payload)
            return subprocess.CompletedProcess(args, code)

        with patch.object(server.subprocess, "run", download):
            server.greenmail(self.work)

    def test_first_download_and_offline_reuse(self):
        self.fetch((0, b"verified"))
        self.fetch()
        self.assertEqual(len(self.calls), 1)
        self.assertEqual(self.jar.read_bytes(), b"verified")

    def test_partial_download_then_mirror(self):
        self.fetch((22, b"partial"), (0, b"verified"))
        self.assertEqual(self.jar.read_bytes(), b"verified")
        primary, mirror = self.calls
        self.assertTrue(primary.startswith("https://repo.maven.apache.org/"))
        self.assertTrue(mirror.startswith("https://maven-central.storage-download.googleapis.com/"))
        self.assertEqual(primary.split("/", 3)[3], mirror.split("/", 3)[3])

    def test_failed_downloads_never_populate_the_cache(self):
        with self.assertRaises(subprocess.CalledProcessError):
            self.fetch((22, b""), (28, b"partial"))
        self.assertFalse(self.jar.exists())
        self.assertEqual(list(self.work.iterdir()), [])

    def test_digest_mismatch_stops_at_either_source_or_cache(self):
        for failures in [(), ((22, b""),)]:
            with self.assertRaisesRegex(RuntimeError, "checksum mismatch"):
                self.fetch(*failures, (0, b"corrupt"))
            self.assertFalse(self.jar.exists())
            (self.work / self.jar.name).unlink()
        self.jar.write_bytes(b"corrupt")
        with self.assertRaisesRegex(RuntimeError, "checksum mismatch"):
            self.fetch()
