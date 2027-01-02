"""Check the generated feed with the same Sparkle framework shipped by Spoke."""

from http.server import BaseHTTPRequestHandler, HTTPServer
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile
import threading
import unittest
import uuid

import release_updates as updates


@unittest.skipUnless(sys.platform == "darwin" and os.environ.get("SPARKLE_TEST_BIN"),
                     "Set SPARKLE_TEST_BIN to the bin directory in the macOS Sparkle distribution.")
class MacFeedTests(unittest.TestCase):
    def test_signed_update_and_rejections(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            tools = Path(os.environ["SPARKLE_TEST_BIN"]).resolve()
            probe = root / "Probe"
            subprocess.run(["xcrun", "swiftc", "-swift-version", "5", "-F", tools.parent, "-Xlinker", "-rpath",
                            "-Xlinker", tools.parent, updates.ROOT / "scripts/mac-feed/Probe.swift", "-o", probe],
                           check=True)
            public = subprocess.check_output([probe, "--generate"], cwd=root, text=True).strip()
            signer = updates.Signer.__new__(updates.Signer)
            signer.command = [tools / "sign_update", "--ed-key-file", root / "seed"]
            bundle = "org.spoke.feed-test." + uuid.uuid4().hex
            self.addCleanup(subprocess.run, ["defaults", "delete", bundle], capture_output=True)
            zip_file = root / updates.MAC
            zip_file.write_bytes(b"Test package. Never installed.")
            xml = updates.appcast("1.0.10", "20", ["Keep drafts after an update."],
                                  signer.sign(zip_file), zip_file.stat().st_size)

            def signed(identity):
                path = root / updates.FEED
                path.write_bytes(xml.replace(b"org.spoke.mail.mac", identity.encode()))
                signer.sign(path)
                return path.read_bytes()

            original = signed(bundle)
            responses = {
                "/valid": original,
                "/edited": original.replace(b"Keep drafts", b"Drop drafts"),
                "/other": signed(bundle + ".different"),
                "/unsigned": xml.replace(b"org.spoke.mail.mac", bundle.encode()),
            }
            requests = []

            class Feed(BaseHTTPRequestHandler):
                def log_message(self, *_args):
                    pass

                def do_GET(self):
                    key = self.path.split("?")[0]
                    requests.append(key)
                    if key not in responses:
                        return self.send_error(404)
                    payload = responses[key]
                    self.send_response(200)
                    self.send_header("Content-Type", "application/xml")
                    self.send_header("Content-Length", str(len(payload)))
                    self.send_header("Cache-Control", "no-store")
                    self.end_headers()
                    self.wfile.write(payload)

            with HTTPServer(("127.0.0.1", 0), Feed) as server:
                thread = threading.Thread(target=server.serve_forever, daemon=True)
                thread.start()
                try:
                    for name in ("valid", "edited", "other", "unsigned"):
                        with self.subTest(name=name):
                            app = root / (name + ".app") / "Contents"
                            (app / "MacOS").mkdir(parents=True)
                            shutil.copy2(probe, app / "MacOS/Probe")
                            info = plistlib.loads((updates.ROOT / "native/apple/MacUpdates.plist").read_bytes())
                            info.update(CFBundleExecutable="Probe", CFBundleName="SpokeUpdateFixture",
                                        CFBundleIdentifier=bundle, CFBundleVersion="10",
                                        CFBundleShortVersionString="1.0.3", CFBundlePackageType="APPL",
                                        LSBackgroundOnly=True, SUPublicEDKey=public, SUEnableAutomaticChecks=False,
                                        SUFeedURL=f"http://127.0.0.1:{server.server_port}/{name}",
                                        SUAutomaticallyUpdate=False, NSAppTransportSecurity={"NSAllowsLocalNetworking": True})
                            (app / "Info.plist").write_bytes(plistlib.dumps(info))
                            result = subprocess.run([app / "MacOS/Probe"], timeout=25, capture_output=True,
                                                    text=True, cwd=root)
                            self.assertEqual(requests, ["/" + name])
                            requests.clear()
                            self.assertEqual(result.returncode, 0 if name == "valid" else 8,
                                             result.stdout + result.stderr)
                            if name != "valid":
                                self.assertRegex(result.stdout, r"SUSparkleErrorDomain (1000|3001|3002)")
                finally:
                    server.shutdown()
                    thread.join()


if __name__ == "__main__":
    unittest.main()
