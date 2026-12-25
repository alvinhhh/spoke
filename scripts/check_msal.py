#!/usr/bin/env python3
"""Compare MSAL's registered Apple builds with the pinned source and license notices."""

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = "microsoft-authentication-library-for-objc"
# Binaries before Xcode removes other slices and signs the bundle.
SLICES = {
    "macos": ("macos-arm64_x86_64", "1035503661ec8c7a6020b6de57404d127b021e54200d0daf9d1b3e790a9a9568"),
    "ios": ("ios-arm64", "6a91f19f7112418ab70ab7cc33d9df34fdeaea45c3e1b3dfaedbc51bbd4ab2f2"),
    "simulator": ("ios-arm64_x86_64-simulator", "f7f45ddaf5011ca1222f8d876453441ba6286535ffec3fdf9a4e58bf43a0f15e"),
}


def run(*args, data=None):
    return subprocess.run(args, text=True, input=data, stdout=subprocess.PIPE, check=True).stdout.strip()


def require(ok, message):
    if not ok:
        raise SystemExit(f"MSAL review required. {message}")


def sources(directory):
    checkout = directory / "checkouts" / PACKAGE
    lock = json.loads((ROOT / "native/apple/Package.resolved").read_text())
    version = next(p["state"] for p in lock["pins"] if p["identity"] == PACKAGE)
    require(run("git", "-C", checkout, "rev-parse", "HEAD") == version["revision"], "Unexpected checkout.")
    shared = checkout / "MSAL/IdentityCore"
    commit = run("git", "-C", checkout, "rev-parse", "HEAD:MSAL/IdentityCore")
    require(run("git", "-C", shared, "rev-parse", "HEAD") == commit, "Unexpected IdentityCore checkout.")
    reviewed = json.loads((ROOT / "notices/reviewed.json").read_text())
    entry = next(item for item in reviewed["swift"] if item["identity"] == PACKAGE)
    require(entry["version"] == version["version"] and commit in entry["note"], "Unreviewed dependency.")
    for source, notice in [(checkout, "microsoft-mit.txt"), (shared, "msal-common.txt")]:
        original = run("git", "-C", source, "show", "HEAD:LICENSE")
        stored = (ROOT / "notices/upstream" / notice).read_text().strip()
        require(original == stored and notice in entry["texts"], f"Missing or changed {notice}.")
    # The release also contains three classes from these test support files.
    names = set()
    core = shared / "IdentityCore"
    roots = [checkout / "MSAL/src", core / "src", core / "IdentityCoreSwift",
             checkout / "MSAL/test/unit/utils/MSALDevicePopManagerUtil.m",
             core / "tests/mocks/MSIDExternalSSOContextMock.m"]
    for root in roots:
        paths = [root] if root.is_file() else root.rglob("*")
        for file in paths:
            if file.suffix in (".m", ".mm", ".h", ".swift"):
                names.update(re.findall(r"(?:@implementation|@interface|\bclass)\s+(\w+)", file.read_text()))
    return names


def uuids(path):
    result = re.findall(r"UUID: ([\dA-Fa-f-]+) \((\w+)\)", run("xcrun", "dwarfdump", "--uuid", path))
    return {arch: value for value, arch in result}


def verify(directory, platform, declared, app=None):
    folder, sha = SLICES[platform]
    framework = directory / "artifacts" / PACKAGE / "MSAL/MSAL.xcframework" / folder / "MSAL.framework/MSAL"
    require(hashlib.sha256(framework.read_bytes()).hexdigest() == sha, f"New {platform} binary.")
    symbols = run("xcrun", "nm", "-arch", "arm64", "-Uj", framework)
    classes = set(re.findall(r"^_OBJC_CLASS_\$_(\S+)$", symbols, re.M))
    swift = {item for item in classes if item.startswith("_Tt")}
    require(swift and classes - swift, "Could not read the Swift and Objective-C classes.")
    decoded = run("xcrun", "swift-demangle", "--compact", data="\n".join(sorted(swift))).splitlines()
    require(len(decoded) == len(swift) and all(name.startswith("MSAL.") for name in decoded),
            "Unexpected Swift module.")
    missing = (classes - swift | {name.rsplit(".", 1)[1] for name in decoded}) - declared
    require(not missing, f"Unknown classes in {platform}: {sorted(missing)}")
    links = run("xcrun", "otool", "-arch", "arm64", "-L", framework).splitlines()[1:]
    allowed = {"@rpath/MSAL.framework/Versions/A/MSAL", "@rpath/MSAL.framework/MSAL"}
    for line in links:
        name = line.split()[0]
        require(name in allowed or name.startswith(("/usr/lib/", "/System/Library/")), f"Linked {name}.")
    if app:
        bundle = app / "Contents" if platform == "macos" else app
        reference = uuids(framework)
        embedded = uuids(bundle / "Frameworks/MSAL.framework/MSAL")
        require(embedded and embedded.items() <= reference.items(), "Embedded framework UUID mismatch.")
    print(f"{platform} MSAL {len(classes)} classes accounted for, both licenses present.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("packages", type=Path, help="SourcePackages from the registered Xcode build")
    parser.add_argument("--platform", choices=SLICES)
    parser.add_argument("--app", type=Path, help="Compare the framework embedded in this .app")
    args = parser.parse_args()
    if args.app and not args.platform:
        parser.error("--app needs --platform")
    declared = sources(args.packages)
    for target in [args.platform] if args.platform else SLICES:
        verify(args.packages, target, declared, args.app)


if __name__ == "__main__":
    main()
