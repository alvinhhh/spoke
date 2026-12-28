"""Collect offline notices for the published Mac sign-in helper."""

import json
from pathlib import Path
from xml.etree import ElementTree


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
OUTPUT = ROOT / "target/local-signin/LocalSignInNotices.txt"
ASSETS = OUTPUT.parent / "obj/project.assets.json"
NOTICES = ROOT / "notices"


def read(path):
    text = path.read_text(encoding="utf-8-sig")
    if not text.strip():
        raise ValueError(f"Empty file: {path}")
    return text


def packages(graph, framework, rid):
    target = graph["targets"][f"{framework}/{rid}"]
    resolved = {key for key, item in target.items() if item["type"] == "package"}
    lock = json.loads(read(HERE / "packages.lock.json"))["dependencies"]
    expected = {f"{name}/{item['resolved']}" for key in (framework, f"{framework}/{rid}")
                for name, item in lock[key].items()}
    if resolved != expected:
        raise ValueError(f"Restore differs from packages.lock.json: {sorted(resolved ^ expected)}")
    for key in sorted(resolved):
        yield (*key.split("/"), graph["libraries"][key])

    # NuGet downloads runtime packs outside the target graph. This helper
    # references Microsoft.NETCore.App only, even when ASP.NET is also cached.
    downloads = {item["name"]: item["version"]
                 for item in graph["project"]["frameworks"][framework]["downloadDependencies"]}
    for name in (f"Microsoft.NETCore.App.Runtime.{rid}", f"Microsoft.NETCore.App.Runtime.NativeAOT.{rid}"):
        version = downloads[name].strip("[]").split(",")[0]
        if downloads[name] != f"[{version}, {version}]":
            raise ValueError(f"Expected an exact version for {name}, got {downloads[name]}")
        yield name, version, None


def collect():
    graph = json.loads(read(ASSETS))
    project = HERE / "SpokeSignIn.csproj"
    if Path(graph["project"]["restore"]["projectPath"]).resolve() != project:
        raise ValueError(f"{ASSETS} belongs to another project")
    spec = ElementTree.parse(project)
    framework = spec.findtext(".//TargetFramework")
    rid = spec.findtext(".//RuntimeIdentifier")
    folders = [Path(folder) for folder in graph["packageFolders"]]
    sdk = Path(graph["project"]["frameworks"][framework]["runtimeIdentifierGraphPath"]).parent
    dotnet = sdk.parent.parent
    reviewed = json.loads(read(NOTICES / "reviewed.json"))["upstream"]["microsoft-mit.txt"]

    # Group identical texts after normalizing line endings, retaining attribution.
    sections = {}
    sdk_name = f".NET SDK {sdk.name}"
    dotnet_license = read(dotnet / "LICENSE.txt")
    sections[dotnet_license] = [sdk_name]
    sections[read(dotnet / "ThirdPartyNotices.txt")] = [sdk_name]
    for name, version, library in packages(graph, framework, rid):
        label = f"{name} {version}"
        path = library["path"] if library else f"{name.lower()}/{version}"
        folder = next((base / path for base in folders if (base / path).is_dir()), None)
        if folder is None:
            raise ValueError(f"Missing {label} in the NuGet cache declared in {ASSETS}")
        if library and json.loads(read(folder / ".nupkg.metadata"))["contentHash"] != library["sha512"]:
            raise ValueError(f"Cached {label} does not match {ASSETS}")
        meta = ElementTree.parse(folder / f"{name.lower()}.nuspec").find("{*}metadata")
        if (meta is None or meta.findtext("{*}id") != name or meta.findtext("{*}version") != version
                or meta.findtext("{*}license[@type='expression']") != "MIT"):
            raise ValueError(f"Review package identity and license for {label}")
        repo = meta.find("{*}repository")
        if repo is None:
            raise ValueError(f"Missing repository metadata for {label}")
        if name in ("Microsoft.Identity.Client", "Microsoft.IdentityModel.Abstractions"):
            # Both publish an SPDX expression only. Check the source revision
            # against the repository's reviewed copy of their MIT license.
            source = f"{repo.attrib['url']}/blob/{repo.attrib['commit']}/"
            if not any(url.startswith(source) for url in reviewed):
                raise ValueError(f"Review the upstream MIT license for {label} at {source}")
            license_text = read(NOTICES / "upstream/microsoft-mit.txt")
        elif repo.get("url") == "https://github.com/dotnet/dotnet":
            license_text = read(folder / "LICENSE.TXT") if library is None else dotnet_license
            notice = read(folder / "THIRD-PARTY-NOTICES.TXT")
            sections.setdefault(notice, []).append(label)
        else:
            raise ValueError(f"Review licenses and notices for {label}")
        sections.setdefault(license_text, []).append(label)

    return "SpokeSignIn — Licenses and third-party notices\n" + "".join(
        "\n" + "=" * 72 + "\n" + "\n".join(labels) + "\n\n" + text + "\n"
        for text, labels in sections.items()
    )


if __name__ == "__main__":
    try:
        OUTPUT.write_text(collect(), encoding="utf-8")
    except (OSError, ValueError, KeyError, ElementTree.ParseError) as error:
        raise SystemExit(f"Cannot generate {OUTPUT.name}: {error}. "
                         "Check the inputs and rerun dotnet publish for SpokeSignIn.csproj.") from None
