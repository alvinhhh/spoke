#!/usr/bin/env python3
"""Compare a finished Spoke win-x64 ZIP with the restored NuGet packages and Windows notices.

The report identifies byte matches, not which copy MSBuild picked when packages
carry identical files. Only the code and read-only data of the customized
SpokeMail.exe apphost are compared with the original NuGet file.
"""
import argparse
import base64
import hashlib
import io
import json
import re
import stat
import struct
import sys
import zipfile
from collections import Counter
from contextlib import ExitStack
from pathlib import Path
from xml.etree import ElementTree

if __package__:
    from .notices import crates_named
else:
    from notices import crates_named

ROOT = Path(__file__).resolve().parents[1]
ASSETS = ROOT / "native/windows/Desktop/obj/project.assets.json"
INVENTORY = ROOT / "notices/inventory/windows.json"
DEPS = "SpokeMail.deps.json"
NOTICE = "ThirdPartyNotices.txt"
PROJECT = {DEPS, "SpokeMail.runtimeconfig.json", "SpokeMail.exe", "SpokeMail.dll",
           "Spoke.Binding.dll", "Spoke.ico", "spoke.dll", "spoke-handoff.exe"}
RUNTIME = "Microsoft.WindowsAppSDK.Runtime"
MSIX = "tools/MSIX/win10-x64/Microsoft.WindowsAppRuntime.2.msix"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(stream, algorithm="sha256"):
    h = hashlib.new(algorithm)
    for block in iter(lambda: stream.read(1024 * 1024), b""):
        h.update(block)
    return h.digest()


def members(archive):
    """Reject paths whose identities can change on unpacking on Windows."""
    files = {}
    for info in archive.infolist():
        path = info.filename
        parts = path.removesuffix("/").split("/")
        require(info.orig_filename == path and not stat.S_ISLNK(info.external_attr >> 16)
                and not re.search(r'[\\:*?"<>|\x00-\x1f]', path)
                and all(p and not p.endswith((".", " ")) for p in parts), f"Unsafe archive path: {path!r}")
        if not info.is_dir():
            key = path.casefold()
            require(key not in files, f"Duplicate archive file: {path}")
            files[key] = path
    return files


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def target(data):
    matches = [(k, v) for k, v in data["targets"].items() if k.endswith("/win-x64")]
    require(len(matches) == 1, "Expected one win-x64 target")
    return matches[0]


def open_packages(stack, inventory, graph):
    """Select only inventoried versions that are actually in the win-x64 restore."""
    framework, selected = target(graph)
    downloads = graph["project"]["frameworks"][framework.split("/")[0]].get("downloadDependencies", [])
    packs = set()
    for item in downloads:
        # Framework downloads have no libraries entry. Only accept an exact version.
        version = item["version"]
        bounds = [s.strip() for s in version[1:-1].split(",")]
        if version.startswith("[") and version.endswith("]") and len(set(bounds)) == 1:
            packs.add(f"{item['name']}/{bounds[0]}")
    folders = [Path(p) for p in graph["packageFolders"]]
    result = {}
    for part in inventory["parts"]:
        if part["kind"] != "nuget":
            continue
        name, version = part["name"], part["version"]
        key = f"{name}/{version}"
        require(all(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.+-]*", s) for s in (name, version)), "Invalid package ID")
        require(key not in result, f"Duplicate inventory package: {key}")
        require(key in packs or selected.get(key, {}).get("type") == "package", f"Not restored for win-x64: {key}")
        folder = next((f for base in folders if (f := base / key.lower()).is_dir()), None)
        require(folder, f"Missing restored package: {key}")
        # NuGet's restore content hash and the SHA-512 of the signed archive are distinct.
        if key not in packs:
            expected = graph["libraries"][key]["sha512"]
            require(expected and expected == read_json(folder / ".nupkg.metadata")["contentHash"],
                    f"Restore hash mismatch: {key}")
        package = folder / f"{name.lower()}.{version.lower()}.nupkg"
        stream = stack.enter_context(package.open("rb"))
        actual = base64.b64encode(digest(stream, "sha512")).decode()
        require(actual == package.with_suffix(".nupkg.sha512").read_text().strip(), f"Archive hash mismatch: {key}")
        archive = stack.enter_context(zipfile.ZipFile(stream))
        files = members(archive)
        spec = ElementTree.fromstring(archive.read(files[f"{name.lower()}.nuspec"]))
        require(spec.findtext("{*}metadata/{*}id") == name and spec.findtext("{*}metadata/{*}version") == version,
                f"Package identity mismatch: {key}")
        result[key] = archive
    return result


def declared_files(deps, graph, packages):
    """Require .deps.json assets to match their specified package and path."""
    _, restored = target(graph)
    _, published = target(deps)
    result = {}
    for key, items in published.items():
        lib = deps["libraries"][key]
        kind = lib["type"]
        name, version = key.split("/")
        if kind == "project":
            require(name in ("SpokeMail", "Spoke.Binding"), f"Unexpected project: {key}")
            continue
        package = key
        if kind == "runtimepack":
            package = key.removeprefix("runtimepack.")
        elif kind == "reference" and name == "Microsoft.Web.WebView2.Core.Projection":
            package = f"Microsoft.Web.WebView2/{version}"
        else:
            require(kind == "package" and key in packages, f"Uninventoried dependency: {key}")
            require(lib["sha512"] == "sha512-" + graph["libraries"][key]["sha512"], f"Published hash mismatch: {key}")
        require(package in packages, f"Uninventoried dependency: {package}")
        archive = packages[package]
        if kind == "runtimepack":
            listing = ElementTree.fromstring(archive.read("data/RuntimeList.xml"))
            paths = [entry.attrib["Path"] for entry in listing.findall("File")]
        for group in ("runtime", "native"):
            for asset in items.get(group, {}):
                filename = asset.split("/")[-1].casefold()
                require(filename not in result, f"Duplicate published dependency: {asset}")
                if kind == "runtimepack":
                    candidates = [p for p in paths if p.split("/")[-1] == asset]
                elif kind == "reference":
                    candidates = [p for p in archive.namelist() if p.startswith("lib_manual/") and p.endswith("/" + asset)]
                else:
                    require(asset in restored[key].get(group, {}), f"Unrestored {group} asset: {key}/{asset}")
                    candidates = [asset]
                result[filename] = (package, candidates)
    return result


def component_path(asset):
    """Mirror Microsoft.WindowsAppSDK.SelfContained.targets for Spoke's x64 target."""
    path = asset.casefold()
    # The other metadata folder targets Windows 10 build 17763 only.
    if path.rpartition("/")[0] in {"metadata", "metadata/10.0.18362.0"} and path.endswith(".winmd"):
        return path.split("/")[-1]
    prefix = "runtimes-framework/win-x64/native/"
    if not path.startswith(prefix):
        return None
    name = path.split("/")[-1]
    if (name.endswith((".dll", ".mui", ".png", ".pri", ".winmd", ".xaml", ".xbf"))
            or name in {"restartagent.exe", "map.html"}
            or name.startswith("workloads") and name.endswith(".json")):
        return path[len(prefix):]
    return None


def apphost_sections(image):
    """Read the code and read-only data that survive .NET's apphost customization."""
    try:
        pe, = struct.unpack_from("<I", image, 60)
        magic, machine, count = struct.unpack_from("<4sHH", image, pe)
        optional_size, = struct.unpack_from("<H", image, pe + 20)
        require(image[:2] == b"MZ" and magic == b"PE\0\0" and machine == 0x8664 and 0 < count <= 96,
                "Expected an x64 apphost")
        start = pe + 24 + optional_size
        sections = {}
        for n in range(count):
            name, _, address, size, offset = struct.unpack_from("<8s4I", image, start + n * 40)
            name = name.rstrip(b"\0")
            if name in (b".text", b".rdata"):
                require(name not in sections and size and offset + size <= len(image), "Invalid apphost section")
                sections[name] = address, image[offset:offset + size]
        require(len(sections) == 2, "Missing apphost code or data")
        return sections
    except struct.error as exc:
        raise ValueError("Truncated apphost header") from exc


def check_project_files(archive, inventory, deps, packages):
    # Self-contained packages must start with the runtime we audited.
    _, published = target(deps)
    config = json.loads(archive.read("SpokeMail.runtimeconfig.json"))["runtimeOptions"]
    prefix = "runtimepack.Microsoft.NETCore.App.Runtime.win-x64/"
    versions = [key[len(prefix):] for key in published if key.startswith(prefix)
                and deps["libraries"][key]["type"] == "runtimepack"]
    require(len(versions) == 1, "Expected one .NET runtime for win-x64")
    version = versions[0]
    require("framework" not in config and "frameworks" not in config
            and config.get("includedFrameworks") == [{"name": "Microsoft.NETCore.App", "version": version}]
            and config.get("tfm") == "net" + ".".join(version.split(".")[:2]),
            f"SpokeMail.runtimeconfig.json does not match the bundled .NET runtime {version}")

    # Publishing patches the DLL name in .data and adds application resources.
    host = packages.get("Microsoft.NETCore.App.Host.win-x64/" + version)
    require(host is not None, f"Missing .NET apphost pack for {version}")
    template = host.read("runtimes/win-x64/native/apphost.exe")
    require(apphost_sections(archive.read("SpokeMail.exe")) == apphost_sections(template),
            f"SpokeMail.exe differs from the restored .NET {version} apphost")

    # Paths embedded by Rust can identify an older engine or handoff tool
    # even when the managed dependency graph is unchanged.
    expected = {f"{part['name']} {part['version']}" for part in inventory["parts"] if part["kind"] == "crate"}
    for name in ("spoke.dll", "spoke-handoff.exe"):
        unknown = crates_named(archive.read(name)) - expected
        require(not unknown, f"{name} contains unlisted crates: {', '.join(sorted(unknown))}")


def audit(path, assets=ASSETS, inventory=INVENTORY):
    graph, notices = read_json(assets), read_json(inventory)
    require(notices["app"] == "windows" and notices["target"] == "x86_64-pc-windows-msvc", "Not the Windows inventory")
    with ExitStack() as stack:
        stream = stack.enter_context(path.open("rb"))
        fingerprint = digest(stream).hex()
        app = stack.enter_context(zipfile.ZipFile(stream))
        files = members(app)
        missing = (PROJECT | {NOTICE, "resources.pri"}) - set(files.values())
        require(not missing, f"Missing package files: {', '.join(sorted(missing))}")
        notice = hashlib.sha256(app.read(NOTICE)).hexdigest()
        require(notice == notices["bundle_sha256"], f"{NOTICE} differs from the inventory")
        packages = open_packages(stack, notices, graph)
        deps = json.loads(app.read(DEPS))
        declared = declared_files(deps, graph, packages)
        check_project_files(app, notices, deps, packages)
        runtimes = [key for key in packages if key.split("/")[0] == RUNTIME]
        require(len(runtimes) == 1, f"Expected one {RUNTIME} in the inventory")
        runtime = runtimes[0]
        msix = stack.enter_context(zipfile.ZipFile(io.BytesIO(packages[runtime].read(MSIX))))
        embedded = members(msix)
        # WinUI targets copy additional files outside the .NET dependency manifest.
        required = set(declared)
        extra = {}
        for key, archive in packages.items():
            for asset in archive.namelist():
                if relative := component_path(asset):
                    if key.startswith("Microsoft.WindowsAppSDK."):
                        required.add(relative)
                    extra.setdefault(relative, []).append((key, asset))
                elif asset.startswith("runtimes/win-x64/native_uap/"):
                    extra.setdefault(asset.split("/")[-1].casefold(), []).append((key, asset))

        matches, uncovered = [], []
        for filename, published in sorted(files.items()):
            if published in PROJECT or published == NOTICE:
                continue
            with app.open(published) as data:
                sha = digest(data).hex()
            sources = []
            if filename in declared:
                key, candidates = declared[filename]
                sources.extend(("declared", key, packages[key], p) for p in candidates)
            else:
                if filename in embedded:
                    sources.append(("msix", runtime, msix, embedded[filename]))
                sources.extend(("additional", key, packages[key], p) for key, p in extra.get(filename, ()))
            for category, key, source, member in sources:
                with source.open(member) as candidate:
                    if digest(candidate).hex() == sha:
                        matches.append(dict(file=published, sha256=sha, category=category, package=key,
                                            source=(MSIX + "!" if category == "msix" else "") + member))
                        break
            else:
                uncovered.append(dict(file=published, sha256=sha))
        return dict(archive_sha256=fingerprint, notice_sha256=notice, archive_files=len(files),
                    project_files=sorted(PROJECT), counts=dict(Counter(m["category"] for m in matches)),
                    matches=matches, uncovered=uncovered, missing=sorted(required - files.keys()))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--assets", type=Path, default=ASSETS)
    parser.add_argument("--inventory", type=Path, default=INVENTORY)
    parser.add_argument("--json", action="store_true", help="Print file hashes and matching package paths")
    args = parser.parse_args(argv)
    try:
        report = audit(args.archive, args.assets, args.inventory)
    except (ValueError, KeyError, OSError, zipfile.BadZipFile, ElementTree.ParseError) as exc:
        print(f"Cannot verify Windows package: {exc}", file=sys.stderr)
        return 1
    if args.json:
        print(json.dumps(report, indent=2))
    else:
        print(f"{report['archive_files']} files, ZIP SHA-256 {report['archive_sha256']}")
        print(f"{len(report['matches'])} NuGet matches {report['counts']}, {len(PROJECT)} project files excluded, {NOTICE} verified")
        for entry in report["uncovered"]:
            print(f"Uncovered: {entry['file']} ({entry['sha256']})")
        for filename in report["missing"]:
            print(f"Missing runtime file: {filename}")
    return int(bool(report["uncovered"] or report["missing"]))


if __name__ == "__main__":
    sys.exit(main())
