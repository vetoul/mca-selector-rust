"""Verify a Windows release ZIP against this checkout and the tested executables.

Python 3.11+. Never extracts files or executes code from the archive.
"""
import argparse
import hashlib
from pathlib import Path
import posixpath
import re
import tomllib
from urllib.parse import unquote, urlsplit
import zipfile

REPO = Path(__file__).resolve().parents[1]
PREFIX = "MCA Selector/"
BINARIES = {"MCA Selector.exe", "mca-selector-cli.exe"}
RELEASES = "https://github.com/vetoul/mca-selector-rust/releases/"


def require(ok, message):
    if not ok:
        raise ValueError(message)


def check_links(guides, files):
    links = 0
    for path, markdown in guides.items():
        # The guides use simple relative links and unique section titles.
        require(markdown.count(chr(96) * 3) % 2 == 0, f"Unclosed code fence in {path}")
        for raw in re.findall(r"\]\(([^)]+)\)", markdown):
            link = urlsplit(raw)
            if link.scheme == "https":
                continue
            require(not link.scheme and not link.netloc, f"Unexpected link in {path}: {raw}")
            target = posixpath.normpath(posixpath.join(posixpath.dirname(path),
                                                       unquote(link.path))) if link.path else path
            require(target in files, f"Missing target in {path}: {raw}")
            if link.fragment:
                titles = re.findall(r"^#+ (.+)$", guides.get(target, ""), flags=re.M)
                anchors = {re.sub(r"[^\w -]", "", t.lower()).replace(" ", "-") for t in titles}
                require(unquote(link.fragment) in anchors, f"Missing section in {path}: {raw}")
            links += 1
    return links


def check(archive, tested):
    package = tomllib.loads((REPO / "rust/Cargo.toml").read_text(encoding="utf8"))["package"]
    tag = "v" + package["version"]
    with zipfile.ZipFile(archive) as z:
        names = z.namelist()
        require(len(set(names)) == len(names), "Duplicate files in ZIP")
        notices = z.read(PREFIX + "THIRD-PARTY.txt").decode("utf8")
        refs = set(re.findall(r"^See (licenses/[\w.-]+\.txt)\.", notices, re.M))
        require(refs and "gpui " in notices and "plotters " in notices, "Incomplete notices")
        sources = {"README.md", "LICENSE", "licenses/conic-worldmap.txt",
                   "licenses/mca-selector.txt"} | refs
        sources.update("docs/" + p.name for p in (REPO / "docs").glob("*.md"))
        files = sources | BINARIES | {"THIRD-PARTY.txt"}
        unexpected = set(names) ^ {PREFIX + path for path in files}
        require(not unexpected, f"Unexpected or missing files: {sorted(unexpected)}")
        guides = {}
        for path in sorted(sources | BINARIES):
            data = z.read(PREFIX + path)
            expected = (tested if path in BINARIES else REPO) / path
            require(data and data == expected.read_bytes(), f"Content mismatch for {path}")
            if path.endswith(".md"):
                guides[path] = data.decode("utf8")
            if path in BINARIES:
                print(path, hashlib.sha256(data).hexdigest())
        for url in (f"download/{tag}/{archive.name}", f"tag/{tag}"):
            require(f"]({RELEASES}{url})" in guides["README.md"], f"README missing {url}")
        links = check_links(guides, files)
    print(f"{tag} verified {len(files)} files, {len(guides)} guides and {links} local links")
    print(archive.name, hashlib.sha256(archive.read_bytes()).hexdigest())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--tested", required=True, type=Path,
                        help="folder containing both previously tested Windows executables")
    args = parser.parse_args()
    check(args.archive, args.tested)
