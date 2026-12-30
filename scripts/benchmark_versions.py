"""Time two searches in separate processes sharing one fresh profile.

Generate temporary terrain, then mark one quarter of its chunks with an
older DataVersion. With --legacy-region the other chunks have no version.
With --legacy-palette, compare an exact 48-state numeric palette filter
and single-name membership on generated 1.12 sections.
Check both results against the layout before reporting.
"""
import argparse
import csv
from hashlib import sha256
import io
from itertools import permutations
import os
from pathlib import Path
from statistics import median
import struct
import subprocess
from tempfile import TemporaryDirectory

from benchmark_import import java_runtime
from benchmark_misplaced import snapshot
from benchmark_totals import measure, ticks
from validate_anvil import parse, records
from validate_layer_filters import coordinates
from validate_versions import fixture as single_chunk
from verify_optional import JAVA_SHA256


def fixture(cli, root, side):
    source = root / "generated"
    world = root / "mixed"
    subprocess.run([cli, "-m", "fixture", "--side", str(side), "--terrain", "-o", source],
                   check=True, timeout=300)
    axis = range(-16 * side, 16 * side)
    active = {(x, z) for x in axis for z in axis if ticks(x, z) < 1200}
    older = {(x, z) for x in axis for z in axis if (x + 3 * z) % 4 == 0}
    scope = root / "scope.csv"
    scope.write_text("".join(f"{x // 32};{z // 32};{x};{z}\n" for x, z in sorted(older)), encoding="ascii")
    subprocess.run([cli, "-m", "change", "-w", source, "-o", world, "-s", scope,
                    "--fields", "DataVersion=3463"], check=True, timeout=300)
    # A flipped version tag makes a synthetic comparison, not a world downgrade.
    files = sorted((world / "region").glob("*.mca"))
    assert len(files) == side ** 2
    for path in files:
        rx, rz = map(int, path.stem.split(".")[1:])
        assert -side // 2 <= rx < side // 2 and -side // 2 <= rz < side // 2
        for i, (slot, _, raw) in zip(range(1024), records(path), strict=True):
            x, z = rx * 32 + i % 32, rz * 32 + i // 32
            data = parse(raw)
            assert slot == i and (data["xPos"], data["zPos"]) == (x, z)
            assert data["DataVersion"] == (3463 if (x, z) in older else 3465)
            assert data["InhabitedTime"] == ticks(x, z)
    return world, [("InhabitedTime < 1200", active), ("DataVersion < 3465", older)]


def legacy_fixture(source, root, side):
    """Repeat PrismarineJS 1.8.9 terrain for read tests only. This is not a playable save."""
    import nbtlib as nbt

    if sha256(source.read_bytes()).hexdigest() != "89e240819a754a59f07487e0ea8f0f372ba5bb3c4a1cda4a6ba72fd9d1dc06c5":
        raise ValueError("Expected the pinned PrismarineJS 1.8.9 r.-1.0.mca")
    chunks = [(i, parse(raw)) for i, _, raw in records(source)]
    assert len(chunks) == 300
    for _, chunk in chunks:
        assert "DataVersion" not in chunk and "DataVersion" not in chunk["Level"]
    world = root / "legacy"
    region = world / "region"
    region.mkdir(parents=True)
    active, tagged = set(), set()
    for rx in range(-side // 2, side // 2):
        for rz in range(-side // 2, side // 2):
            data = bytearray(8192)
            for ordinal, (i, chunk) in enumerate(chunks):
                x, z = 32 * rx + i % 32, 32 * rz + i // 32
                chunk["Level"].update(xPos=nbt.Int(x), zPos=nbt.Int(z))
                if ordinal % 4 == 0:
                    chunk["DataVersion"] = nbt.Int(1343)
                    tagged.add((x, z))
                # Empty slots compare as zero activity on sparse CSV scans.
                if chunk["Level"]["InhabitedTime"] > 0:
                    active.add((x, z))
                buf = io.BytesIO()
                chunk.write(buf)
                record = single_chunk(buf.getvalue(), i % 32, i // 32)[8192:]
                sectors = len(record) // 4096
                assert 0 < sectors <= 255
                struct.pack_into(">I", data, 4 * i, (len(data) // 4096 << 8) | sectors)
                data.extend(record)
            path = region / f"r.{rx}.{rz}.mca"
            path.write_bytes(data)
            for i, _, raw in records(path):
                chunk = parse(raw)
                point = rx * 32 + i % 32, rz * 32 + i // 32
                assert (chunk["Level"]["xPos"], chunk["Level"]["zPos"]) == point
                assert chunk.get("DataVersion") == (1343 if point in tagged else None)
    assert len(active) == 189 * side ** 2 and len(tagged) == 75 * side ** 2
    return world, [("InhabitedTime > 0", active), ("DataVersion != 0", tagged)]


def palette_fixture(root, side):
    """A 1.12 section with 48 states sharing three IDs, plus extra and missing controls."""
    import nbtlib as nbt
    import numpy as np

    colors = "white orange magenta light_blue yellow lime pink gray light_gray cyan purple blue brown green red black"
    materials = ("wool", "stained_glass", "concrete")
    names = ",".join(f"{color}_{kind}" for kind in materials for color in colors.split())
    world = root / "colors"
    region = world / "region"
    region.mkdir(parents=True)
    exact, contains = set(), set()
    # Each row has all sixteen colors. Some chunks have one extra state,
    # some lack black concrete and some have both differences.
    ids = bytes([35] * 16 + [95] * 16 + [251] * 16) * 85 + bytes([35] * 16)
    meta = bytes(lo | (lo + 1) << 4 for lo in range(0, 16, 2)) * 256
    for rx in range(-side // 2, side // 2):
        for rz in range(-side // 2, side // 2):
            data = bytearray(8192)
            for i in range(1024):
                x, z = 32 * rx + i % 32, 32 * rz + i // 32
                blocks = bytearray(ids)
                if x % 2:
                    blocks[0] = 1
                if z % 2:
                    blocks[47::48] = bytes([35] * 85)
                else:
                    contains.add((x, z))
                    if x % 2 == 0:
                        exact.add((x, z))
                section = nbt.Compound(Y=nbt.Byte(3),
                                       Blocks=nbt.ByteArray(np.frombuffer(blocks, dtype=np.int8)),
                                       Data=nbt.ByteArray(np.frombuffer(meta, dtype=np.int8)))
                level = nbt.Compound(xPos=nbt.Int(x), zPos=nbt.Int(z),
                                     Sections=nbt.List[nbt.Compound]([section]))
                chunk = nbt.File({"DataVersion": nbt.Int(1343), "Level": level})
                buf = io.BytesIO()
                chunk.write(buf)
                record = single_chunk(buf.getvalue(), i % 32, i // 32)[8192:]
                assert len(record) == 4096
                struct.pack_into(">I", data, 4 * i, ((i + 2) << 8) | 1)
                data.extend(record)
            (region / f"r.{rx}.{rz}.mca").write_bytes(data)
    return world, [(f'Palette = "{names}"', exact), ('Palette contains "black_concrete"', contains)]


def benchmark(args, root, writer):
    if args.legacy_palette:
        world, queries = palette_fixture(root, args.side)
    elif args.legacy_region:
        world, queries = legacy_fixture(args.legacy_region, root, args.side)
    else:
        world, queries = fixture(args.cli, root, args.side)
    for expr, expected in queries:
        print(expr, len(expected), "expected matches")
    before = snapshot(world)
    apps = {"current": [args.cli], "previous": [args.previous],
            "java": [java_runtime(), "-Xmx2g", "-jar", args.jar]}
    results = {name: [] for name in apps}
    orders = [tuple(apps), *permutations(apps)]
    for turn, order in enumerate(orders):
        for position, name in enumerate(order):
            profile = root / f"{turn}-{name}"
            profile.mkdir()
            env = dict(os.environ, APPDATA=str(profile), LOCALAPPDATA=str(profile))
            command = apps[name]
            if name == "java":
                command = [command[0], f"-Duser.home={profile}", f"-DlogDir={profile}", *command[1:]]
            elapsed, peaks = [], []
            for index, (query, expected) in enumerate(queries):
                out = profile / f"{index}.csv"
                _, ms, peak = measure([*command, "-m", "select", "-w", world, "-q", query,
                                       "--process-threads", "1", "--write-threads", "1", "-o", out],
                                      profile, env)
                assert coordinates(out) == expected, (turn, name, query)
                with out.open(encoding="utf-8-sig") as rows:
                    assert sum(1024 if row.count(";") == 1 else 1 for row in rows) == len(expected)
                elapsed.append(ms)
                peaks.append(peak)
            writer.writerow([turn, position, name, *elapsed, sum(elapsed), *peaks])
            print(turn, name, *(round(t, 2) for t in elapsed), flush=True)
            if turn:
                results[name].append((*elapsed, sum(elapsed)))
    assert snapshot(world) == before
    for name, runs in results.items():
        print(name, "median ms", *(round(median(values), 2) for values in zip(*runs)))
    print("Verified", len(orders) * len(apps) * len(queries), "selections and unchanged input files")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("previous", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("csv", type=Path)
    parser.add_argument("--side", type=int, choices=(2, 4, 8, 16), default=8)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--legacy-region", type=Path, help="PrismarineJS test/fixtures/1.8.9/r.-1.0.mca")
    mode.add_argument("--legacy-palette", action="store_true", help="1.12 numeric block palette filters")
    args = parser.parse_args()
    for key in ("cli", "previous", "jar"):
        setattr(args, key, getattr(args, key).resolve(strict=True))
    if sha256(args.jar.read_bytes()).hexdigest() != JAVA_SHA256:
        parser.error("Expected the original MCA Selector 2.9 release JAR")
    with TemporaryDirectory(prefix="MCA versions ") as tmp, args.csv.open("x", encoding="utf8", newline="") as out:
        writer = csv.writer(out)
        a, b = ("exact", "contains") if args.legacy_palette else ("activity", "version")
        writer.writerow(["run", "order", "program", f"{a}_ms", f"{b}_ms", "total_ms",
                         f"{a}_peak_mib", f"{b}_peak_mib"])
        benchmark(args, Path(tmp), writer)


if __name__ == "__main__":
    main()
