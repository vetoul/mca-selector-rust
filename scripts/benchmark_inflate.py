"""Time the Java 2.9 desktop activity sum and two Rust builds on equivalent regions.

Generate one region file per position, with populated light arrays in the
sections. Only the number of stored sections and the entropy of the light
arrays change between the three sets. No existing save is opened.
"""
import argparse
import csv
import io
from itertools import permutations
import os
from pathlib import Path
import random
from statistics import median
import struct
import subprocess
from tempfile import TemporaryDirectory
import zlib

import nbtlib as nbt

from benchmark_import import digest, java_runtime
from benchmark_totals import measure, ticks

SECTOR = 4096
SLOTS = 1024


def light_sections(count, noise):
    rng = random.Random(601)
    # NBT byte arrays store signed values, including -1 for full brightness.
    sky = [b - 128 for b in rng.randbytes(noise)] + [-1] * (2048 - noise)
    return nbt.List([
        nbt.Compound(
            Y=nbt.Byte(i),
            SkyLight=nbt.ByteArray(sky if i == 0 else [0] * 2048),
            BlockLight=nbt.ByteArray([0] * 2048),
        )
        for i in range(count)
    ])


def template(count, noise):
    # Serialize each shape once. The markers locate fixed-width fields
    # without relying on the library's tag order.
    tag = nbt.File(dict(DataVersion=nbt.Int(3465), xPos=nbt.Int(0x11223344),
                        zPos=nbt.Int(0x55667708), Status=nbt.String("minecraft:full"),
                        InhabitedTime=nbt.Long(0x1122556633447788),
                        sections=light_sections(count, noise)))
    stream = io.BytesIO()
    tag.write(stream)
    body = bytearray(stream.getvalue())
    offsets = []
    for name, fmt in (("xPos", ">i"), ("zPos", ">i"), ("InhabitedTime", ">q")):
        marker = struct.pack(fmt, tag[name])
        assert body.count(marker) == 1
        offsets.append(body.index(marker))
    assert len(body) > 4096
    assert (len(body) < 8192) == (count == 1)
    return body, offsets


def populate(world, side, shapes):
    files = {}
    total = 0
    counts = [0, 0, 0]
    folder = world / "region"
    folder.mkdir(parents=True)
    header = b"".join(struct.pack(">I", ((i + 2) << 8) | 1) for i in range(SLOTS)) + bytes(SECTOR)
    for rx in range(-side // 2, side // 2):
        for rz in range(-side // 2, side // 2):
            path = folder / f"r.{rx}.{rz}.mca"
            with path.open("xb") as region:
                region.write(header)
                for i in range(SLOTS):
                    x, z = rx * 32 + i % 32, rz * 32 + i // 32
                    value = ticks(x, z)
                    total += value
                    body, (a, b, c) = shapes[i % len(shapes)]
                    struct.pack_into(">i", body, a, x)
                    struct.pack_into(">i", body, b, z)
                    struct.pack_into(">q", body, c, value)
                    encoded = zlib.compress(body, level=1)
                    counts[0 if len(encoded) <= 512 else 1 if len(encoded) <= 1024 else 2] += 1
                    pad = SECTOR - len(encoded) - 5
                    assert pad >= 0
                    region.write(struct.pack(">IB", len(encoded) + 1, 2) + encoded + bytes(pad))
            files[path] = digest(path)
    print(world.name, "sum", total, "compressed size groups", counts, flush=True)
    return total, files


def compare(args, root, writer):
    apps = {"rust": args.cli, "previous": args.previous}
    if args.jar:
        helper = Path(__file__).resolve().with_name("SumBenchmark.java")
        subprocess.run(["javac", "-proc:none", "-cp", args.jar, "-d", root, helper], check=True)
        java = [java_runtime(), "-Xmx512m", "-Djava.awt.headless=true"]
        apps["java"] = None
    regions = range(-args.side // 2, args.side // 2)
    mask = root / "all.csv"
    mask.write_text("".join(f"{x};{z}\n" for x in regions for z in regions), encoding="ascii")
    mid = template(1, 48)
    medium = template(1, 612)
    large = template(12, 1200)
    for label, shapes in [("light", [mid]), ("mixed", [mid, medium, mid, large]), ("tall", [large])]:
        world = root / label
        expected, files = populate(world, args.side, shapes)
        times = {name: [] for name in apps}
        orders = list(permutations(apps)) * args.cycles
        for turn, order in enumerate([tuple(apps), *orders]):
            for name in order:
                profile = root / f"{label}-{turn}-{name}"
                profile.mkdir()
                env = dict(os.environ, LOCALAPPDATA=str(profile), APPDATA=str(profile), RAYON_NUM_THREADS="1")
                if name == "java":
                    cmd = [*java, f"-Duser.home={profile}", f"-DlogDir={profile}",
                           "-cp", os.pathsep.join(map(str, (root, args.jar))), "SumBenchmark", world, mask]
                else:
                    cmd = [apps[name], "-m", "sum", "-w", world, "-s", mask,
                           "--overlay-type", "InhabitedTime", "--process-threads", "1", "--write-threads", "1"]
                data, elapsed, peak = measure(cmd, profile, env)
                measured = int(data.splitlines()[-1])
                assert measured == expected, (label, name, measured, expected)
                writer.writerow([label, turn, name, elapsed, peak, measured])
                if turn:
                    times[name].append(elapsed)
        assert {p: digest(p) for p in world.rglob("*") if p.is_file()} == files
        for name, samples in times.items():
            print(label, name, f"{median(samples):.2f} ms", flush=True)
    print("All activity sums and source hashes verified")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("previous", type=Path)
    parser.add_argument("csv", type=Path)
    parser.add_argument("--jar", type=Path, help="trusted original MCA Selector 2.9 JAR")
    parser.add_argument("--side", type=int, default=6, choices=range(2, 17, 2))
    parser.add_argument("--cycles", type=int, default=1)
    args = parser.parse_args()
    if args.cycles < 1:
        parser.error("cycles must be positive")
    for key in ("cli", "previous", "jar"):
        if path := getattr(args, key):
            setattr(args, key, path.resolve(strict=True))
    with TemporaryDirectory() as folder, args.csv.open("x", newline="") as out:
        writer = csv.writer(out)
        writer.writerow(["shape", "round", "program", "ms", "peak_mib", "total"])
        compare(args, Path(folder), writer)
