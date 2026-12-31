"""Verify a Windows release ZIP against this checkout and the tested executables.

Python 3.11+. Never extracts files or executes code from the archive.
With --smoke the two local Windows binaries exchange selections and
edited copies of a generated world. Check both directions of vertical
pastes and verify the input files after every operation.
"""
import argparse
import hashlib
import os
from pathlib import Path
import posixpath
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from urllib.parse import unquote, urlsplit
import zipfile

REPO = Path(__file__).resolve().parents[1]
PREFIX = "MCA Selector/"
SUBSYSTEMS = {"MCA Selector.exe": 2, "mca-selector-cli.exe": 3}
BINARIES = set(SUBSYSTEMS)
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


def check_executable(data, path):
    # PE32+ on x86-64, with the correct Windows subsystem for each entry point.
    require(len(data) >= 64 and data[:2] == b"MZ", f"Missing DOS header in {path}")
    pe = int.from_bytes(data[60:64], "little")
    opt = pe + 24
    require(pe >= 64 and opt + 70 <= len(data) and data[pe:pe + 4] == b"PE\0\0",
            f"Missing PE header in {path}")
    require(int.from_bytes(data[pe + 4:pe + 6], "little") == 0x8664,
            f"Expected x86-64 machine in {path}")
    size = int.from_bytes(data[pe + 20:pe + 22], "little")
    require(size >= 70 and opt + size <= len(data)
            and int.from_bytes(data[opt:opt + 2], "little") == 0x20B,
            f"Invalid PE32+ header in {path}")
    require(int.from_bytes(data[opt + 68:opt + 70], "little") == SUBSYSTEMS[path],
            f"Wrong Windows subsystem in {path}")


def smoke_test(tested, version):
    require(sys.platform == "win32", "Use --smoke on Windows")
    tested = tested.resolve()
    with tempfile.TemporaryDirectory(prefix="MCA Selector check ") as folder:
        root = Path(folder)
        world = root / "test world"

        appdata = root / "local settings"
        env = dict(os.environ, APPDATA=str(appdata), LOCALAPPDATA=str(appdata))

        def invoke(name, *args):
            return subprocess.run([tested / name, *args], cwd=root, env=env, timeout=60,
                                  capture_output=True, creationflags=subprocess.CREATE_NO_WINDOW)

        def run(name, *args):
            process = invoke(name, *args)
            require(process.returncode == 0, f"{name} failed: {process.stderr!r}")
            return process.stdout.decode("utf8").strip()

        def snapshot(source):
            return {p.relative_to(source): hashlib.sha256(p.read_bytes()).digest()
                    for p in source.rglob("*") if p.is_file()}

        run("mca-selector-cli.exe", "-m", "fixture", "-o", world, "--side", "1")
        before = snapshot(world)
        require(Path("region/r.0.0.mca") in before, "Test world has no region")
        cli = "mca-selector-cli.exe"
        for option in ("-v", "-V", "--version"):
            require(run(cli, option) == "MCA Selector " + version,
                    f"Wrong version for {option}")
        # The CLI forwards editor requests to the desktop. Use an invalid
        # locale that only the desktop checks before opening a window.
        def reject(executable, message, *options):
            result = subprocess.run([executable, *options, "--locale", "invalid test locale 🌍"], cwd=root, env=env,
                                    timeout=15, capture_output=True,
                                    creationflags=subprocess.CREATE_NO_WINDOW)
            require(result.returncode != 0 and message in result.stderr,
                    f"Unexpected launch result for {executable.name}: {result.stderr!r}")

        bad_locale = "Unknown locale invalid test locale 🌍".encode()
        reject(tested / cli, bad_locale)
        reject(tested / cli, bad_locale, "--mode", "open", "--world", world)
        reject(tested / cli, bad_locale, "-m", "open", "--region", world / "region")
        isolated = root / "isolated"
        isolated.mkdir()
        copy = isolated / cli
        shutil.copyfile(tested / cli, copy)
        reject(copy, b"same ZIP")
        reject(copy, b"same ZIP", "-m", "open", "--world", world)
        (isolated / "MCA Selector.exe").write_bytes(b"mismatched companion")
        reject(copy, b"same ZIP")
        reject(copy, b"same ZIP", "-m", "open", "--region", world / "region")
        require(run(copy, "-m", "scan", "-w", world) == "1 region | 1024 chunks",
                "Standalone CLI required an installed desktop")
        print("Paired launch, missing and mismatched companions and standalone CLI verified")
        count = run(cli, "-d", "-m", "scan", "-w", world)
        require(count == "1 region | 1024 chunks", f"Unexpected scan result: {count}")
        log = (appdata / "MCA Selector" / "cli.log").read_text(encoding="utf8")
        require("index regions=1 chunks=1024" in log and "result=ok" in log, "Invalid scan log")
        require(world.name not in log and str(root) not in log, "World path in debug log")
        require(snapshot(world) == before, "Scan changed the test world")
        print("CLI version aliases and debug scan verified")
        # Independent of either program's CSV and query implementation.
        coords = [(x, z) for z in range(32) for x in range(32) if (193 * x + 317 * z) % 12000 < 1200]
        expected = {f"0;0;{x};{z}" for x, z in coords}
        sand = {f"0;0;{x};{z}" for x, z in coords if (x + z) % 4 == 0}

        def batch(name, mode, source, out, *args):
            prior = snapshot(source)
            run(name, "-m", mode, "-w", source, "-o", out, *args)
            require(snapshot(source) == prior, f"{name} {mode} modified {source.name}")
            if mode == "import":
                require(snapshot(world) == before, f"{name} modified the import source")

        def select(name, source, query, csv, wanted=expected):
            batch(name, "select", source, csv, "-q", query)
            rows = csv.read_text(encoding="utf8").splitlines()
            require(len(rows) == len(wanted) and set(rows) == wanted,
                    f"Unexpected selection in {name} for {source.name} with {query}")

        desktop = "MCA Selector.exe"
        terrain = root / "varied terrain"
        run(cli, "-m", "fixture", "-o", terrain, "--side", "1", "--terrain")
        original = snapshot(terrain)
        flags = ("--render-shade", "--render-water-shade", "--render-height-shade")
        for name in (cli, desktop):
            images = []
            for label, values in [("canonical", ("true", "false", "false")), ("alias", ("1", "0", "FaLsE"))]:
                path = root / f"{name}-{label}.png"
                options = [arg for pair in zip(flags, values, strict=True) for arg in pair]
                batch(name, "image", terrain, path, *options)
                images.append(path.read_bytes())
            require(images[0].startswith(b"\x89PNG\r\n\x1a\n") and images[0] == images[1],
                    f"{name} rendered different PNGs for equivalent shading settings")
            for flag, value in zip(flags, ("2", "yes", "off"), strict=True):
                path = root / f"{name}-{flag}.png"
                result = invoke(name, "-m", "image", "-w", terrain, "-o", path, flag, value)
                require(result.returncode == 2 and flag.encode() in result.stderr and not path.exists(),
                        f"{name} did not reject {flag} {value} before output: {result.stderr!r}")
            require(snapshot(terrain) == original, f"{name} shading checks changed the input")
        print("Both executables verified equivalent PNG shading options and rejected invalid values")

        for importer, editor, shift in [(cli, desktop, 1), (desktop, cli, -1)]:
            selection = root / (importer + ".csv")
            select(importer, world, "Status = full AND InhabitedTime < 1200", selection)
            print(f"{importer} selected all {len(expected)} expected chunks without changing the world")

            # Only the source exists. Both binaries must preserve the empty
            # CSV position through selection, relocate the chunk and clear its old slot.
            pair = root / f"pair {shift}.csv"
            pair.write_text("0;0;31;0\n1;0;32;0\n", encoding="utf8")
            moved = root / f"moved {shift}"
            links = ("--move-structure-references",) if shift > 0 else ()
            batch(importer, "swap", world, moved, "-s", pair, *links)
            row = "xPos >= 31 AND zPos = 0"
            select(editor, moved, row, root / f"destination {shift}.csv", {"1;0;32;0"})
            restored = root / f"restored {shift}"
            batch(editor, "swap", moved, restored, "-s", pair, *links)
            select(importer, restored, row + " AND InhabitedTime = 5983",
                   root / f"source {shift}.csv", {"0;0;31;0"})
            print(f"{importer} and {editor} moved a chunk across a region boundary and back")

            # Each chunk has one solid section at Y=3. Clearing the pasted
            # section by its expected Y catches a paste at the wrong height.
            cleared = root / f"cleared {shift}"
            pasted = root / f"pasted {shift}"
            final = root / f"final {shift}"
            batch(editor, "change", world, cleared, "-s", selection, "--fields", "DeleteSections=3")
            air = "Palette = air AND Biome = plains"
            select(importer, cleared, air, cleared.with_suffix(".csv"))
            batch(importer, "import", cleared, pasted, "--source-world", world, "--source-selection", selection,
                  "--sections", "3", "--y-offset", str(shift), "--overwrite")
            select(editor, pasted, 'Palette = "air,sand"', root / f"sand {shift}.csv", sand)
            select(editor, pasted, 'Palette = "air,grass_block"', root / f"grass {shift}.csv", expected - sand)
            batch(editor, "change", pasted, final, "-s", selection, "--fields", f"DeleteSections={3 + shift}")
            select(importer, final, air, final.with_suffix(".csv"))
            print(f"{importer} and {editor} verified section edits with Y offset {shift:+d}")


def check(archive, tested):
    package = tomllib.loads((REPO / "rust/Cargo.toml").read_text(encoding="utf8"))["package"]
    # Only the public README links use the base release. The executables
    # must report their full development version in the smoke tests.
    tag = "v" + package["version"].removesuffix("+dev")
    with zipfile.ZipFile(archive) as z:
        names = z.namelist()
        require(len(set(names)) == len(names), "Duplicate files in ZIP")
        notices = z.read(PREFIX + "THIRD-PARTY.txt").decode("utf8")
        refs = set(re.findall(r"^See (licenses/[\w.-]+\.txt)\.", notices, re.M))
        require(refs and "gpui " in notices and "plotters " in notices, "Incomplete notices")
        accesskit = (REPO / "licenses/accesskit.txt").read_text(encoding="utf8")
        require("accesskit_windows " in notices and accesskit in notices.replace("\r\n", "\n")
                and all(marker in accesskit for marker in ("LICENSE-APACHE", "LICENSE-MIT",
                                                          "LICENSE.chromium", "Copyright 2015 The Chromium Authors")),
                "Missing AccessKit or Chromium attribution")
        require("licenses/minecraft-data.txt" in refs and "PrismarineJS minecraft-data " in notices,
                "Missing minecraft-data attribution")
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
                check_executable(data, path)
                print(path, hashlib.sha256(data).hexdigest())
        for url in (f"download/{tag}/{archive.name}", f"tag/{tag}"):
            require(f"]({RELEASES}{url})" in guides["README.md"], f"README missing {url}")
        links = check_links(guides, files)
    print(f"v{package['version']} verified {len(files)} files, {len(guides)} guides and {links} local links")
    print(archive.name, hashlib.sha256(archive.read_bytes()).hexdigest())
    return package["version"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--tested", required=True, type=Path,
                        help="folder containing both previously tested Windows executables")
    parser.add_argument("--smoke", action="store_true",
                        help="run the trusted local --tested binaries on a disposable world")
    args = parser.parse_args()
    version = check(args.archive, args.tested)
    if args.smoke:
        smoke_test(args.tested, version)
