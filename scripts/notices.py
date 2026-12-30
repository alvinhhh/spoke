#!/usr/bin/env python3
"""Generate and check the third-party notices that ship with each native app.

The script reads what a build leaves on the machine: Cargo's registry cache,
the Rust toolchain, Gradle's dependency report and cache, and NuGet's asset
file and packages. It downloads nothing. docs/notices.md explains the output.
"""

import argparse
import dataclasses
import functools
import hashlib
import io
import json
import os
import re
import subprocess
import sys
import tarfile
import zipfile
from pathlib import Path
from xml.etree import ElementTree

ROOT = Path(__file__).resolve().parent.parent
NOTICES = ROOT / "notices"
TARGETS = {
    "macos": "aarch64-apple-darwin",
    "ios": "aarch64-apple-ios",
    "android": "aarch64-linux-android",
    "windows": "x86_64-pc-windows-msvc",
}
# What scripts/build-rust.sh builds for each app.
PACKAGES = {
    "macos": ("spoke-bridge", "spoke-handoff"),
    "ios": ("spoke-bridge",),
    "android": ("spoke-bridge",),
    "windows": ("spoke-bridge", "spoke-handoff"),
}
TITLES = {"macos": "macOS", "ios": "iOS", "android": "Android", "windows": "Windows"}
SECTIONS = {
    "source": "Artwork and code in the app's own source files",
    "native": "C libraries built into the Rust library",
    "crate": "Rust crates (https://crates.io/crates/NAME/VERSION)",
    "std": "Rust standard library",
    "swift": "Swift packages, in builds with Google or Microsoft sign-in",
    "maven": "Android libraries, by Maven coordinate",
    "nuget": "NuGet packages (https://www.nuget.org/packages/NAME/VERSION)",
    "model": "On-device search",
}

# Licenses that may ship without another review. Where a package offers a
# choice, the first match in this order is used.
ACCEPTED = (
    "Apache-2.0", "MIT", "ISC", "BSD-3-Clause", "BSD-2-Clause", "Zlib",
    "Unicode-3.0", "CDLA-Permissive-2.0", "Apache-2.0 WITH LLVM-exception",
    "BSL-1.0", "0BSD", "Unlicense",
)
# These need no text of their own. Apache-2.0 is always text 1.
NO_TEXT = {"Apache-2.0", "Apache-2.0 WITH LLVM-exception", "0BSD", "Unlicense"}
PHRASES = {
    "Apache-2.0": "TERMS AND CONDITIONS FOR USE, REPRODUCTION, AND DISTRIBUTION",
    "MIT": "free of charge, to any person obtaining a copy of this software and associated",
    "ISC": "with or without fee is hereby granted, provided that the above copyright notice",
    "BSD-3-Clause": "Redistribution and use in source and binary forms.*(Neither the name|used to endorse)",
    "BSD-2-Clause": "Redistribution and use in source and binary forms",
    "Zlib": "This software is provided 'as-is', without any express or implied warranty",
    "Unicode-3.0": "UNICODE LICENSE V3",
    "CDLA-Permissive-2.0": "Community Data License Agreement - Permissive - Version 2.0",
    "Apache-2.0 WITH LLVM-exception": "LLVM Exceptions to the Apache 2.0 License",
    "BSL-1.0": "Boost Software License - Version 1.0",
    "Unlicense": "free and unencumbered software released into the public domain",
}

LICENSE_FILE = re.compile(
    r"(^|/)(licenses/[^/]+|(un)?(licen[sc]e|notice|copying|copyright|third.?party)[^/]*)$", re.I)
THIRD_PARTY = re.compile(r"^(?!licenses/[^/]+$)[^/]+/|third.?party|notice|copyright", re.I)
SOURCE_FILE = re.compile(r"\.(rs|c|cc|cpp|h|hpp|inc|inl|s|asm|pl|pm|m|mm)$", re.I)
NATIVE_FILE = re.compile(r"\.(c|cc|cpp|cxx|m|mm|s|asm|o|obj|a|lib|dll|so|dylib)$", re.I)
NOT_BUILT = re.compile(
    r"(^|/)(tests?|test-?data|testing|bench(es|marks?)?|examples?|fuzz|resources|docs?)/", re.I)
# Compiled Rust code names source files of its crates, for its error messages.
CRATE_PATH = re.compile(rb"registry[/\\]src[/\\][\w.-]+[/\\]([\w-]+?)-(\d+\.\d+\.\d+[\w.+-]*)[/\\]")

GRANT = re.compile(
    r"Redistribution\s+and\s+use\s+in\s+source\s+and\s+binary"
    r"|Permission\s+is\s+hereby\s+granted,\s+free|Permission\s+to\s+use,\s+copy,\s+modify")
GRANT_END = re.compile(
    r"DEALINGS\s+IN\s+THE\s+SOFTWARE\.|POSSIBILITY\s+OF\s+SUCH\s+DAMAGE\."
    r"|PERFORMANCE\s+OF\s+THIS\s+SOFTWARE\.|notice\s+is\s+preserved\.")
COMMENT = re.compile(r"/\*.*?\*/|(?:^[ \t]*(?://|#|;)[^\n]*\n?)+", re.S | re.M)
COMMENT_MARK = re.compile(r"^[ \t]*(?:/\*+!?|\*+/?|//+!?|#+|;+)?[ \t]?", re.M)
COPYRIGHT = re.compile(
    r"^\W*((?:Portions )?(?i:copyright|spdx-filecopyrighttext:)(?: \([cC]\)| ©)?,?"
    r" (?=\d|[A-Z<])(?!HOLDER|OWNER|NOTICE).*)$")


class Problem(Exception):
    """Evidence is missing or contradicts itself. The message says what to do."""


def clean(data):
    """Decode a notice and tidy its line ends, leaving the words alone."""
    if isinstance(data, bytes):
        if data[:2] in (b"\xff\xfe", b"\xfe\xff"):
            data = data.decode("utf-16")
        else:
            try:
                data = data.decode("utf-8-sig")
            except UnicodeDecodeError:
                data = data.decode("cp1252", "replace")
    data = re.sub(r"\r\n?|\f", "\n", data)
    data = "\n".join(line.rstrip() for line in data.split("\n"))
    return re.sub(r"\n{3,}", "\n\n", data).strip("\n")


def read(path):
    return clean(Path(path).read_bytes())


def squash(text):
    return " ".join(text.split())


def digest(text):
    return hashlib.sha256(squash(text).encode()).hexdigest()[:16]


def run(*command):
    try:
        done = subprocess.run(command, cwd=ROOT, capture_output=True, encoding="utf-8")
    except FileNotFoundError:
        raise Problem(f"{command[0]} is not on the PATH")
    if done.returncode:
        raise Problem(f"{' '.join(command[:2])} failed:\n{done.stderr.strip()}")
    return done.stdout


@functools.lru_cache(maxsize=None)
def reviewed():
    return json.loads(read(NOTICES / "reviewed.json"))


# Licenses


def elect(expression):
    """Pick one license from every OR and keep both sides of every AND."""
    tokens = re.findall(r"[()/]|[^\s()/]+", expression)

    def either():
        options = [both()]
        while tokens and tokens[0] in ("OR", "/"):
            tokens.pop(0)
            options.append(both())
        return min(options, key=lambda used: [
            max(ACCEPTED.index(x) if x in ACCEPTED else len(ACCEPTED) for x in used), len(used)])

    def both():
        parts = single()
        while tokens and tokens[0] == "AND":
            tokens.pop(0)
            parts += single()
        return parts

    def single():
        token = tokens.pop(0) if tokens else "nothing"
        if token == "(":
            inner = either()
            tokens.pop(0)
            return inner
        if tokens and tokens[0] == "WITH":
            token += f" {tokens.pop(0)} {tokens.pop(0)}"
        return [token]

    return list(dict.fromkeys(either()))


def licenses_in(text):
    flat = squash(text)
    found = {name for name, phrase in PHRASES.items() if re.search(phrase, flat)}
    for exact, broader in (("BSD-3-Clause", "BSD-2-Clause"), ("Apache-2.0 WITH LLVM-exception", "Apache-2.0")):
        if exact in found:
            found.discard(broader)
    return found


@functools.lru_cache(maxsize=None)
def apache_words():
    """The project's LICENSE as words: terms, and the appendix around its blank name."""
    words = read(ROOT / "LICENSE").replace("https://", "http://").split()
    end = words.index("CONDITIONS", words.index("END")) + 1
    blank = words.index("[yyyy]", end) - 1
    return words[:end], words[end:blank], words[words.index("Licensed", blank):]


APACHE_MARK = "[The Apache License, Version 2.0 stands here. It is reproduced as text 1.]"


@functools.lru_cache(maxsize=None)
def without_apache(text):
    """Replace exact copies of the Apache License with a pointer to text 1."""
    terms, before, after = apache_words()
    spans = [match.span() for match in re.finditer(r"\S+", text)]
    words = [text[a:b].replace("https://", "http://").replace('"{}"', '"[]"') for a, b in spans]
    kept, position, i = [], 0, 0
    while i < len(words):
        if words[i:i + 3] != terms[:3] or words[i:i + len(terms)] != terms:
            i += 1
            continue
        kept.append(text[position:spans[i][0]].rstrip(" "))
        kept.append(APACHE_MARK + "\n")
        i += len(terms)
        if words[i:i + len(before)] == before:
            name = i + len(before)
            for end in range(name, min(name + 40, len(words))):
                if words[end:end + len(after)] == after:
                    holder = text[spans[name][0]:spans[end - 1][1]]
                    if not re.search(r"[\[{]", holder):
                        kept.append(holder)
                    i = end + len(after)
                    break
        position = spans[i - 1][1]
    return clean("".join(kept) + text[position:])


# Notices inside source files


def plain(text):
    """Words only, so that punctuation does not make two copyright lines differ."""
    return " ".join(re.findall(r"\w+", re.sub(r"\(c\)|©", " ", text.lower())))


def unlisted(lines, known):
    """The distinct lines that a text does not already contain."""
    known = plain(known)
    return list({plain(line): line for line in reversed(lines) if plain(line) not in known}.values())[::-1]


def copyright_lines(text):
    """Copyright lines, without the sentence some of them run into."""
    found = []
    for line in text.split("\n"):
        match = COPYRIGHT.match(squash(line)) if "opyright" in line else None
        if match:
            line = re.split(r"\.?\s+(?:See the|Licensed under|Dual-licensed|Released under)\b", match[1])[0]
            found.append(re.sub(r"\s*\*+/$", "", line))
    return found


def grants(source):
    """Yield (lines above the grant, grant) for license grants in comments."""
    if "Permission" not in source and "Redistribution" not in source:
        return
    for block in COMMENT.findall(source):
        if "Permission" not in block and "Redistribution" not in block:
            continue
        text = clean(COMMENT_MARK.sub("", re.sub(r"\*+/$", "", block)))
        position = 0
        for start in GRANT.finditer(text):
            if start.start() < position:
                continue
            end = GRANT_END.search(text, start.end())
            above = text[position:start.start()].split("\n")
            position = end.end() if end else len(text)
            first = [i for i, line in enumerate(above) if "opyright" in line][:1]
            above = [squash(line) for line in above[first[0]:] if line.strip()] if first else []
            yield above, text[start.start():position]


def source_notices(label, sources, known):
    """Collect grants and copyright lines that the package's own notices leave out."""
    grouped, credits, texts = {}, [], []
    for path, source in sorted(sources.items()):
        for above, grant in grants(source):
            lines, body = grouped.setdefault(plain(grant), ([], grant))
            lines += [line for line in above if line not in lines]
        credits += copyright_lines(source)
    for lines, body in grouped.values():
        if plain(body) not in plain(known) or unlisted(lines, known):
            texts.append((f"Source file notices in {label}", "\n".join(lines) + "\n\n" + body))
    return texts, unlisted(credits, "\n".join([known, *(body for _, body in texts)]))


# Evidence


@dataclasses.dataclass
class Part:
    kind: str
    name: str
    version: str
    offered: str
    used: list
    texts: list
    credits: list
    source: str
    note: str
    pinned: bool  # False if the version comes from an installed toolchain.


class Audit:
    """What one app ships, and everything about it that still needs an answer."""

    def __init__(self, app):
        self.app, self.target = app, TARGETS[app]
        self.parts, self.problems, self.used_reviews = [], [], set()
        self.crates = {}

    def problem(self, message):
        self.problems.append(message)

    def add(self, kind, name, version, offered, texts=(), credits=(), source="", note="", pinned=True):
        label, key = f"{name} {version}".strip(), f"{kind}:{name}"
        review = reviewed()["packages"].get(key, {})
        if review:
            self.used_reviews.add(key)
        offered = review.get("license", offered)
        texts = [(title, clean(text)) for title, text in texts]
        texts += [upstream(file) for file in review.get("texts", ())]
        used = list(dict.fromkeys(elect(offered) + review.get("contains", []))) if offered else []
        if not offered and not any(key in item.get("packages", ()) for item in self.open_items()):
            self.problem(f"{label}: no license stated; review it")
        for license in used:
            if license in reviewed()["terms"]:
                continue
            if license not in ACCEPTED:
                self.problem(f"{label}: {license} is not an accepted license; review it")
            elif license not in NO_TEXT and not any(license in licenses_in(text) for _, text in texts):
                self.problem(f"{label}: no {license} text found; add one to notices/upstream")
        self.parts.append(Part(
            kind, name, version, offered, used, texts, list(credits), source,
            " ".join(filter(None, (note, review.get("note")))), pinned))

    def open_items(self):
        return [item for item in reviewed()["open"] if self.app in item["apps"]]


def upstream(file):
    if file not in reviewed()["upstream"]:
        raise Problem(f"notices/reviewed.json has no source link for upstream/{file}")
    return f"{Path(file).stem} license", read(NOTICES / "upstream" / file)


# Rust


@functools.lru_cache(maxsize=None)
def locked_checksums():
    entry = r'^name = "(.+)"\nversion = "(.+)"\nsource = "registry\+.+"\nchecksum = "(.+)"$'
    return {(m[1], m[2]): m[3] for m in re.finditer(entry, read(ROOT / "Cargo.lock"), re.M)}


@functools.lru_cache(maxsize=None)
def crate_files(name, version):
    """Read the files that matter from a crate archive, once Cargo.lock vouches for it."""
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    archives = sorted(home.glob(f"registry/cache/*/{name}-{version}.crate"))
    if not archives:
        raise Problem(f"{name} {version} is not in Cargo's cache; run cargo fetch --locked")
    data = archives[0].read_bytes()
    if hashlib.sha256(data).hexdigest() != locked_checksums().get((name, version)):
        raise Problem(f"{name} {version}: the cached archive does not match Cargo.lock")
    licenses, sources, native = {}, {}, []
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        for member in archive:
            path = member.name.partition("/")[2]
            if not member.isfile() or NOT_BUILT.search(path):
                continue
            if NATIVE_FILE.search(path):
                native.append(path)
            if SOURCE_FILE.search(path):
                content = archive.extractfile(member).read()
                if b"opyright" in content or b"Permission" in content:
                    sources[path] = content.decode("utf-8", "replace").replace("\r\n", "\n")
            elif LICENSE_FILE.search(path):
                licenses[path] = clean(archive.extractfile(member).read())
    return licenses, sources, native


@functools.lru_cache(maxsize=None)
def own_crates():
    return {re.search(r'^name = "(.+)"', read(file), re.M)[1] for file in ROOT.glob("crates/*/Cargo.toml")}


def cargo_tree(app, edges):
    """Third-party crates in one app, as {(name, version): (license, library name)}."""
    packages = [option for name in PACKAGES[app] for option in ("--package", name)]
    try:
        listing = run(
            os.environ.get("CARGO", "cargo"), "tree", "--locked", "--offline", *packages,
            "--target", TARGETS[app], "--edges", edges, "--prefix", "none", "--no-dedupe", "--format", "{p}|{l}|{lib}")
    except Problem as problem:
        raise Problem(f"{problem}\nIf crates are missing, run cargo fetch --locked first")
    crates = {}
    for line in filter(None, listing.splitlines()):  # An empty line separates two packages.
        package, license, library = line.split("|")
        name, version, *origin = package.split()
        if not origin:
            crates[name, version[1:]] = (license, library)
        elif name not in own_crates():
            raise Problem(f"{name} {version[1:]} does not come from crates.io; review it")
    return crates


def crates_named(data):
    """The crates that compiled code names, as {"NAME VERSION"}."""
    return {b" ".join(crate).decode() for crate in CRATE_PATH.findall(data)}


@functools.lru_cache(maxsize=None)
def crate_notices(name, version, license):
    """A crate's (texts, copyright lines, C libraries), each library as (review, version, texts)."""
    licenses, sources, _ = crate_files(name, version)
    bundled = reviewed()["native_code"].get(name, {}).get("bundles", [])
    libraries = []
    for library in bundled:
        file, pattern = library["version"]
        match = re.search(pattern, sources[file] if file else version)
        if not match:
            raise Problem(f"{library['name']}: cannot read the version from {file or name}")
        label, inside, skip = f"{library['name']} {match[1]}", library["path"], library.get("skip", "$^")
        mine, code = ({path: text for path, text in sorted(files.items())
                       if path.startswith(inside) and not re.search(skip, path)} for files in (licenses, sources))
        texts = [(f"{path[len(inside):]} in {label}", text) for path, text in mine.items()]
        texts += source_notices(label, code, "\n".join(mine.values()))[0]
        libraries.append((library, match[1], texts))
    inside = tuple(library["path"] for library in bundled)
    licenses, sources = ({path: text for path, text in files.items() if not path.startswith(inside)}
                         for files in (licenses, sources))
    used, texts, credits = set(elect(license)), [], []
    unused = set(re.split(r"\s+(?:OR|AND)\s+|\s*[()/]\s*", license)) - used
    for path, text in sorted(licenses.items()):
        found = licenses_in(text)
        if found and found <= unused and not THIRD_PARTY.search(path):
            credits += copyright_lines(text)  # The crate's own offer of a license that is not used here.
        elif squash(text) != squash(license):
            texts.append((f"{path} in {name} {version}", text))
    known = "\n".join(text for _, text in texts)
    found, more = source_notices(f"{name} {version}", sources, known)
    return texts + found, unlisted(credits + more, known), libraries


def add_rust(audit):
    audit.crates = cargo_tree(audit.app, "normal,no-proc-macro")
    built = cargo_tree(audit.app, "normal,build,no-proc-macro")
    for (name, version), (license, _) in sorted(built.items()):
        native = crate_files(name, version)[2]
        if native and name not in reviewed()["native_code"]:
            audit.problem(f"{name} {version} has C, assembly or binary files ({native[0]}); review it")
        texts, credits, libraries = crate_notices(name, version, license)
        if (name, version) in audit.crates:
            audit.add("crate", name, version, license, texts, credits)
        for library, release, notices in libraries:
            audit.add("native", library["name"], release, library["license"], notices,
                      source=library["source"], note=library.get("note", ""))


def add_std(audit):
    """The standard library, with the crates its own rlibs name."""
    rustc = os.environ.get("RUSTC", "rustc")
    sysroot = Path(run(rustc, "--print", "sysroot").strip())
    release = re.search(r"^release: (\S+)", run(rustc, "-vV"), re.M)[1]
    libraries = sorted((sysroot / "lib/rustlib" / audit.target / "lib").glob("*.rlib"))
    if not libraries:
        raise Problem(f"no Rust standard library for {audit.target}; run rustup target add {audit.target}")
    review = reviewed()["std"]
    names = {re.sub(r"^lib|-[0-9a-f]+\.rlib$", "", path.name) for path in libraries}
    crates, versions = {name.replace("-", "_"): name for name in review["crates"]}, {}
    for path in libraries:
        for match in re.finditer(rb"[/\\]([A-Za-z][\w-]*?)-(\d+\.\d+\.\d+)(?![\w.+-])", path.read_bytes()):
            versions[match[1].decode().replace("-", "_")] = match[2].decode()
    texts = [("Unicode-3.0, for the character tables in the Rust standard library",
              read(sysroot / "share/doc/rust/licenses/Unicode-3.0.txt"))]
    audit.add("std", "std", release, review["license"], texts + [upstream(file) for file in review["texts"]],
              source=review["source"].replace("RELEASE", release), note=review["note"], pinned=False)
    for name in sorted(names - set(review["in_tree"]) - set(review["not_linked"])):
        if name not in crates:
            audit.problem(f"the Rust {release} standard library contains {name}; review it")
            continue
        crate = review["crates"][crates[name]]
        audit.add("std", crates[name], versions.get(name, ""), crate["license"],
                  [upstream(file) for file in crate.get("texts", ())], source=crate["source"],
                  note="" if name in versions else "The Rust toolchain does not record its version.", pinned=False)


# Swift


def add_swift(audit):
    """Check both the direct packages and all versions in the shared Swift lockfile."""
    spec = read(ROOT / "native/apple/registered.yml")
    pinned = {match[1]: match[2] for match in re.finditer(
        r"/([\w.-]+?)(?:\.git)?\n\s+exactVersion: (\S+)", spec)}
    lock = ROOT / "native/apple/Package.resolved"
    resolved = {pin["identity"]: pin["state"]["version"] for pin in json.loads(read(lock))["pins"]}
    for name in pinned:
        if name.lower() not in resolved:
            audit.problem(f"{name} has no entry in {lock.name}")
    packages = {item["identity"]: item for item in reviewed()["swift"]}
    for identity in sorted(set(resolved) | {name.lower() for name in pinned}):
        if identity not in packages:
            audit.problem(f"Swift package {identity} has no entry in notices/reviewed.json")
    for identity, item in packages.items():
        declared = {name.lower(): version for name, version in pinned.items()}
        for version in (declared.get(identity), resolved.get(identity)):
            if version and version != item["version"]:
                audit.problem(f"Swift package {identity} is at {version}, reviewed at {item['version']}")
        if identity not in resolved:
            audit.problem(f"{item['name']} is no longer in {lock.name}")
        if audit.app not in item["apps"]:
            continue
        audit.add("swift", item["name"], item["version"], item["license"],
                  [upstream(file) for file in item.get("texts", ())], source=item["source"],
                  note=item.get("note", ""), pinned=identity in declared or identity in resolved)


# Android


def unescape(text):
    """Undo protocol buffer text escapes, which the Gradle report uses for digests."""
    simple = {"n": 10, "r": 13, "t": 9, "a": 7, "b": 8, "f": 12, "v": 11, "\\": 92, '"': 34, "'": 39}
    out = bytearray()
    for octal, escaped, plain in re.findall(r"\\([0-7]{1,3})|\\(.)|([^\\]+)", text, re.S):
        out += bytes([int(octal, 8) & 255]) if octal else bytes([simple[escaped]]) if escaped else plain.encode()
    return bytes(out)


def maven_license(cache, group, artifact, version):
    """The license a POM states, or the one its parent states."""
    for pom in sorted((cache / group / artifact / version).glob("*/*.pom")):
        root = ElementTree.fromstring(re.sub(rb'\sxmlns="[^"]+"', b"", pom.read_bytes(), count=1))
        stated = [f"{item.findtext('name', '')} {item.findtext('url', '')}" for item in root.iterfind("licenses/license")]
        if stated:
            known = reviewed()["maven_licenses"]
            names = [next((name for pattern, name in known.items() if re.search(pattern, text, re.I)), squash(text))
                     for text in stated]
            return " OR ".join(dict.fromkeys(names))
        parent = root.find("parent")
        if parent is not None:
            return maven_license(cache, *(parent.findtext(tag).strip() for tag in ("groupId", "artifactId", "version")))
    return ""


def archive_notices(data, label):
    """License and notice files in a jar or aar, and in the jars inside it."""
    with zipfile.ZipFile(data) as archive:
        names = sorted(name for name in archive.namelist() if not name.endswith(("/", ".class")))
        for name in names:
            if name.endswith(".jar"):
                yield from archive_notices(io.BytesIO(archive.read(name)), label)
            elif name == "third_party_licenses.json":
                blob = archive.read("third_party_licenses.txt")
                for title, span in sorted(json.loads(archive.read(name)).items()):
                    yield f"{title}, in {label}", blob[span["start"]:span["start"] + span["length"]]
            elif LICENSE_FILE.search(name) and name != "third_party_licenses.txt":
                yield f"{name} in {label}", archive.read(name)


def add_android(audit):
    project = ROOT / "native/android/app"
    report = project / "build/outputs/sdk-dependencies/release/sdkDependencies.txt"
    if not report.exists():
        raise Problem("Gradle's dependency report is missing; run ./gradlew :app:assembleRelease in native/android")
    cache = Path(os.environ.get("GRADLE_USER_HOME", Path.home() / ".gradle")) / "caches/modules-2/files-2.1"
    found = {}
    for block in re.findall(r"^library \{\n(.*?)^\}", read(report), re.S | re.M):
        field = {name: value for name, value in re.findall(r'^\s+(\w+): "((?:[^"\\]|\\.)*)"', block, re.M)}
        group, artifact, version = field["groupId"], field["artifactId"], field["version"]
        found[f"{group}:{artifact}"] = version
        if "sha256" not in field:
            continue  # A platform or a redirect without files of its own.
        files = [path for path in sorted((cache / group / artifact / version).glob("*/*"))
                 if path.suffix in (".aar", ".jar")
                 and hashlib.sha256(path.read_bytes()).digest() == unescape(field["sha256"])]
        if not files:
            raise Problem(f"{group}:{artifact}:{version} is not in Gradle's cache as the report describes it")
        audit.add("maven", f"{group}:{artifact}", version, maven_license(cache, group, artifact, version),
                  archive_notices(files[0], f"{artifact} {version}"))
    script = read(project / "build.gradle.kts")
    # A platform (such as the Compose BOM) has no archive hash but can
    # change every version it supplies to the release configuration.
    declaration = r'(?:implementation\((?:platform\()?|val\s+\w+\s*=\s*platform\()'
    declarations = rf'^\s*{declaration}"([^":]+:[^":]+):?([^"]*)"\)'
    for name, version in re.findall(declarations, script, re.M):
        if name not in found or (version and found[name] != version):
            audit.problem(f"build.gradle.kts asks for {name}:{version}; the Gradle report is older. Rebuild first")


# Windows


def nuget_sections(title, text):
    """Split .NET's combined notice file, so that its parts are shared between packages."""
    if not text.startswith(".NET"):
        return [(title, text)]
    pieces = re.split(r"\n(?=License notice for |License for |Notice for )", text)
    return [(f"{piece.splitlines()[0].rstrip(':')} ({title})" if i else title, piece)
            for i, piece in enumerate(pieces)]


def add_windows(audit, assets):
    project = ROOT / "native/windows/Desktop"
    assets = assets or project / "obj/project.assets.json"
    if not assets.exists():
        raise Problem("NuGet's asset file is missing; run native/windows/build.ps1 or dotnet restore")
    graph = json.loads(read(assets))
    framework = next(iter(graph["project"]["frameworks"].values()))
    target = next(value for name, value in graph["targets"].items() if name.endswith("/win-x64"))
    packages = [name.split("/") for name, item in target.items() if item["type"] == "package"]
    packs = [[item["name"], item["version"].strip("[]").split(",")[0]]
             for item in framework.get("downloadDependencies", ()) for name in framework["frameworkReferences"]
             if item["name"].startswith(name) or name.startswith(item["name"])]
    folders = [Path(folder) for folder in graph["packageFolders"]]
    for name, version in sorted(packages + packs):
        if f"nuget:{name}" in reviewed()["not_shipped"]:
            continue
        folder = next((path for path in (base / name.lower() / version for base in folders) if path.exists()), None)
        if not folder:
            raise Problem(f"{name} {version} is not in NuGet's cache; run dotnet restore")
        expected = graph["libraries"].get(f"{name}/{version}", {}).get("sha512")
        actual = json.loads(read(folder / ".nupkg.metadata"))["contentHash"]
        if expected and expected != actual:
            raise Problem(f"{name} {version}: the cached package does not match project.assets.json")
        add_nuget(audit, name, version, folder, [name, version] not in packs)
    script = read(project / "Spoke.Desktop.csproj")
    for name, version in re.findall(r'<PackageReference Include="([^"]+)" Version="([^"]+)"', script):
        if [name, version] not in packages:
            audit.problem(f"Spoke.Desktop.csproj asks for {name} {version}; NuGet's asset file is older. Restore first")


def add_nuget(audit, name, version, folder, pinned):
    spec = ElementTree.fromstring(re.sub(rb'\sxmlns="[^"]+"', b"", next(folder.glob("*.nuspec")).read_bytes()))
    license, url = spec.find("metadata/license"), spec.findtext("metadata/licenseUrl", "")
    # WindowsPath sorts case-insensitively, changing the notice numbers for
    # packages that include both NOTICE.txt and license.txt.
    paths = sorted(folder.rglob("*"), key=lambda path: path.parts)
    files = {path.relative_to(folder).as_posix(): read(path) for path in paths
             if path.is_file() and path.suffix.lower() in (".txt", ".md", "") and LICENSE_FILE.search(path.name)}
    if license is not None and license.get("type") == "expression":
        stated = license.text.strip()
    elif license is not None:
        text = read(folder / license.text.strip().replace("\\", "/"))
        files.setdefault(license.text.strip().replace("\\", "/"), text)
        stated = stated_terms(digest(text)) or " AND ".join(sorted(licenses_in(text)))
        if not stated:
            audit.problem(f"{name} {version}: {license.text.strip()} is not reviewed (digest {digest(text)})")
    else:
        stated = stated_terms(url) or url
    texts = [piece for path, text in files.items() for piece in nuget_sections(f"{path} in {name} {version}", text)]
    crates = set().union(*(crates_named(path.read_bytes()) for path in folder.glob("**/win-x64/**/*.dll")))
    if crates != set(reviewed()["packages"].get(f"nuget:{name}", {}).get("crates", ())):
        audit.problem(f"{name} {version}: its libraries contain other Rust crates than reviewed:"
                      f" {', '.join(sorted(crates)) or 'none'}")
    note = f"Contains the Rust crates {', '.join(sorted(crates))}." if crates else ""
    audit.add("nuget", name, version, stated, texts, note=note, pinned=pinned)


def stated_terms(mark):
    """Find reviewed terms by the digest of their text or by their address."""
    return next((name for name, item in reviewed()["terms"].items() if mark in item.get("marks", ())), "")


# Output


def collect(app, windows_assets=None):
    audit = Audit(app)
    for item in reviewed()["other"]:
        if app in item["apps"]:
            file, pattern = item["evidence"]
            match = re.search(pattern, read(ROOT / file)) if (ROOT / file).exists() else None
            if not match:
                raise Problem(f"{item['name']} is no longer visible in {file}; update notices/reviewed.json")
            audit.add(item["kind"], item["name"], match[1] if match.re.groups else "", item["license"],
                      source=item["source"], note=item["note"])
    add_rust(audit)
    add_std(audit)
    if app == "windows":
        add_windows(audit, windows_assets)
    elif app == "android":
        add_android(audit)
    else:
        add_swift(audit)
    order = list(SECTIONS)
    audit.parts.sort(key=lambda part: (order.index(part.kind), part.name.lower(), part.version))
    return audit


def ranges(numbers):
    """[1, 4, 5, 6] as '1, 4-6'."""
    runs = []
    for number in sorted(set(numbers)):
        if runs and runs[-1][1] == number - 1:
            runs[-1][1] = number
        else:
            runs.append([number, number])
    return ", ".join(str(a) if a == b else f"{a}-{b}" for a, b in runs)


def number_texts(part, texts):
    """Add a part's texts to the shared list. Returns their digests and its copyright lines."""
    apache = next(iter(texts))
    marks = [apache] if any(name.startswith("Apache-2.0") for name in part.used) else []
    credits = list(part.credits)
    for title, body in part.texts:
        body = without_apache(body)
        if APACHE_MARK in body:
            marks.append(apache)
        rest = [line for line in body.replace(APACHE_MARK, "").split("\n") if line.strip()]
        names = copyright_lines("\n".join(rest))
        if len(names) == len(rest):
            credits += names  # Only the filled-in blanks of the Apache License are left.
            continue
        mark = digest(body)
        texts.setdefault(mark, (len(texts) + 1, title, body))
        marks.append(mark)
    return list(dict.fromkeys(marks)), unlisted(credits, "")


def describe(part, credits, numbers):
    """One entry of the list at the top of the notice file."""
    terms = reviewed()["terms"]
    license = " AND ".join(terms[name]["name"] if name in terms else name for name in part.used) or "not stated"
    if part.offered and part.offered != " AND ".join(part.used) and not set(part.used) & set(terms):
        license += f" (offered as {part.offered})"
    lines = [f"License: {license}", *credits, part.note, part.source]
    lines += [f"Terms: {terms[name]['link']}" for name in part.used if name in terms]
    lines += [f"Texts: {ranges(numbers)}"] if numbers else []
    return [f"{part.name} {part.version}".strip(), *(f"  {line}" for line in lines if line), ""]


def render(audit):
    """Build the notice file and its inventory. Equal input gives equal bytes."""
    project = read(ROOT / "LICENSE")
    texts = {digest(project): (1, "Apache License, Version 2.0", project)}
    index, inventory, kind = [], [], None
    for part in audit.parts:
        if part.kind != kind:
            kind = part.kind
            index += [SECTIONS[kind], "-" * len(SECTIONS[kind]), ""]
        marks, credits = number_texts(part, texts)
        index += describe(part, credits, [texts[mark][0] for mark in marks])
        entry = {"kind": part.kind, "name": part.name, "version": part.version, "license": part.offered,
                 "used": " AND ".join(part.used), "note": part.note, "source": part.source, "texts": marks}
        entry = {key: value for key, value in entry.items() if value}
        inventory.append(entry if part.pinned else {**entry, "pinned": False})
    lines = [
        f"Third-party notices for Spoke on {TITLES[audit.app]}", "=" * 72, "",
        "Spoke is licensed under the Apache License, Version 2.0, which is text 1 below.",
        "The app also contains the third-party software listed here. Each entry names",
        "the license it is used under and the texts that belong to it. The texts follow",
        "the list and keep their original wording.", "", *index, "Texts", "=" * 72, "",
    ]
    for number, title, body in texts.values():
        lines += [f"Text {number}: {title}", "-" * 72, "", body, "", ""]
    bundle = "\n".join(lines).rstrip("\n") + "\n"
    head = {
        "app": audit.app, "target": audit.target, "license": "Apache-2.0",
        "bundle_sha256": hashlib.sha256(bundle.encode()).hexdigest(),
        "open": [{key: item[key] for key in ("id", "what", "links")} for item in audit.open_items()],
    }
    entries = ",\n".join("    " + json.dumps(entry, ensure_ascii=False) for entry in inventory)
    record = json.dumps(head, indent=2, ensure_ascii=False)[:-2] + f',\n  "parts": [\n{entries}\n  ]\n}}\n'
    return bundle, record


def paths(app):
    return NOTICES / app / "ThirdPartyNotices.txt", NOTICES / "inventory" / f"{app}.json"


def generate(apps, windows_assets=None):
    audits = [collect(app, windows_assets) for app in apps]
    problems = [f"{audit.app}: {message}" for audit in audits for message in audit.problems]
    if set(apps) == set(TARGETS):
        used = set().union(*(audit.used_reviews for audit in audits))
        problems += [f"notices/reviewed.json lists {key}, which no app ships"
                     for key in sorted(set(reviewed()["packages"]) - used)]
    if problems:
        return problems
    for audit in audits:
        for path, text in zip(paths(audit.app), render(audit)):
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(text.encode())
        print(f"{audit.app}: {len(audit.parts)} parts, {len(audit.open_items())} open items")
    return []


# Checks


ARCHIVE = b"!<arch>\n"  # How every static library starts.


def compare(then, now, release):
    """Differences between two inventories, as (errors, warnings)."""
    old, new = ({(part["kind"], part["name"], part.get("version", "")): part for part in side["parts"]}
                for side in (then, now))
    errors, warnings = [], []
    for key in sorted(set(old) | set(new)):
        if old.get(key) == new.get(key):
            continue
        state = "is new" if key not in old else "is no longer used" if key not in new else "has different notices"
        pinned = (new.get(key) or old[key]).get("pinned", True)
        (errors if release or pinned else warnings).append(f"{key[1]} {key[2]} {state}")
    return errors, warnings


def check(app, built, release, windows_assets=None):
    """Compare the committed notices with this machine's build. Returns (errors, warnings)."""
    if not all(path.exists() for path in paths(app)):
        return [f"{app}: no committed notices; run python3 scripts/notices.py generate"], []
    audit = collect(app, windows_assets)
    fresh = render(audit)
    committed = tuple(path.read_bytes().decode().replace("\r\n", "\n") for path in paths(app))
    then, now = json.loads(committed[1]), json.loads(fresh[1])
    errors, warnings = compare(then, now, release)
    if hashlib.sha256(committed[0].encode()).hexdigest() != then["bundle_sha256"]:
        errors.append("the notice file was edited after it was generated")
    elif not errors and not warnings and fresh != committed:
        errors.append("the parts match, but the files differ from what this script writes")
    libraries = [path for path in built if is_library(path)]
    for path in built:
        errors += check_library(audit, path) if path in libraries else check_package(audit, path, committed[0])
    if release and len(libraries) == len(built):
        errors.append("no finished app to look into; pass --built")
    (errors if release else warnings).extend(f"open: {item['id']}: {item['what']}" for item in audit.open_items())
    return [f"{app}: {text}" for text in audit.problems + errors], [f"{app}: {text}" for text in warnings]


def is_library(path):
    if path.is_dir():
        return False
    with path.open("rb") as file:
        return file.read(len(ARCHIVE)) == ARCHIVE


def other_build(path, crates):
    """The error for compiled code with crates that the notices do not cover."""
    names = ", ".join(sorted(crates))
    return [f"{path.name} is not from this Cargo.lock and needs a rebuild. It also contains {names}"] if names else []


def package_files(path):
    """Yield relative paths and bytes, including repeated ZIP entries."""
    if path.is_dir():
        for file in sorted(path.rglob("*")):
            if file.is_file():
                yield file.relative_to(path).as_posix(), file.read_bytes()
    elif zipfile.is_zipfile(path):
        with zipfile.ZipFile(path) as archive:
            for entry in archive.infolist():
                if not entry.is_dir():
                    yield entry.filename, archive.read(entry)
    else:
        raise Problem(f"{path.name} is not a static library, an app folder, an APK or a ZIP")


def check_package(audit, path, bundle):
    """Look in a finished app for the committed notice file and for crates it does not cover."""
    name = "ThirdPartyNotices.txt"
    notices, crates, errors = [], set(), []
    runtime, writer = [], []
    android = audit.app == "android"
    for member, data in package_files(path):
        file = member.rsplit("/", 1)[-1]
        if file == name:
            notices.append((member, data))
        elif android and file == "liblitert-lm.so":
            runtime.append((member, data))
        elif android and file == "libisolated_writer.so":
            writer.append((member, data))
        elif android and file.lower().endswith(".litertlm"):
            errors.append(f"{path.name} contains a model file")
        elif "spoke" in file.lower():  # Microsoft's libraries contain crates of their own.
            crates |= crates_named(data)
    if android and (writer or runtime):
        if len(writer) != 1 or len(runtime) != 1 or len(notices) != 1:
            errors.append(f"{path.name} needs one writer, one runtime and one notice")
        else:
            if __package__:
                from .android_writer import verify_bundle
            else:
                from android_writer import verify_bundle
            failure = verify_bundle(runtime[0][1], notices[0][1], package=path,
                                    library_path=runtime[0][0], writer_path=writer[0][0],
                                    notice_path=notices[0][0], writer=writer[0][1])
            if failure:
                errors.append(f"{path.name}: {failure}")
    elif android:
        prefix = "base/" if path.suffix.lower() == ".aab" else ""
        if notices != [(prefix + "assets/" + name, bundle.encode("utf-8"))]:
            errors.append(f"{path.name} needs one exact copy of {name} in its assets")
    else:
        # Check the location the app reads. A copy in a nested framework
        # or elsewhere in the archive won't appear in Settings.
        root = {"macos": "Spoke.app/", "ios": "Payload/Spoke.app/", "windows": ""}[audit.app]
        if path.is_dir() and path.suffix == ".app":
            root = ""
        resource = "Contents/Resources/" if audit.app == "macos" else ""
        expected = root + resource + name
        if len(notices) != 1 or notices[0][0] != expected:
            errors.append(f"{path.name} needs one copy of {expected}")
        elif notices[0][1].replace(b"\r\n", b"\n") != bundle.encode("utf-8"):
            errors.append(f"{path.name} contains another version of {name}")
    return errors + other_build(path, crates - {" ".join(crate) for crate in audit.crates})


def archive_members(path):
    """File names in a static library, in GNU, BSD or Microsoft format."""
    with open(path, "rb") as file:
        file.seek(len(ARCHIVE))
        table = b""
        while True:
            header = file.read(60)
            if len(header) < 60:
                return
            name, size = header[:16].decode("latin-1").rstrip(), int(header[48:58])
            following = file.tell() + size + size % 2
            if name == "//":
                table = file.read(size)
            elif name.startswith("#1/"):
                yield file.read(int(name[3:])).rstrip(b"\0").decode("latin-1")
            elif re.fullmatch(r"/\d+", name):
                yield re.split(rb"[\n\0]", table[int(name[1:]):], maxsplit=1)[0].decode("latin-1").rstrip("/")
            else:
                yield name.rstrip("/")
            file.seek(following)


def check_library(audit, path):
    """Fail on crates in the built library that the notices do not cover."""
    std = reviewed()["std"]
    known = {library.replace("-", "_") for _, library in audit.crates.values()}
    known |= {name.replace("-", "_") for name in std["crates"]} | set(std["in_tree"])
    known |= {name.replace("-", "_") for name in own_crates()} | {"spoke"}
    inside = {match[1] for match in (re.match(r"(.+?)-[0-9a-f]{16}\.", name) for name in archive_members(path)) if match}
    if not inside & known:
        raise Problem(f"{path.name} has no Rust objects to compare")
    # The names of the objects have no version. The paths inside them do.
    versions = crates_named(path.read_bytes()) - {" ".join(crate) for crate in audit.crates}
    return other_build(path, inside - known or versions)


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("command", choices=("generate", "check"))
    parser.add_argument("--app", action="append", choices=TARGETS, help="limit the run to one app; repeatable")
    parser.add_argument("--built", action="append", default=[], metavar="APP=PATH",
                        help="with check: a static library, app folder, APK or ZIP to look into; repeatable")
    parser.add_argument("--windows-assets", type=Path, metavar="PATH",
                        help="use the project.assets.json from the Windows package verification restore")
    parser.add_argument("--release", action="store_true",
                        help="with check: also fail on open items, toolchain changes and a missing --built app")
    options = parser.parse_args()
    apps = options.app or list(TARGETS)
    built = {app: [] for app in apps}
    for item in options.built:
        app, _, path = item.partition("=")
        if app not in built or not Path(path).exists():
            parser.error(f"--built {item}: expected APP=PATH with one of the checked apps and an existing path")
        built[app].append(Path(path))
    try:
        if options.command == "generate":
            errors, warnings = generate(apps, options.windows_assets), []
        else:
            results = [check(app, built[app], options.release, options.windows_assets) for app in apps]
            errors, warnings = ([line for result in results for line in result[i]] for i in (0, 1))
    except Problem as problem:
        errors, warnings = [str(problem)], []
    for line in warnings:
        print(f"warning: {line}")
    for line in errors:
        print(f"error: {line}", file=sys.stderr)
    if not errors and options.command == "check":
        print(f"Notices match for {', '.join(apps)}")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
