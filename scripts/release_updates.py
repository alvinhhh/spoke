"""Create signed update assets alongside verified public packages. Does not publish."""

import argparse
import base64
import datetime
import hashlib
import html
import json
import plistlib
import re
import subprocess
import tempfile
import xml.etree.ElementTree as XML
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ACCOUNT = "org.spoke.mail.releases"
KEY = (ROOT / "crates/bridge/src/updates/public-key.txt").read_text().strip()
FEED = "Spoke-mac.xml"
MANIFEST = "Spoke-updates.json"
MAC = "Spoke-mac-arm64.zip"
WINDOWS = "Spoke-Setup.exe"
PORTABLE = "Spoke-win-x64.zip"
SPARKLE = "http://www.andymatuschak.org/xml-namespaces/sparkle"
XML.register_namespace("sparkle", SPARKLE)


def require(ok, message):
    if not ok:
        raise ValueError(message)


def version_number(version):
    require(isinstance(version, str), "Use a stable version like 1.0.3.")
    match = re.fullmatch(r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)", version, re.ASCII)
    require(match and max(map(int, match.groups())) <= 65535, "Use a stable version like 1.0.3.")
    return tuple(map(int, match.groups()))


def release_entry(section):
    title, *lines = section.splitlines()
    version, _, date = title.partition(" - ")
    require(datetime.date.fromisoformat(date).isoformat() == date, "Use a YYYY-MM-DD release date.")
    notes = [line[2:] for line in lines if line.startswith("- ")]
    require(0 < len(notes) <= 32 and all(0 < len(line.strip()) and len(line.encode()) <= 1000
            and line.isprintable() for line in notes), "Write 1–32 short, plain-text changes.")
    require(all(not line.strip() or line.startswith("- ") for line in lines), "Put each change on a single line.")
    return version_number(version), date, notes


def changes(version, text):
    entries = text.split("\n## ")[1:]
    require(entries and entries[0].startswith(version + " - "), "Date the new release at the top of CHANGELOG.md.")
    newest, date, notes = release_entry(entries[0])
    for section in entries[1:]:
        older, previous_date, _ = release_entry(section)
        require(older < newest, "List each release once in CHANGELOG.md, newest first.")
        require(previous_date <= date, "An older release has a later date in CHANGELOG.md.")
        newest, date = older, previous_date
    return notes


def packages(version, paths):
    allowed = {WINDOWS, PORTABLE, MAC, f"Spoke-{version}-android-arm64.apk"}
    files = {}
    for path in paths:
        require(path.name in allowed and path.name not in files and not path.is_symlink() and path.is_file(),
                f"Missing, repeated or unexpected package {path.name}.")
        size = path.stat().st_size
        require(0 < size <= 1024**3, f"Invalid file size for {path.name}.")
        with path.open("rb") as file:
            digest = hashlib.file_digest(file, "sha256").hexdigest()
        files[path.name] = {"name": path.name, "size": size, "sha256": digest}
    require(files, "Supply at least one verified package.")
    return files


def verify_packages(version, paths, *, previous_apk=None, previous_mac=None):
    """Inspect the finished downloads before asking the Keychain to sign their hashes."""
    expected = packages(version, paths)
    assets = {path.name: path.resolve() for path in paths}
    if MAC in assets:
        require(previous_mac and previous_mac.is_file() and not previous_mac.samefile(assets[MAC]),
                "Supply the previous public Mac ZIP with --previous-mac.")
        mac_build(assets[MAC], version, KEY, previous_mac)
        with tempfile.TemporaryDirectory() as tmp:
            subprocess.run(["ditto", "-x", "-k", assets[MAC], tmp], check=True)
            app = Path(tmp) / "Spoke.app"
            subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
            subprocess.run(["xcrun", "stapler", "validate", app], check=True)
    else:
        require(previous_mac is None, "Use --previous-mac only with a new Mac ZIP.")
    apk = assets.get(f"Spoke-{version}-android-arm64.apk")
    if apk:
        require(previous_apk and previous_apk.is_file() and not previous_apk.samefile(apk),
                "Supply the previous public Android download with --previous-apk.")
        subprocess.run([ROOT / "scripts/package-android.sh", "verify", apk,
                        "--previous", previous_apk.resolve(), "--update-version", version], cwd=ROOT, check=True)
    else:
        require(previous_apk is None, "Use --previous-apk only with a new Android package.")
    if PORTABLE in assets:
        with zipfile.ZipFile(assets[PORTABLE]) as archive:
            deps = json.loads(archive.read("SpokeMail.deps.json"))
            require(deps["runtimeTarget"]["name"].endswith("/win-x64")
                    and "SpokeMail/" + version in deps["libraries"], "Wrong portable Windows version or architecture.")
            require(all(name in archive.namelist() for name in ("SpokeMail.exe", "spoke.dll", "ThirdPartyNotices.txt")),
                    "Incomplete Windows ZIP.")
    if WINDOWS in assets:
        require(PORTABLE in assets and assets[PORTABLE].parent == assets[WINDOWS].parent,
                "Keep setup beside the matching portable ZIP and include both Windows downloads.")
        subprocess.run(["pwsh", "-NoProfile", "-File", ROOT / "native/windows/installer/direct/verify.ps1",
                        "-Archive", assets[PORTABLE], "-Output", assets[WINDOWS].parent], cwd=ROOT, check=True)
    require(expected == packages(version, paths), "A package changed during verification.")
    return expected


def mac_info(path, *, require_sparkle):
    with zipfile.ZipFile(path) as archive:
        info_path = "Spoke.app/Contents/Info.plist"
        require(archive.namelist().count(info_path) == 1, "Expected one Spoke.app in the Mac ZIP.")
        info = plistlib.loads(archive.read(info_path))
        if require_sparkle:
            require("Spoke.app/Contents/Frameworks/Sparkle.framework/Versions/B/Sparkle" in archive.namelist(),
                    "The Mac app must include Sparkle.")
    require(info.get("CFBundleIdentifier") == "org.spoke.mail.mac", "Check the Mac bundle identifier.")
    build = info.get("CFBundleVersion")
    require(isinstance(build, str) and re.fullmatch("[1-9][0-9]*", build), "Use a numeric Mac build number.")
    return info


def mac_build(path, version, key, previous=None):
    info = mac_info(path, require_sparkle=True)
    require(info["CFBundleShortVersionString"] == version
            and info.get("SUFeedURL") == "https://github.com/alvinhhh/spoke/releases/latest/download/Spoke-mac.xml"
            and info.get("SUPublicEDKey") == key and info.get("SUVerifyUpdateBeforeExtraction") is True
            and info.get("SURequireSignedFeed") is True and info.get("SURequireFeedBundleIdentifier") is True
            and info.get("SUEnableAutomaticChecks") is True and info.get("SUAutomaticallyUpdate") is True
            and info.get("SUScheduledCheckInterval") == 21600
            and info.get("SUSignedFeedFailureExpirationInterval") == 0,
            "Check the Mac identity, version and update settings.")
    build = info["CFBundleVersion"]
    # Sparkle compares build numbers. A new display version alone cannot trigger an update.
    prior_build = 4
    if previous is not None:
        prior = mac_info(previous, require_sparkle=False)
        require(version_number(prior.get("CFBundleShortVersionString")) < version_number(version),
                "Raise the Mac version above the previous public release.")
        require(prior.get("SUPublicEDKey", key) == key, "The previous Mac app expects another signing key.")
        prior_build = max(prior_build, int(prior["CFBundleVersion"]))
    require(int(build) > prior_build, f"Raise the Mac build number above {prior_build}.")
    return build


def appcast(version, build, notes, signature, size):
    tag = "{" + SPARKLE + "}"
    root = XML.Element("rss", version="2.0")
    channel = XML.SubElement(root, "channel")
    XML.SubElement(channel, "title").text = "Spoke"
    XML.SubElement(channel, tag + "bundleIdentifier").text = "org.spoke.mail.mac"
    item = XML.SubElement(channel, "item")
    XML.SubElement(item, "title").text = f"Spoke {version}"
    XML.SubElement(item, tag + "version").text = build
    XML.SubElement(item, tag + "shortVersionString").text = version
    XML.SubElement(item, tag + "minimumSystemVersion").text = "14.0"
    XML.SubElement(item, "description").text = "<ul>" + "".join(f"<li>{html.escape(line)}</li>" for line in notes) + "</ul>"
    XML.SubElement(item, "enclosure", {
        "url": f"https://github.com/alvinhhh/spoke/releases/download/v{version}/{MAC}",
        tag + "edSignature": signature, "length": str(size), "type": "application/octet-stream",
    })
    XML.indent(root)
    return XML.tostring(root, encoding="utf-8", xml_declaration=True)


class Signer:
    def __init__(self, tools):
        public = subprocess.check_output([tools / "generate_keys", "--account", ACCOUNT, "-p"], text=True).strip()
        require(public == KEY, "The signing key does not match the one in Spoke.")
        self.command = [tools / "sign_update", "--account", ACCOUNT]

    def sign(self, path):
        if path.name == FEED:
            subprocess.run([*self.command, path], check=True)
            subprocess.run([*self.command, "--verify", path], check=True)
            return None
        signature = subprocess.check_output([*self.command, "-p", path], text=True).strip()
        require(len(base64.b64decode(signature, validate=True)) == 64, "No Ed25519 signature.")
        subprocess.run([*self.command, "--verify", path, signature], check=True)
        return signature


def prepare(version, paths, notes, output, signer, verified=None):
    files = packages(version, paths)
    require(verified is None or files == verified, "A package changed after verification.")
    require(not output.exists(), "Choose a new folder for the signed files.")
    with tempfile.TemporaryDirectory() as tmp:
        directory = Path(tmp)
        if MAC in files:
            path = next(path for path in paths if path.name == MAC)
            build = mac_build(path, version, KEY)
            feed = directory / FEED
            feed.write_bytes(appcast(version, build, notes, signer.sign(path), files[MAC]["size"]))
            signer.sign(feed)
        payload = json.dumps({"format": "org.spoke.mail.updates.v1", "version": version, "changes": notes,
                              "packages": list(files.values())}, separators=(",", ":"), ensure_ascii=False)
        data = directory / "payload.json"
        data.write_bytes(payload.encode())
        signature = signer.sign(data)
        require(files == packages(version, paths), "A package changed while signing.")
        envelope = json.dumps({"payload": payload, "signature": signature}, ensure_ascii=False).encode() + b"\n"
        require(len(envelope) <= 65536, "Shorten the release notes.")
        output.mkdir(parents=True)
        if MAC in files:
            (output / FEED).write_bytes(feed.read_bytes())
        (output / MANIFEST).write_bytes(envelope)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True)
    parser.add_argument("--sparkle-bin", type=Path, required=True, help="Sparkle 2.11.2 bin directory")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--previous-apk", type=Path, help="Previous public APK, required for an Android update")
    parser.add_argument("--previous-mac", type=Path, help="Previous public Mac ZIP, required for a Mac update")
    parser.add_argument("packages", type=Path, nargs="+")
    args = parser.parse_args()
    try:
        notes = changes(args.version, (ROOT / "CHANGELOG.md").read_text())
        verified = verify_packages(args.version, args.packages, previous_apk=args.previous_apk,
                                   previous_mac=args.previous_mac)
        prepare(args.version, args.packages, notes, args.output, Signer(args.sparkle_bin), verified)
    except (ValueError, KeyError, OSError, zipfile.BadZipFile, subprocess.CalledProcessError) as error:
        parser.error(str(error))
    print(f"Prepared signed metadata for v{args.version}. Upload the files in {args.output} with the verified packages.")


if __name__ == "__main__":
    main()
