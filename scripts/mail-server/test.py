#!/usr/bin/env python3
"""Run with python3 scripts/mail-server/test.py (JDK 21, curl and Rust required)."""
import hashlib
import os
from pathlib import Path
import secrets
import shutil
import signal
import subprocess
import tempfile
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
# The repository ignores build directories even on a fresh checkout.
CACHE = ROOT / ".local/mailserver/build"
VERSION = "2.1.18"
JAR = CACHE / f"greenmail-standalone-{VERSION}.jar"
# Pinned from the Maven Central .jar.sha256 sidecar. Check cached copies too.
DIGEST = "8f019f365616fd530a0ca68460a29bd65df646301f89ac4b762981813f0d1387"
TESTS = [
    ("spoke-sync", "standard::tls::real_server::smtp_delivery_over_imap_and_pop3"),
    ("spoke-core", "online::standard::tests::greenmail::reply_through_outbox_after_restart"),
    ("spoke-core", "online::standard::tests::greenmail::shared::reply_all_after_one_account_loses_access"),
    ("spoke-core", "online::standard::tests::greenmail::shared::separate_deliveries_across_restarts"),
]


def greenmail(work):
    source = JAR
    if not source.exists():
        source = work / JAR.name
        path = f"maven2/com/icegreen/greenmail-standalone/{VERSION}/{JAR.name}"
        # Shared runners can exhaust the download quota on Maven Central.
        for host in ("repo.maven.apache.org", "maven-central.storage-download.googleapis.com"):
            result = subprocess.run(["curl", "-qfsS", "--max-time", "90",
                                     f"https://{host}/{path}", "-o", source])
            if result.returncode == 0:
                break
            source.unlink(missing_ok=True)
        result.check_returncode()
    if hashlib.sha256(source.read_bytes()).hexdigest() != DIGEST:
        raise RuntimeError("GreenMail checksum mismatch")
    if source != JAR:
        source.replace(JAR)


def identity(work):
    (work / "store-password").write_text(secrets.token_hex(24))
    # Keep the two-account exchange independent of the crash and forwarding tests.
    for name, count in (("users", 5), ("shared", 3), ("individual", 3)):
        users = [f"{secrets.token_hex(12)}@example.test\n{secrets.token_hex(24)}\n" for _ in range(count)]
        (work / name).write_text("".join(users))
    store = ["-alias", "mail", "-storetype", "PKCS12", "-keystore", "server.p12",
             "-storepass:file", "store-password"]
    subprocess.run(["keytool", "-genkeypair", *store, "-keyalg", "EC", "-validity", "1",
                    "-dname", "CN=mail.example.test", "-ext", "SAN=dns:mail.example.test",
                    "-ext", "EKU=serverAuth"], cwd=work, check=True)
    subprocess.run(["keytool", "-exportcert", *store, "-file", "server.der"], cwd=work, check=True)


def run_test(work):
    cargo = shutil.which("cargo") or Path.home() / ".cargo/bin/cargo"
    with subprocess.Popen(
        ["java", "-Djava.awt.headless=true", "-Djava.net.preferIPv4Stack=true",
         "-cp", JAR, HERE / "MailServer.java"], cwd=work, stdin=subprocess.PIPE,
        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
    ) as server:
        try:
            deadline = time.monotonic() + 20
            while not (work / "ports").exists():
                if server.poll() is not None or time.monotonic() >= deadline:
                    raise RuntimeError("GreenMail failed to start")
                time.sleep(0.05)
            for package, test in TESTS:
                result = subprocess.run(
                    [cargo, "test", "--offline", "--locked", "-j2", "-p", package,
                     "--lib", test, "--", "--ignored", "--exact"],
                    cwd=ROOT, env={**os.environ, "SPOKE_MAIL_TEST_DIR": str(work)},
                    stdout=subprocess.PIPE, text=True, timeout=300,
                )
                print(result.stdout, end="")
                result.check_returncode()
                if "test result: ok. 1 passed;" not in result.stdout:
                    raise RuntimeError("Mail server test did not run")
        finally:
            server.stdin.close()
            try:
                server.wait(timeout=10)
            except subprocess.TimeoutExpired:
                server.kill()
                raise
        if server.returncode:
            raise RuntimeError("GreenMail did not exit cleanly")


def terminate(signum, _frame):
    # Unwind the server and temporary directory contexts on termination.
    raise SystemExit(128 + signum)


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, terminate)
    os.umask(0o077)
    CACHE.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=CACHE) as directory:
        work = Path(directory)
        greenmail(work)
        identity(work)
        run_test(work)
