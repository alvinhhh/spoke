"""Exercise signed feeds and install-on-quit with Spoke's Sparkle distribution."""

from http.server import BaseHTTPRequestHandler, HTTPServer
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import uuid

import release_updates as updates


@unittest.skipUnless(sys.platform == "darwin" and os.environ.get("SPARKLE_TEST_BIN"),
                     "Set SPARKLE_TEST_BIN to the bin directory in the macOS Sparkle distribution.")
class MacFeedTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.tools = Path(os.environ["SPARKLE_TEST_BIN"]).resolve()
        self.bundle = "org.spoke.feed-test." + uuid.uuid4().hex
        self.addCleanup(subprocess.run, ["defaults", "delete", self.bundle], capture_output=True)
        self.addCleanup(shutil.rmtree, Path.home() / "Library/Caches" / self.bundle, ignore_errors=True)
        self.probe = self.compile("Probe", self.tools.parent, "scripts/mac-feed/Probe.swift")
        self.public = subprocess.check_output([self.probe, "--generate"], cwd=self.root, text=True).strip()
        self.signer = updates.Signer.__new__(updates.Signer)
        self.signer.command = [self.tools / "sign_update", "--ed-key-file", self.root / "seed"]
        self.archive = self.root / updates.MAC
        self.requests = []
        self.responses = {}

        class Feed(BaseHTTPRequestHandler):
            def log_message(self, *_args):
                pass

            def do_GET(handler):
                key = handler.path.split("?")[0]
                self.requests.append(key)
                if key not in self.responses:
                    return handler.send_error(404)
                payload = self.responses[key]
                handler.send_response(200)
                handler.send_header("Content-Type", "application/zip" if key.endswith(".zip") else "application/xml")
                handler.send_header("Content-Length", str(len(payload)))
                handler.send_header("Cache-Control", "no-store")
                handler.end_headers()
                handler.wfile.write(payload)

        server = HTTPServer(("127.0.0.1", 0), Feed)
        self.addCleanup(server.server_close)
        self.base = f"http://127.0.0.1:{server.server_port}"
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(thread.join)
        self.addCleanup(server.shutdown)

    def compile(self, name, rpath, *sources):
        binary = self.root / name
        subprocess.run(["xcrun", "swiftc", "-swift-version", "5", "-F", self.tools.parent,
                        "-Xlinker", "-rpath", "-Xlinker", rpath,
                        *(updates.ROOT / path for path in sources), "-o", binary], check=True)
        return binary

    def app(self, name, binary, path, **settings):
        app = self.root / name / "Contents"
        (app / "MacOS").mkdir(parents=True)
        shutil.copy2(binary, app / "MacOS" / binary.name)
        info = plistlib.loads((updates.ROOT / "native/apple/MacUpdates.plist").read_bytes())
        info.update(CFBundleExecutable=binary.name, CFBundleName=app.parent.stem,
                    CFBundleIdentifier=self.bundle, CFBundleVersion="10", CFBundleShortVersionString="1.0.3",
                    CFBundlePackageType="APPL", SUPublicEDKey=self.public, SUFeedURL=self.base + path,
                    NSAppTransportSecurity={"NSAllowsLocalNetworking": True})
        info.update(settings)
        (app / "Info.plist").write_bytes(plistlib.dumps(info))
        return app.parent

    def feed(self, identity=None, *, local=False, signed=True):
        xml = updates.appcast("1.0.10", "20", ["Keep drafts after an update."],
                              self.signer.sign(self.archive), self.archive.stat().st_size)
        xml = xml.replace(b"org.spoke.mail.mac", (identity or self.bundle).encode())
        if local:
            url = "https://github.com/alvinhhh/spoke/releases/download/v1.0.10/" + updates.MAC
            self.assertIn(url.encode(), xml)
            xml = xml.replace(url.encode(), (self.base + "/package.zip").encode())
        if not signed:
            return xml
        path = self.root / updates.FEED
        path.write_bytes(xml)
        self.signer.sign(path)
        return path.read_bytes()

    def test_signed_update_and_rejections(self):
        self.archive.write_bytes(b"Test package. Never installed.")
        original = self.feed()
        self.responses.update({
            "/valid": original,
            "/edited": original.replace(b"Keep drafts", b"Drop drafts"),
            "/other": self.feed(self.bundle + ".different"),
            "/unsigned": self.feed(signed=False),
        })
        for name in ("valid", "edited", "other", "unsigned"):
            with self.subTest(name=name):
                app = self.app(name + ".app", self.probe, "/" + name, LSBackgroundOnly=True,
                               SUEnableAutomaticChecks=False, SUAutomaticallyUpdate=False)
                result = subprocess.run([app / "Contents/MacOS/Probe"], timeout=25, capture_output=True,
                                        text=True, cwd=self.root)
                self.assertEqual(self.requests, ["/" + name])
                self.requests.clear()
                self.assertEqual(result.returncode, 0 if name == "valid" else 8, result.stdout + result.stderr)
                if name != "valid":
                    self.assertRegex(result.stdout, r"SUSparkleErrorDomain (1000|3001|3002)")

    def prepare_install(self):
        binary = self.compile("Install", "@executable_path/../Frameworks",
                              "native/apple/Spoke/MacUpdates.swift", "scripts/mac-feed/Install.swift")
        name = "SpokeFeedTest-" + self.bundle.split(".")[-1] + ".app"
        installed = self.app(name, binary, "/feed", LSUIElement=True)
        new = self.app("new/" + name, binary, "/feed", LSUIElement=True,
                       CFBundleVersion="20", CFBundleShortVersionString="1.0.10")
        for app in (installed, new):
            subprocess.run(["ditto", self.tools.parent / "Sparkle.framework",
                            app / "Contents/Frameworks/Sparkle.framework"], check=True)
            subprocess.run(["codesign", "--force", "--sign", "-", "--timestamp=none", app], check=True)
        subprocess.run(["ditto", "-c", "-k", "--keepParent", new, self.archive], check=True)
        self.responses["/feed"] = self.feed(local=True)
        self.responses["/package.zip"] = self.archive.read_bytes()
        (self.root / "seed").unlink()

        return installed

    def launch(self, installed, expected=0):
        result = subprocess.run([installed / "Contents/MacOS/Install"], timeout=45,
                                capture_output=True, text=True, cwd=self.root)
        self.assertEqual(result.returncode, expected, result.stdout + result.stderr)
        return result.stdout

    def test_changed_package_is_rejected_before_installation(self):
        installed = self.prepare_install()
        archive = self.responses["/package.zip"]
        self.responses["/package.zip"] = archive[:-1] + bytes([archive[-1] ^ 1])
        self.assertRegex(self.launch(installed, expected=2), r"SUSparkleErrorDomain (3001|3002)")
        info = plistlib.loads((installed / "Contents/Info.plist").read_bytes())
        self.assertEqual(info["CFBundleVersion"], "10")
        self.assertEqual(self.requests, ["/feed", "/package.zip"])

    def test_auto_update_survives_canceled_quit_and_waits_for_draft(self):
        installed = self.prepare_install()
        self.assertIn("Canceled quit", self.launch(installed))
        # Sparkle replaces the bundle in a separate process after the old one has exited.
        deadline = time.monotonic() + 20
        while time.monotonic() < deadline:
            try:
                info = plistlib.loads((installed / "Contents/Info.plist").read_bytes())
                if info["CFBundleVersion"] == "20":
                    break
            except FileNotFoundError:
                pass
            time.sleep(0.1)
        else:
            self.fail("Sparkle did not install the update on quit")
        self.assertEqual(info["CFBundleIdentifier"], self.bundle)
        self.assertEqual(info["CFBundleShortVersionString"], "1.0.10")
        subprocess.run(["codesign", "--verify", "--deep", "--strict", installed], check=True)
        self.assertIn("Reopened draft", self.launch(installed))
        self.assertEqual(self.requests, ["/feed", "/package.zip"])


if __name__ == "__main__":
    unittest.main()
