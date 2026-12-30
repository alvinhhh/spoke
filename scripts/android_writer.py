#!/usr/bin/env python3
"""Build the optional arm64 CPU writer and its notices. No model is bundled."""

import argparse
import hashlib
import html
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import tempfile
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[1]
RUNTIME = "litert_lm_c_api-1.2.0.zip"
URL = f"https://github.com/google-ai-edge/LiteRT-LM/releases/download/v0.21.0/{RUNTIME}"
EXPECTED = "798d425d570e70a2d505e64e22658cd7791cbc449259e2b40b15c0268faf03b7"
SONAME = "liblitert-lm.so"
CACHE = ROOT / "target" / "android-writer"
CPP = ROOT / "native/android/app/src/main/cpp"
BASE = ROOT / "notices/android/ThirdPartyNotices.txt"


def verify(path: Path):
    digest = hashlib.sha256()
    with path.open("rb") as data:
        for block in iter(lambda: data.read(1024 * 1024), b""):
            digest.update(block)
    if digest.hexdigest() != EXPECTED:
        raise SystemExit(f"Unexpected LiteRT-LM archive. Remove {path} and download it again.")


def runtime(offline: bool) -> Path:
    CACHE.mkdir(parents=True, exist_ok=True)
    path = CACHE / RUNTIME
    if not path.is_file():
        if offline:
            raise SystemExit(f"Offline build needs {path}. Run python3 scripts/android_writer.py --fetch first.")
        with tempfile.TemporaryDirectory(dir=CACHE) as tmp:
            download = Path(tmp) / RUNTIME
            subprocess.run(["curl", "-qfsSL", "--proto", "=https", "--proto-redir", "=https",
                            "--retry", "2", "-o", download, URL], check=True)
            verify(download)
            download.replace(path)
    verify(path)
    return path


def notices(archive: ZipFile):
    # Each upstream HTML document contains one preformatted license.
    # Keep the full text in the order of the supplied index.
    files = [item.filename for item in archive.infolist() if not item.is_dir()]
    if len(files) != len(set(files)):
        raise SystemExit("The LiteRT-LM archive contains repeated files.")
    result = [BASE.read_text(encoding="utf-8"), "LiteRT-LM 0.21.0\n" + URL,
              archive.read("LICENSE").decode("utf-8")]
    index = archive.read("licenses/oss_licenses_index.txt").decode("utf-8")
    seen = set()
    for entry in index.splitlines():
        name, _, title = entry.partition("/")
        if not name or not title.strip():
            raise SystemExit("Malformed LiteRT-LM license index.")
        member = "licenses/" + name
        blocks = re.findall(r"<pre>(.*?)</pre>", archive.read(member).decode("utf-8"), re.S)
        text = html.unescape(blocks[0]).strip() if len(blocks) == 1 else ""
        if not text or "<" in blocks[0]:
            raise SystemExit(f"Review the updated third-party notice {member}.")
        result.extend([title, text])
        seen.add(member)
    if not seen or seen != {item for item in files if item.endswith(".html")}:
        raise SystemExit("The upstream license index is incomplete.")
    return "\n\n".join(result).replace("\r\n", "\n").replace("\r", "\n") + "\n"


def verify_bundle(library, notice, *, package=None, library_path=None, writer_path=None,
                  notice_path=None, writer=None):
    """Check packaged files against the pinned archive without downloading anything."""
    if package is not None:
        prefix = "base/" if package.suffix.lower() == ".aab" else ""
        lib = prefix + "lib/arm64-v8a/"
        if (library_path != lib + SONAME or writer_path != lib + "libisolated_writer.so"
                or notice_path != prefix + "assets/ThirdPartyNotices.txt"):
            return "unexpected Android writer file location"
        # Gradle also checks program headers and segment alignment.
        if (not writer or len(writer) < 64 or writer[:6] != b"\x7fELF\x02\x01"
                or writer[16:20] != b"\x03\x00\xb7\x00"
                or b"Java_org_spoke_mail_IsolatedWriterNative_generate\0" not in writer):
            return "expected an ARM64 writer shared library with the JNI entry point"
    with ZipFile(runtime(offline=True)) as archive:
        if library != archive.read("lib/android_arm64/" + SONAME):
            return "unexpected LiteRT-LM library"
        if isinstance(notice, str):
            notice = notice.encode("utf-8")
        if notice != notices(archive).encode("utf-8"):
            return "missing or modified LiteRT-LM notices"
    return None


def check_apk(package: Path, manifest: str, enabled: bool):
    """Compare the compiled app flag, merged service declaration and APK contents."""
    services = re.findall(r"(?m)^ +E: service .*\n((?: +A: .*\n?)*)", manifest)
    workers = []
    for service in services:
        attrs = dict(re.findall(r'android:(\w+)\([^)]*\)="?([^"\s]+)', service))
        if attrs.get("name") == "org.spoke.mail.IsolatedWriterService":
            workers.append(attrs)
    if len(workers) != 1 or workers[0].get("enabled") != str(enabled).lower():
        raise SystemExit("Writer service does not match WRITER_INCLUDED.")
    if (workers[0].get("isolatedProcess") != "true" or workers[0].get("exported") != "false"
            or workers[0].get("process") != ":writer"):
        raise SystemExit("Expected a private, isolated writer service.")
    with ZipFile(package) as apk:
        names = apk.namelist()
        if any(name.lower().endswith(".litertlm") for name in names):
            raise SystemExit("Do not bundle a model in the APK.")
        prefix = "lib/arm64-v8a/"
        for lib in (SONAME, "libisolated_writer.so"):
            copies = [name for name in names if name.rsplit("/", 1)[-1] == lib]
            if copies != ([prefix + lib] if enabled else []):
                raise SystemExit(f"{lib} does not match WRITER_INCLUDED.")
        if enabled:
            notice = "assets/ThirdPartyNotices.txt"
            if names.count(notice) != 1:
                raise SystemExit("Expected one writer notice file.")
            failure = verify_bundle(apk.read(prefix + SONAME), apk.read(notice), package=package,
                                    library_path=prefix + SONAME, writer_path=prefix + "libisolated_writer.so",
                                    notice_path=notice, writer=apk.read(prefix + "libisolated_writer.so"))
            if failure:
                raise SystemExit(failure)


def build(archive: ZipFile, ndk: Path, output: Path):
    host = {"Darwin": "darwin", "Linux": "linux", "Windows": "windows"}[platform.system()]
    compiler = "clang++.exe" if host == "windows" else "clang++"
    clang = ndk / f"toolchains/llvm/prebuilt/{host}-x86_64/bin/{compiler}"
    if not clang.is_file():
        raise SystemExit(f"Android NDK compiler missing at {clang}")
    license_text = notices(archive)
    with tempfile.TemporaryDirectory(dir=CACHE) as tmp:
        staging = Path(tmp)
        inc = staging / "include"
        lib = staging / "jni/arm64-v8a"
        inc.mkdir()
        lib.mkdir(parents=True)
        for item in archive.namelist():
            if re.fullmatch(r"include/[a-z_]+\.h", item):
                (staging / item).write_bytes(archive.read(item))
        (lib / SONAME).write_bytes(archive.read("lib/android_arm64/" + SONAME))
        subprocess.run([
            str(clang), "--target=aarch64-linux-android29", "-std=c++17", "-O2", "-fPIC", "-shared",
            "-fvisibility=hidden", "-fvisibility-inlines-hidden", "-fno-exceptions", "-fno-rtti",
            "-fstack-protector-strong", "-D_FORTIFY_SOURCE=2", "-Wall", "-Wextra", "-Werror", "-Wconversion",
            "-isystem", str(inc), str(CPP / "isolated_writer.cpp"), "-L" + str(lib), "-llitert-lm",
            "-static-libstdc++", "-Wl,-soname,libisolated_writer.so", "-Wl,--no-undefined",
            "-Wl,-z,max-page-size=16384", "-Wl,-z,relro,-z,now", "-Wl,--exclude-libs,ALL",
            "-o", str(lib / "libisolated_writer.so"),
        ], check=True)
        target = output / "jni" / "arm64-v8a"
        target.mkdir(parents=True, exist_ok=True)
        for name in (SONAME, "libisolated_writer.so"):
            shutil.copyfile(lib / name, target / name)
        (output / "ThirdPartyNotices.txt").write_bytes(license_text.encode("utf-8"))


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("--offline", action="store_true")
    args.add_argument("--fetch", action="store_true", help="Only cache and verify the runtime")
    args.add_argument("--ndk", type=Path, default=os.environ.get("ANDROID_NDK_HOME"))
    args.add_argument("--output", type=Path)
    opts = args.parse_args()
    if not opts.fetch and (not opts.ndk or not opts.output):
        args.error("supply --ndk and --output, or use --fetch")
    with ZipFile(runtime(opts.offline)) as runtime_archive:
        if not opts.fetch:
            build(runtime_archive, opts.ndk, opts.output)
