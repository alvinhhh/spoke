"""Offline checks for writer notices and Android package contents."""

import hashlib
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import warnings
from zipfile import ZipFile

if __package__:
    from . import android_writer, notices
else:
    import android_writer
    import notices


BASE = "App notices ©\n"
NOTICE = "assets/ThirdPartyNotices.txt"
LIBRARY = "lib/arm64-v8a/liblitert-lm.so"
WRITER = "lib/arm64-v8a/libisolated_writer.so"
ARM64 = b"\x7fELF\x02\x01" + bytes(10) + b"\x03\x00\xb7\x00" + bytes(44)
RUNTIME = ARM64 + b"synthetic-runtime"
JNI = ARM64 + b"Java_org_spoke_mail_IsolatedWriterNative_generate\0"
INDEX = "licenses/oss_licenses_index.txt"
UPSTREAM = {
    "LICENSE": b"Main\r\nlicense",
    "lib/android_arm64/liblitert-lm.so": RUNTIME,
    "lib/linux_x86_64/liblitert-lm.so": b"other platform",
    "licenses/a.html": b"<pre> A &amp; B </pre>",
    "licenses/b.html": b"<html><pre>One\n&lt;two&gt;</pre></html>",
    INDEX: b"b.html/First/Title\na.html/Second\n",
}
EXPECTED = (
    BASE + "\n\nLiteRT-LM 0.21.0\n" + android_writer.URL +
    "\n\nMain\nlicense\n\nFirst/Title\n\nOne\n<two>\n\nSecond\n\nA & B\n"
).encode("utf-8")
FILES = [(NOTICE, EXPECTED), (LIBRARY, RUNTIME), (WRITER, JNI)]


def write_zip(path, entries):
    with ZipFile(path, "w") as archive, warnings.catch_warnings():
        warnings.filterwarnings("ignore", "Duplicate name:", UserWarning)
        for name, data in entries:
            archive.writestr(name, data)


class AndroidWriterTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        base = self.root / "base.txt"
        base.write_bytes(BASE.encode("utf-8"))
        self.archive = self.root / android_writer.RUNTIME
        write_zip(self.archive, UPSTREAM.items())
        pin = hashlib.sha256(self.archive.read_bytes()).hexdigest()
        paths = patch.multiple(android_writer, CACHE=self.root, BASE=base, EXPECTED=pin)
        paths.start()
        self.addCleanup(paths.stop)
        offline = patch.object(android_writer.subprocess, "run", side_effect=AssertionError("offline only"))
        offline.start()
        self.addCleanup(offline.stop)

    def check(self, entries, suffix=".apk"):
        package = self.root / ("spoke" + suffix)
        write_zip(package, entries)
        return notices.check_package(notices.Audit("android"), package, BASE)

    def test_pinned_archive_and_exact_utf8(self):
        self.assertEqual(android_writer.runtime(offline=True), self.archive)
        with ZipFile(self.archive) as archive:
            self.assertEqual(android_writer.notices(archive).encode("utf-8"), EXPECTED)
        self.assertIsNone(android_writer.verify_bundle(RUNTIME, EXPECTED.decode("utf-8")))
        self.assertEqual(self.check(FILES), [])
        self.assertEqual(self.check([("base/" + name, data) for name, data in FILES], ".aab"), [])

    def test_direct_apk_matches_service_and_build_flag(self):
        package = self.root / "Spoke.apk"
        service = """    E: service (line=86)
      A: android:name(0x01010003)="org.spoke.mail.IsolatedWriterService"
      A: android:enabled(0x0101000e)=true
      A: android:exported(0x01010010)=false
      A: android:process(0x01010011)=":writer"
      A: android:isolatedProcess(0x010103a9)=true
"""
        write_zip(package, FILES)
        android_writer.check_apk(package, service, True)
        for manifest in ("", service * 2, service.replace(":writer", ":main")):
            with self.assertRaises(SystemExit):
                android_writer.check_apk(package, manifest, True)
        disabled = service.replace("enabled(0x0101000e)=true", "enabled(0x0101000e)=false")
        with self.assertRaisesRegex(SystemExit, "liblitert-lm.so"):
            android_writer.check_apk(package, disabled, False)
        for files in (FILES[1:], FILES[:-1], FILES + [FILES[1]], FILES + [("assets/test.litertlm", b"model")],
                      [(NOTICE, b"incomplete")] + FILES[1:]):
            write_zip(package, files)
            with self.assertRaises(SystemExit):
                android_writer.check_apk(package, service, True)

    def test_archive_is_reverified_even_when_package_bytes_match(self):
        with ZipFile(self.archive, "a") as archive:
            archive.writestr("extra.txt", b"changed")
        with self.assertRaisesRegex(SystemExit, "Unexpected LiteRT-LM archive"):
            self.check(FILES)

    def test_standard_build_needs_no_runtime(self):
        self.archive.unlink()
        standard = [(NOTICE, BASE.encode("utf-8"))]
        self.assertEqual(self.check(standard), [])
        self.assertEqual(self.check([("base/" + NOTICE, BASE.encode("utf-8"))], ".aab"), [])
        self.assertTrue(self.check(standard * 2))
        self.assertTrue(self.check(standard, ".aab"))
        self.assertTrue(self.check([]))
        self.assertTrue(self.check([(NOTICE, EXPECTED)]))
        with self.assertRaisesRegex(SystemExit, "Offline build needs"):
            self.check(FILES)

    def test_bundled_models_are_rejected_with_or_without_writer(self):
        model = ("assets/model.LiteRtLM", b"synthetic")
        self.assertTrue(self.check(FILES + [model]))
        self.assertTrue(self.check([(NOTICE, BASE.encode("utf-8")), model]))

    def test_missing_or_duplicate_entry(self):
        for i, (name, data) in enumerate(FILES):
            with self.subTest(member=name):
                self.assertTrue(self.check(FILES[:i] + FILES[i + 1:]))
                self.assertTrue(self.check(FILES + [(name, data)]))
                self.assertTrue(self.check(FILES + [("other/" + name, data)]))

    def test_misplaced_entries_and_wrong_abi(self):
        for i, (name, data) in enumerate(FILES):
            with self.subTest(member=name):
                self.assertTrue(self.check(FILES[:i] + [("base/" + name, data)] + FILES[i + 1:]))
        self.assertTrue(self.check(FILES, ".aab"))
        self.assertTrue(self.check([(name.replace("arm64-v8a", "x86_64"), data) for name, data in FILES]))

    def test_wrong_bytes(self):
        for name, replacements in (
            (NOTICE, [BASE.encode("utf-8"), EXPECTED[:-1], EXPECTED.replace(b"\n", b"\r\n"),
                      EXPECTED + b"\xff"]),
            (LIBRARY, [b"", JNI, b"other platform", RUNTIME + b"extra"]),
            (WRITER, [b"", RUNTIME, JNI[:-1], JNI[1:], JNI.replace(b"\xb7", b"\x3e")]),
        ):
            for i, replacement in enumerate(replacements):
                with self.subTest(member=name, case=i):
                    self.assertTrue(self.check([(key, replacement if key == name else data)
                                                for key, data in FILES]))

    def test_incomplete_or_ambiguous_licenses(self):
        for member, replacement in (
            (INDEX, b"b.html/First\n"),
            (INDEX, b"a.html\nb.html/First\n"),
            ("licenses/a.html", b"<pre>&nbsp;</pre>"),
            ("licenses/a.html", b"<pre>text<b>embedded</b></pre>"),
            ("licenses/a.html", b"<pre>first</pre><pre>second</pre>"),
        ):
            with self.subTest(content=replacement):
                write_zip(self.archive, {**UPSTREAM, member: replacement}.items())
                with ZipFile(self.archive) as archive, self.assertRaises(SystemExit):
                    android_writer.notices(archive)
        write_zip(self.archive, [*UPSTREAM.items(), ("LICENSE", b"another license")])
        with ZipFile(self.archive) as archive, self.assertRaisesRegex(SystemExit, "repeated"):
            android_writer.notices(archive)
