"""Attach Microsoft's matching MSAL symbols to a local Apple archive."""

import argparse
import hashlib
from io import BytesIO
from pathlib import Path
import subprocess
import tempfile
import zipfile

from check_msal import PACKAGE, uuids

# The Swift package contains MSAL.xcframework. Microsoft ships symbols separately.
RELEASE = f"https://github.com/AzureAD/{PACKAGE}/releases/download/2.19.2"
SYMBOLS = {
    "ios": ("MSAL-iOS.framework.dSYM.zip", "b57c8bc8eaa4d1a1345238cc21a381d31f3283049b82ce3fa4b55a6b13036bd6"),
    "macos": ("MSAL-macOS.framework.dSYM.zip", "bfeda3dd3b3d5eed0ff8b2e919625ef8bc2be578f320be3296b6bd35a67e34f2"),
}


def attach(archive, platform, source=None):
    bundle = archive / "Products/Applications/Spoke.app"
    if platform == "macos":
        bundle /= "Contents"
    embedded = uuids(bundle / "Frameworks/MSAL.framework/MSAL")
    directory = archive / "dSYMs"
    target = directory / "MSAL.framework.dSYM"

    def verify(symbols):
        dwarf = symbols / "Contents/Resources/DWARF/MSAL"
        if not embedded or not embedded.items() <= uuids(dwarf).items():
            raise ValueError("MSAL symbols do not match the archived framework.")

    if target.exists():
        verify(target)
        return
    name, expected = SYMBOLS[platform]
    with tempfile.TemporaryDirectory(dir=directory) as tmp:
        path = Path(tmp) / name
        if source is None:
            subprocess.run(["curl", "-q", "-fsSL", "--proto", "=https", "--max-time", "90",
                            "--max-filesize", "16777216", "-o", path, f"{RELEASE}/{name}"], check=True)
        else:
            path = source / name
        data = path.read_bytes()
        if hashlib.sha256(data).hexdigest() != expected:
            raise ValueError(f"Unexpected SHA-256 for {name}.")
        # Microsoft's ZIP starts with the build host's directory names.
        with zipfile.ZipFile(BytesIO(data)) as package:
            package.extractall(tmp)
        symbols, = Path(tmp).rglob(target.name)
        verify(symbols)
        symbols.rename(target)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("platform", choices=SYMBOLS)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--source", type=Path, help="Directory of downloaded Microsoft symbol ZIPs")
    args = parser.parse_args()
    try:
        attach(args.archive, args.platform, args.source)
    except (OSError, ValueError, zipfile.BadZipFile, subprocess.CalledProcessError) as error:
        parser.error(str(error))
    print("Verified MSAL debug symbols in the archive.")
