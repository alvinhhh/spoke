"""Package the Mac app for direct download. No upload or Finder windows."""

import argparse
import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile

from apple_export import require, verify

LOCATIONS = {"Spoke.app": (150, 128), "Applications": (450, 128)}
SIZE = (600, 288)


def background(directory):
    width, height = SIZE
    for scale, suffix in ((1, ""), (2, "@2x")):
        source = directory / f"background{suffix}.svg"
        source.write_text(f"""<svg xmlns="http://www.w3.org/2000/svg"
                width="{width * scale}" height="{height * scale}" viewBox="0 0 {width} {height}">
            <rect width="100%" height="100%" fill="#faf9f7"/>
            <path d="M270 128h60m-18-18 18 18-18 18" stroke="#c8492e" stroke-width="4"
                  stroke-linecap="round" stroke-linejoin="round" fill="none"/>
        </svg>""")
        subprocess.run(["sips", "-s", "format", "png", source, "--out", source.with_suffix(".png")],
                       stdout=subprocess.DEVNULL, check=True)
    return directory / "background.png"


def contents(root):
    # A versioned framework has several links to the same directory.
    # Compare each link literally, without following it twice.
    inventory = {}
    for path in root.rglob("*"):
        name = path.relative_to(root)
        if path.is_symlink():
            inventory[name] = ("link", os.readlink(path))
        elif path.is_dir():
            inventory[name] = ("dir",)
        else:
            require(path.is_file(), f"Unexpected file type in {name}.")
            with path.open("rb") as f:
                inventory[name] = ("file", path.stat().st_mode & 0o111, hashlib.file_digest(f, "sha256").digest())
    return inventory


def check_policy(path, *, image=False):
    subprocess.run(["xcrun", "stapler", "validate", path], check=True)
    policy = ["open", "--context", "context:primary-signature"] if image else ["execute"]
    subprocess.run(["spctl", "--assess", "--type", *policy, "--verbose=4", path], check=True)


def package_zip(app, output, env):
    require(app.name == "Spoke.app" and app.is_dir() and not app.is_symlink(), "Provide the exported Spoke.app.")
    require(output.suffix == ".zip" and not os.path.lexists(output), "Choose a new .zip path.")
    verify(app, "macos", env)
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        directory = Path(tmp).resolve()
        archive = directory / "Spoke.zip"
        extracted = directory / "extracted"
        subprocess.run(["ditto", "-c", "-k", "--keepParent", "--sequesterRsrc", app, archive], check=True)
        subprocess.run(["ditto", "-x", "-k", archive, extracted], check=True)
        product = extracted / "Spoke.app"
        require(list(extracted.iterdir()) == [product] and not product.is_symlink(), "Unexpected ZIP contents.")
        require(contents(product) == contents(app), "The extracted app differs from the export.")
        version, build = verify(product, "macos", env)
        check_policy(product)
        os.link(archive, output)
        print(f"Verified Spoke {version} ({build}) in {output}.")


def verify_image(image, mount, app, env):
    from ds_store import DSStore

    subprocess.run(["codesign", "--verify", "--strict", image], check=True)
    details = subprocess.run(["codesign", "-dv", "--verbose=4", image],
                             check=True, capture_output=True, text=True).stderr.splitlines()
    require("TeamIdentifier=" + env["DEVELOPMENT_TEAM"] in details
            and any(line.startswith("Authority=Developer ID Application:") for line in details)
            and any(line.startswith("Timestamp=") for line in details),
            "The disk image needs a timestamped Developer ID signature from the app's team.")
    subprocess.run(["hdiutil", "verify", "-quiet", image], check=True)
    mount.mkdir()
    subprocess.run(["hdiutil", "attach", "-quiet", "-readonly", "-nobrowse", "-noautoopen",
                    "-mountpoint", mount, image], check=True)
    try:
        require({p.name for p in mount.iterdir() if not p.name.startswith(".")} == set(LOCATIONS),
                "Unexpected disk image contents.")
        require(os.readlink(mount / "Applications") == "/Applications", "Invalid Applications shortcut.")
        require((mount / ".background.tiff").is_file(), "Missing Finder background.")
        with DSStore.open(str(mount / ".DS_Store"), "r") as view:
            for name, location in LOCATIONS.items():
                require(tuple(view[name]["Iloc"]) == location, f"Unexpected icon position for {name}.")
        product = mount / "Spoke.app"
        require(not product.is_symlink(), "The disk image must contain the app.")
        version = verify(product, "macos", env)
        require(contents(app) == contents(product), "The mounted app differs from the export.")
        return version
    finally:
        subprocess.run(["hdiutil", "detach", "-quiet", mount], check=True)


def package(app, output, identity, env):
    import dmgbuild

    require(app.name == "Spoke.app" and app.is_dir(), "Provide the exported Spoke.app.")
    require(output.suffix == ".dmg" and not os.path.lexists(output), "Choose a new .dmg path.")
    verify(app, "macos", env)
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        directory = Path(tmp).resolve()
        image = directory / "Spoke.dmg"
        dmgbuild.build_dmg(str(image), "Spoke", settings={
            "format": "UDZO",
            "files": [str(app.resolve())],
            "symlinks": {"Applications": "/Applications"},
            "icon": str(app.resolve() / "Contents/Resources/AppIcon.icns"),
            # SetFile on the app would add FinderInfo and invalidate strict signature checks.
            "icon_size": 104,
            "text_size": 14,
            "icon_locations": LOCATIONS,
            "window_rect": ((160, 150), SIZE),
            "background": str(background(directory)),
        })
        subprocess.run(["codesign", "--sign", identity, "--timestamp", "--identifier",
                        "org.spoke.mail.mac.dmg", image], check=True)
        version, build = verify_image(image, directory / "volume", app, env)
        os.link(image, output)
        print(f"Verified Spoke {version} ({build}) in {output}.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path)
    parser.add_argument("output", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--identity", help="Developer ID Application identity or fingerprint.")
    mode.add_argument("--verify-only", action="store_true", help="Check an existing disk image against the export.")
    mode.add_argument("--verify-release", action="store_true", help="Also check the disk image ticket and Gatekeeper.")
    mode.add_argument("--zip", action="store_true", help="Build a ZIP with a notarized, stapled app.")
    args = parser.parse_args()
    try:
        if args.zip:
            package_zip(args.app, args.output, os.environ)
        elif args.verify_only or args.verify_release:
            with tempfile.TemporaryDirectory() as tmp:
                version, build = verify_image(args.output, Path(tmp) / "volume", args.app, os.environ)
                if args.verify_release:
                    check_policy(args.output, image=True)
                print(f"Verified Spoke {version} ({build}) in {args.output}.")
        else:
            package(args.app, args.output, args.identity, os.environ)
    except (OSError, ValueError, KeyError, ImportError, subprocess.CalledProcessError) as error:
        sys.exit(f"Mac packaging failed. {error}")
