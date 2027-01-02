"""Check the public OAuth settings before passing them to Xcode and in the resulting bundle."""

import os
import plistlib
import re
import sys
from pathlib import Path
from uuid import UUID


def require(ok, message):
    if not ok:
        raise ValueError(message)


def check(platform, configuration, env, app=None):
    ios = platform in ("ios", "simulator")
    distribution = env.get("SPOKE_DISTRIBUTION", "0")
    registered = env.get("SPOKE_APPLE_SPEC", "project.yml") == "registered.yml"
    google = env.get("SPOKE_GOOGLE_CLIENT_ID", "")
    microsoft = env.get("SPOKE_MICROSOFT_CLIENT_ID", "")
    reverse = env.get("SPOKE_GOOGLE_REVERSE_ID", "")
    team = env.get("DEVELOPMENT_TEAM", "")
    require(distribution in ("0", "1"), "SPOKE_DISTRIBUTION must be 0 or 1.")
    require(env.get("SPOKE_SAMPLE", "0") == "0", "The sample app has been removed.")
    require(env.get("SPOKE_BENCHMARK", "0") in ("0", "1"), "SPOKE_BENCHMARK must be 0 or 1.")
    probe = env.get("SPOKE_CALLBACK_PROBE", "0")
    require(probe in ("0", "1"), "SPOKE_CALLBACK_PROBE must be 0 or 1.")
    if probe == "1":
        require(ios and not registered and distribution == "0"
                and env.get("SPOKE_BENCHMARK", "0") == "0",
                "The callback check needs a separate development build for iOS.")
    if distribution == "1":
        require(registered, "Use SPOKE_APPLE_SPEC=registered.yml for distribution.")
        require(configuration == "Release" and platform in ("macos", "ios"),
                "Distribution requires a Release build for macOS or iOS hardware.")
        require(env.get("SPOKE_BENCHMARK", "0") == "0"
                and env.get("SPOKE_RUST_PROFILE", "release") == "release",
                "Distribution requires a release engine without benchmarks.")
        require(google and microsoft, "Both public OAuth client IDs are required for distribution.")
        require(team, "Provide the signing team's public DEVELOPMENT_TEAM identifier.")
    if not registered:
        require(not (google or microsoft or reverse), "OAuth settings require SPOKE_APPLE_SPEC=registered.yml.")
        return
    if team:
        require(re.fullmatch(r"[A-Z0-9]{10}", team), "Invalid DEVELOPMENT_TEAM identifier.")
    if microsoft:
        require(re.fullmatch(r"[a-fA-F0-9]{8}(?:-[a-fA-F0-9]{4}){3}-[a-fA-F0-9]{12}", microsoft)
                and UUID(microsoft).int, "Invalid public Microsoft application ID.")
    if google:
        require(len(google) <= 256 and re.fullmatch(r"[0-9]+-[A-Za-z0-9_-]+\.apps\.googleusercontent\.com", google),
                "Invalid public Google client ID.")
    if google or reverse:
        require(google and reverse == ".".join(reversed(google.split("."))),
                "The Google callback scheme must be the client ID with its components reversed.")
        require(re.fullmatch(r"[A-Za-z][A-Za-z0-9+.-]*", reverse),
                "The Google client ID produces an invalid callback scheme.")
    if app is None:
        return
    bundle = Path(app) if ios else Path(app) / "Contents"
    with (bundle / "Info.plist").open("rb") as file:
        info = plistlib.load(file)
    identifier = "org.spoke.mail" if ios else "org.spoke.mail.mac"
    require(info.get("CFBundleIdentifier") == identifier, "Unexpected application identifier.")
    require(info.get("SpokeMicrosoftClientID") == microsoft and info.get("SpokeGoogleClientID") == google
            and info.get("GIDClientID", "") == google,
            "The built application did not receive the expected public client IDs.")
    schemes = [s for item in info.get("CFBundleURLTypes", []) for s in item.get("CFBundleURLSchemes", [])]
    require(schemes.count("msauth." + identifier) == 1, "Missing or repeated Microsoft callback scheme.")
    google_schemes = [s for s in schemes if s.lower().startswith("com.googleusercontent.apps.")]
    require(google_schemes == ([reverse] if google else []),
            "Missing, repeated or unexpected Google callback scheme.")
    require((bundle / "Frameworks/MSAL.framework/MSAL").is_file(), "The MSAL framework is missing.")
    if not ios:
        helper = bundle / "MacOS/spoke-signin"
        notices = bundle / "Resources/LocalSignInNotices.txt"
        if microsoft and distribution == "0":
            require(helper.is_file() and os.access(helper, os.X_OK) and helper.stat().st_size,
                    "Missing local Microsoft sign-in helper.")
            require(notices.is_file() and notices.stat().st_size, "Missing local Microsoft sign-in notices.")
        else:
            require(not helper.exists() and not notices.exists(), "Unexpected local Microsoft sign-in files.")
    if distribution == "1":
        require(not info.get("SpokeBenchmarkBuild") and not info.get("SpokeBenchmarkFixture"),
                "Benchmark configuration in distribution app.")
        executable = bundle / "Spoke" if ios else bundle / "MacOS/Spoke"
        require(info.get("CFBundleExecutable") == executable.name and executable.is_file(),
                "Missing Spoke executable.")
        binary = executable.read_bytes()
        require(b"spoke.v1.mail" in binary and not any(marker in binary for marker in (
            b"spoke.v1.benchmark", b"spoke.v1.callback", b"benchmarkSeed", b"synthetic-probe-client"
        )), "Distribution requires the mail engine without test commands.")
        resources = bundle if ios else bundle / "Resources"
        for name in ("PrivacyInfo.xcprivacy", "ThirdPartyNotices.txt"):
            path = resources / name
            require(path.is_file() and path.stat().st_size > 0, f"Missing {name}.")
        with (resources / "PrivacyInfo.xcprivacy").open("rb") as file:
            privacy = plistlib.load(file)
        manifest = Path(__file__).resolve().parents[1] / "native/apple/Spoke/PrivacyInfo.xcprivacy"
        require(privacy == plistlib.loads(manifest.read_bytes()),
                "The bundled PrivacyInfo.xcprivacy differs from the app's privacy manifest.")
        declarations = privacy.get("NSPrivacyAccessedAPITypes")
        require(declarations and all(item.get("NSPrivacyAccessedAPITypeReasons") for item in declarations),
                "Missing API reasons in PrivacyInfo.xcprivacy.")
        framework = bundle / "Frameworks/Sparkle.framework"
        if ios:
            require(not framework.exists() and "SUFeedURL" not in info and "SUPublicEDKey" not in info,
                    "iOS updates must use the App Store.")
        else:
            key = Path(__file__).resolve().parents[1] / "crates/bridge/src/updates/public-key.txt"
            require((framework / "Sparkle").is_file() and info.get("SUPublicEDKey") == key.read_text().strip()
                    and info.get("SUFeedURL") == "https://github.com/alvinhhh/spoke/releases/latest/download/Spoke-mac.xml"
                    and info.get("SUScheduledCheckInterval") == 21600
                    and info.get("SUSignedFeedFailureExpirationInterval") == 0
                    and all(info.get(flag) is True for flag in (
                        "SUEnableAutomaticChecks", "SUAutomaticallyUpdate",
                        "SURequireSignedFeed", "SURequireFeedBundleIdentifier", "SUVerifyUpdateBeforeExtraction")),
                    "Check the embedded Sparkle framework and signed update settings.")
            require((bundle / "MacOS/spoke-handoff").is_file(), "Missing Mac handoff helper.")


if __name__ == "__main__":
    try:
        check(sys.argv[1], sys.argv[2], os.environ, sys.argv[3] if len(sys.argv) == 4 else None)
    except (ValueError, OSError, plistlib.InvalidFileException) as error:
        sys.exit(f"Apple registration check failed. {error}")
