"""Export a signed Spoke archive locally. No upload or notarization."""

import argparse
from datetime import datetime, timezone
import os
import plistlib
import subprocess
import sys
import tempfile
from pathlib import Path

from apple_registration import check, require


def options(platform, team):
    return {
        "method": "developer-id" if platform == "macos" else "app-store-connect",
        "destination": "export",
        "signingStyle": "automatic",
        "teamID": team,
        "manageAppVersionAndBuildNumber": False,
        "uploadSymbols": False,
    }


def read_info(path):
    with path.open("rb") as f:
        return plistlib.load(f)


def validated_entitlements(entitlements, platform, team, identifier):
    mac = platform == "macos"
    expected = f"{team}.{identifier}"
    key = "com.apple.application-identifier" if mac else "application-identifier"
    require(entitlements.get(key) == expected, "The application identifier does not match the team.")
    require(entitlements.get("com.apple.developer.team-identifier") == team, "Unexpected signing team.")
    require(entitlements.get("keychain-access-groups") == [expected], "Unexpected keychain access groups.")
    for flag in ("get-task-allow", "com.apple.security.get-task-allow", "com.apple.security.cs.disable-library-validation"):
        require(not entitlements.get(flag), f"Release signature allows {flag}.")


def signed_by(path, authority, team):
    result = subprocess.run(["codesign", "-dv", "--verbose=4", path], capture_output=True, check=True, text=True)
    lines = result.stderr.splitlines()
    require(any(line.startswith("Authority=" + authority + ":") for line in lines)
            and "TeamIdentifier=" + team in lines, f"Expected a {authority} signature on {path.name}.")
    if authority == "Developer ID Application":
        require(any(line.startswith("Timestamp=") for line in lines), f"No secure timestamp on {path.name}.")
        require(any(line.startswith("CodeDirectory ") and "runtime" in line for line in lines),
                f"Hardened runtime is off for {path.name}.")


def verify_profile(profile, platform, team, identifier, certificate):
    mac = platform == "macos"
    os_name = "OSX" if mac else "iOS"
    require(os_name in profile.get("Platform", []) and profile.get("TeamIdentifier") == [team],
            "Unexpected provisioning platform or team.")
    require("ProvisionedDevices" not in profile and bool(profile.get("ProvisionsAllDevices")) == mac,
            "Expected a Developer ID profile on Mac or an App Store profile on iOS.")
    expiry = profile.get("ExpirationDate")
    require(isinstance(expiry, datetime) and expiry.replace(tzinfo=timezone.utc) > datetime.now(timezone.utc),
            "Missing or expired provisioning profile.")
    require(certificate in profile.get("DeveloperCertificates", []),
            "The signing certificate is missing from the provisioning profile.")
    permissions = profile.get("Entitlements", {})
    key = "com.apple.application-identifier" if mac else "application-identifier"
    application = f"{team}.{identifier}"
    require(permissions.get(key) == application and permissions.get("com.apple.developer.team-identifier") == team,
            "The profile does not match the signed app.")
    require(any(group in (application, team + ".*") for group in permissions.get("keychain-access-groups", [])),
            "The provisioning profile does not allow the app's Keychain group.")
    require(not permissions.get("get-task-allow") and not permissions.get("com.apple.security.get-task-allow"),
            "The profile permits debugging.")


def verify(app, platform, env):
    require(env.get("SPOKE_DISTRIBUTION") == "1", "Set SPOKE_DISTRIBUTION=1.")
    check(platform, "Release", env, app)
    mac = platform == "macos"
    bundle = app / "Contents" if mac else app
    info = read_info(bundle / "Info.plist")
    team = env["DEVELOPMENT_TEAM"]
    subprocess.run(["codesign", "--verify", "--strict", "--deep", app], check=True)
    signed_by(app, "Developer ID Application" if mac else "Apple Distribution", team)
    entitlements = plistlib.loads(subprocess.check_output(
        ["codesign", "-d", "--entitlements", "-", "--xml", app], stderr=subprocess.DEVNULL))
    validated_entitlements(entitlements, platform, team, info["CFBundleIdentifier"])
    profile = bundle / ("embedded.provisionprofile" if mac else "embedded.mobileprovision")
    require(profile.is_file(), "Missing provisioning profile.")
    provisioning = plistlib.loads(subprocess.check_output(["security", "cms", "-D", "-i", profile]))
    with tempfile.TemporaryDirectory() as tmp:
        prefix = Path(tmp) / "cert"
        subprocess.run(["codesign", "-d", f"--extract-certificates={prefix}", app],
                       check=True, stderr=subprocess.PIPE)
        verify_profile(provisioning, platform, team, info["CFBundleIdentifier"], (Path(tmp) / "cert0").read_bytes())
    if mac:
        signed_by(bundle / "MacOS/spoke-handoff", "Developer ID Application", team)
    return info["CFBundleShortVersionString"], info["CFBundleVersion"]


def export(platform, archive, output, allow_provisioning, env):
    require(env.get("SPOKE_DISTRIBUTION") == "1", "Set SPOKE_DISTRIBUTION=1.")
    check(platform, "Release", env)
    require(not os.path.lexists(output), "Choose a new export directory.")
    app = archive / "Products/Applications/Spoke.app"
    check(platform, "Release", env, app)
    team = env["DEVELOPMENT_TEAM"]
    meta = read_info(archive / "Info.plist")["ApplicationProperties"]
    require(meta["ApplicationPath"] == "Applications/Spoke.app" and meta.get("Team") == team,
            "Choose a signed Spoke archive for this team.")
    with tempfile.TemporaryDirectory() as tmp:
        config = Path(tmp) / "Options.plist"
        config.write_bytes(plistlib.dumps(options(platform, team)))
        args = ["xcodebuild", "-exportArchive", "-archivePath", archive, "-exportPath", output,
                "-exportOptionsPlist", config]
        if allow_provisioning:
            args.append("-allowProvisioningUpdates")
        subprocess.run(args, check=True)
        if platform == "ios":
            ipas = list(output.glob("*.ipa"))
            require(len(ipas) == 1, "Expected one IPA.")
            unpacked = Path(tmp) / "unpacked"
            subprocess.run(["ditto", "-x", "-k", ipas[0], unpacked], check=True)
            product = unpacked / "Payload/Spoke.app"
        else:
            product = output / "Spoke.app"
        version, build = verify(product, platform, env)
        require((version, build) == (meta["CFBundleShortVersionString"], meta["CFBundleVersion"]),
                "Exported version differs from the archive.")
        print(f"Verified {platform} distribution signature and provisioning for Spoke {version} ({build}).")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=["ios", "macos"])
    parser.add_argument("archive", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--allow-provisioning", action="store_true",
                        help="Allow Xcode to register the app and obtain profiles on the configured team.")
    args = parser.parse_args()
    try:
        export(args.platform, args.archive, args.output, args.allow_provisioning, os.environ)
    except (OSError, ValueError, KeyError, subprocess.CalledProcessError) as error:
        sys.exit(f"Apple export failed. {error}")
