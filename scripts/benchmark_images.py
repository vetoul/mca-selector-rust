"""Compare full-resolution PNG exports over dense or uneven generated terrain.

Requires Python 3.10+, Pillow, NumPy and nbtlib. Supply the original Java
2.9 JAR and a JavaFX module path for a three-way, empty-cache comparison.
Without Java, test two Rust builds with both empty and populated caches.
Use --cache-only to time reading the same populated SQLite tiles without PNG work.
Use --compare-encoders when the two builds intentionally differ in PNG encoding.
"""
import argparse
import csv
from contextlib import closing
from hashlib import sha256
from itertools import permutations, product
import os
from pathlib import Path
import sqlite3
from statistics import median
import subprocess
from tempfile import TemporaryDirectory

from PIL import Image

from benchmark_import import digest, java_runtime
from benchmark_layer_edits import timed
from benchmark_materials import JAVA_SHA256
from benchmark_scripts import snapshot
from validate_anvil import records

FLAGS = getattr(subprocess, "CREATE_NO_WINDOW", 0)


def environment(home):
    return dict(os.environ, APPDATA=str(home), LOCALAPPDATA=str(home), XDG_CACHE_HOME=str(home),
                HOME=str(home), TEMP=str(home), TMP=str(home), RAYON_NUM_THREADS="4")


def cave_regions(world, side):
    """Build a 1.17.1 cave with a grass and stone floor below an uneven ceiling."""
    import nbtlib as n
    from validate_biomes import add_chunk, grid

    palette = n.List([n.Compound(Name=n.String("minecraft:" + name))
                      for name in ("grass_block", "stone", "air")])

    def block(x, y, z):
        if y >= 6 + (x + z) % 8:
            return 1
        if y > 1 + (x ^ z) % 4:
            return 2
        return 0 if (x + z) % 5 == 0 else 1

    words = n.LongArray([sum(block(x, y, z) << (4 * x) for x in range(16))
                         for y in range(16) for z in range(16)])
    sections = n.List([n.Compound(Y=n.Byte(4), Palette=palette, BlockStates=words)])
    grids = [grid(2730, 1024, i) for i in (0, 1, 2, 4, 6, 19, 21, 165)]
    for rx, rz in product(range(side), repeat=2):
        data = bytearray(8192)
        for slot in range(1024):
            x, z = rx * 32 + slot % 32, rz * 32 + slot // 32
            level = n.Compound(Biomes=grids[(x + 3 * z) % len(grids)], Sections=sections,
                               xPos=n.Int(x), zPos=n.Int(z), Status=n.String("full"),
                               TerrainPopulated=n.Byte(1))
            add_chunk(data, slot, n.File({"DataVersion": n.Int(2730), "Level": level}))
        (world / "region" / f"r.{rx}.{rz}.mca").write_bytes(data)


def generate(root, cli, side, mixed, *, caves=False):
    world = root / "generated terrain"
    # Cave regions replace the seed region, so only generate one in that case.
    subprocess.run([cli, "-m", "fixture", "--terrain", "--side", str(1 if caves else side), "-o", world],
                   cwd=root, capture_output=True, timeout=180, env=environment(root),
                   creationflags=FLAGS, check=True)
    if caves:
        cave_regions(world, side)
    regions = {}
    for path in sorted((world / "region").glob("*.mca")):
        x, z = map(int, path.name.split(".")[1:3])
        if mixed and x % 4:
            # Keep the first chunk of three columns out of four. Rebase its
            # single sector after a fresh header and confirm its record.
            first = next(records(path))
            slot, stamp, data = first
            assert slot == 0 and 5 <= len(data) <= 4096
            header = bytearray(8192)
            header[:4] = bytes([0, 0, 2, 1])
            header[4096:4100] = stamp
            path.write_bytes(header + data.ljust(4096, b"\0"))
            assert list(records(path)) == [first]
            regions[x, z] = 1
        else:
            assert sum(1 for _ in records(path)) == 1024
            regions[x, z] = 1024
    assert len(regions) == side ** 2
    selection = root / "all.csv"
    selection.write_text("".join(f"{x};{z}\n" for x, z in sorted(regions)), encoding="ascii")
    return world, selection, regions


def cache(home, regions, *, include_saved=False):
    path = home / "MCA Selector" / "tiles.sqlite"
    with closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True)) as db:
        assert db.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
        rows = db.execute("SELECT x, z, stamp, data, saved FROM tiles")
        tiles = {(x, z): (stamp, sha256(data).digest(), saved if include_saved else None)
                 for x, z, stamp, data, saved in rows}
        assert tiles.keys() == regions.keys()
        return tiles


def compare_reads(root, args, writer):
    """Measure repeated SQLite reads without image encoding or cache refreshes."""
    programs = {"previous": args.previous.resolve(strict=True), "rust": args.cli.resolve(strict=True)}
    world, selection, regions = generate(root, programs["previous"], args.side, args.mixed)
    before, selection_hash = snapshot(world), digest(selection)
    print(f"{len(regions)} regions with {sum(regions.values()):,} chunks")
    home = root / "primed"
    home.mkdir()
    env = environment(home)
    options = ["-m", "cache", "-w", world, "-s", selection, "--write-threads", "1"]
    subprocess.run([programs["previous"], *options, "--process-threads", "4"], cwd=home, env=env,
                   capture_output=True, timeout=180, creationflags=FLAGS, check=True)
    reference = cache(home, regions, include_saved=True)
    samples = {}
    for turn in range(1 + 2 * args.cycles):
        order = list(programs) if turn % 2 == 0 else list(reversed(programs))
        for workers in (1, 4):
            for position, name in enumerate(order):
                cmd = [programs[name], *options, "--process-threads", str(workers)]
                ms, peak = timed(cmd, home, env=dict(env, RAYON_NUM_THREADS=str(workers)), creationflags=FLAGS)
                # Changing even a save timestamp indicates a cache rewrite.
                assert cache(home, regions, include_saved=True) == reference, (turn, workers, name)
                writer.writerow([turn, position, name, workers, round(ms, 3), peak, len(reference)])
                if turn:
                    samples.setdefault((workers, name), []).append(ms)
        print("Verified round", turn, flush=True)
    assert snapshot(world) == before and digest(selection) == selection_hash
    for (workers, name), times in samples.items():
        label = "worker" if workers == 1 else "workers"
        print(f"{workers} {label} {name} {median(times):.2f} ms")


def compare(root, args, writer):
    commands = {"previous": [args.previous.resolve(strict=True)], "rust": [args.cli.resolve(strict=True)]}
    if args.jar:
        commands["java"] = [java_runtime(), "-Djava.awt.headless=true", "-Xmx2g", "-XX:ActiveProcessorCount=4",
                            "--module-path", args.javafx, "--add-modules", "javafx.controls,javafx.swing"]
    world, selection, regions = generate(root, commands["previous"][0], args.side, args.mixed, caves=args.caves)
    before, csv_digest = snapshot(world), digest(selection)
    print(f"{len(regions)} regions with {sum(regions.values()):,} chunks")
    orders = [tuple(commands), *list(permutations(commands)) * args.cycles]
    states = ["empty"] if args.jar else ["empty", "populated"]
    expected = {}
    samples = {}
    for turn, order in enumerate(orders):
        for position, name in enumerate(order):
            with TemporaryDirectory(dir=root) as folder:
                home = Path(folder)
                command = list(commands[name])
                if name == "java":
                    command.extend([f"-Duser.home={home}", f"-DlogDir={home}", "-jar", args.jar.resolve()])
                for state in states:
                    png = home / f"{state}.png"
                    cmd = [*command, "-m", "image", "-w", world, "-s", selection, "-o", png,
                           "--process-threads", "4", "--write-threads", "1"]
                    if args.caves:
                        cmd.extend(["--render-height", "80", "--render-caves"])
                    ms, peak = timed(cmd, home, env=environment(home), creationflags=FLAGS)
                    with Image.open(png) as image:
                        image.verify()
                    with Image.open(png) as image:
                        assert image.size == (512 * args.side,) * 2
                        rgba = image.convert("RGBA")
                        assert rgba.getchannel("A").histogram()[255] == sum(regions.values()) * 256
                        pixels = sha256(rgba.tobytes()).hexdigest()
                    assert expected.setdefault("pixels", pixels) == pixels, (turn, name, state)
                    if name != "java":
                        encoded, tiles = digest(png), cache(home, regions)
                        # Always require repeatable bytes in each build, including warm reads.
                        key = ("png", name) if args.compare_encoders else "png"
                        assert expected.setdefault(key, encoded) == encoded, (turn, name, state)
                        assert expected.setdefault("tiles", tiles) == tiles
                    assert snapshot(world) == before and digest(selection) == csv_digest
                    writer.writerow([turn, position, name, state, round(ms, 3), peak, pixels, png.stat().st_size])
                    if turn:
                        samples.setdefault((name, state), []).append(ms)
        print("Verified round", turn, flush=True)
    for key, times in samples.items():
        print(*key, f"{median(times):.2f} ms")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("previous", type=Path)
    parser.add_argument("csv", type=Path)
    parser.add_argument("--side", type=int, choices=(4, 8, 16), default=8)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--cache-only", action="store_true", help="Time populated Rust cache reads with 1 and 4 workers")
    mode.add_argument("--caves", action="store_true", help="Export generated cave floors beneath uneven ceilings")
    parser.add_argument("--compare-encoders", action="store_true",
                        help="Compare PNG sizes while requiring identical RGBA and stable bytes per Rust build")
    parser.add_argument("--cycles", type=int, default=1, help="Repetitions of all launch orders after warmup")
    parser.add_argument("--mixed", action="store_true", help="Leave three in four regions nearly empty")
    parser.add_argument("--jar", type=Path)
    parser.add_argument("--javafx", help="Absolute JavaFX module path")
    args = parser.parse_args()
    if not __debug__ or args.cycles < 1:
        parser.error("Enable assertions and request at least one cycle")
    if args.cache_only and args.compare_encoders:
        parser.error("Cache-only runs do not encode PNGs")
    if args.cache_only and (args.jar or args.javafx):
        parser.error("Cache reads compare the two Rust executables only")
    if args.side == 16 and not args.cache_only:
        parser.error("Use --cache-only for a 16 by 16 region test")
    if bool(args.jar) != bool(args.javafx) or (args.jar and digest(args.jar).hex() != JAVA_SHA256):
        parser.error("Supply both the original 2.9 JAR and the JavaFX module path, or neither")
    with TemporaryDirectory(prefix="png-exports-") as folder, args.csv.open("x", encoding="utf8", newline="") as stream:
        writer = csv.writer(stream)
        if args.cache_only:
            writer.writerow(["round", "position", "program", "workers", "ms", "peak_MiB", "regions"])
            compare_reads(Path(folder), args, writer)
            return
        writer.writerow(["round", "position", "program", "state", "ms", "peak_MiB", "rgba_sha256", "png_bytes"])
        compare(Path(folder), args, writer)


if __name__ == "__main__":
    main()
