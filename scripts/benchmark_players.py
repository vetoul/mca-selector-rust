"""Compare combined location and bed filters over disposable 1.12.2 player records."""
import argparse
import csv
from itertools import permutations
import os
from pathlib import Path
from random import Random
from statistics import median
from tempfile import TemporaryDirectory
from uuid import UUID

import nbtlib as nbt

from benchmark_biome_filters import generate
from benchmark_import import digest, java_runtime
from benchmark_layer_edits import timed
from validate_filters import fingerprint
from validate_layer_filters import coordinates
from verify_optional import JAVA_SHA256


def populate(world, count):
    generate(world, 1343, 2)
    folder = world / "playerdata"
    folder.mkdir()
    inventory = nbt.List[nbt.Compound]([
        nbt.Compound(Slot=nbt.Byte(i), Count=nbt.Byte(32), id=nbt.String("minecraft:stone"),
                     Damage=nbt.Short(i % 7)) for i in range(36)
    ])
    expected = set()
    rng = Random(350)
    for i in range(count):
        x, z = rng.randrange(-32, 32), rng.randrange(64)
        u, v = rng.randrange(-32, 32), rng.randrange(64)
        here, bed = i % 4 != 1, i % 3 != 0
        if here:
            expected.add((x, z))
        if bed:
            expected.add((u, v))
        record = nbt.File({
            "DataVersion": nbt.Int(1343), "Inventory": inventory,
            "Dimension": nbt.Int(0 if here else -1),
            "Pos": nbt.List[nbt.Double]([x * 16 + 8.5, 64., z * 16 + 7.5]),
            "SpawnDimension": nbt.Int(0 if bed else -1),
            "SpawnX": nbt.Int(u * 16 + 4), "SpawnY": nbt.Int(64), "SpawnZ": nbt.Int(v * 16 + 4),
        })
        record.save(folder / f"{UUID(int=i + 1)}.dat", gzipped=True)
    source = folder.as_posix() + os.pathsep + "0"
    return f'PlayerLocation contains "{source}" OR PlayerSpawn contains "{source}"', expected


def compare(root, programs, args, writer):
    world = root / "world"
    query, expected = populate(world, args.players)
    before = fingerprint(world)
    orders = list(permutations(programs))
    times = {name: [] for name in programs}
    for turn, order in enumerate([tuple(programs)] + orders * (6 // len(orders))):
        for position, name in enumerate(order):
            output = root / f"{name}-{turn}.csv"
            ms, peak = timed([*programs[name], "-m", "select", "-w", world, "-q", query,
                              "--process-threads", str(args.threads), "--write-threads", "1",
                              "-o", output], root)
            actual = coordinates(output)
            assert actual == expected, (name, turn, len(actual), len(expected), sorted(actual ^ expected)[:8])
            if turn:
                writer.writerow([turn, position, name, args.threads, args.players, len(actual), ms, peak])
                times[name].append(ms)
    assert fingerprint(world) == before
    print(f"{len(expected)} chunks and {len(before)} source hashes verified")
    for name, samples in times.items():
        print(f"{name} median {median(samples):.2f} ms")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("previous", type=Path)
    parser.add_argument("csv", type=Path)
    parser.add_argument("--jar", type=Path)
    parser.add_argument("--javafx")
    parser.add_argument("--players", type=int, default=2048)
    parser.add_argument("--threads", type=int, default=1)
    args = parser.parse_args()
    if not __debug__ or not 1 <= args.players <= 65536 or not 1 <= args.threads <= 128:
        parser.error("Enable assertions and choose 1–65536 players and 1–128 threads")
    programs = {"previous": [args.previous.resolve(strict=True)], "rust": [args.cli.resolve(strict=True)]}
    if args.jar:
        if digest(args.jar).hex() != JAVA_SHA256:
            parser.error("Expected MCA Selector 2.9")
        java = [java_runtime(), "-Djava.awt.headless=true", "-XX:ActiveProcessorCount=4", "-Xmx1g"]
        if args.javafx:
            java.extend(["--module-path", args.javafx, "--add-modules", "javafx.controls,javafx.swing"])
        programs["java"] = [*java, "-jar", args.jar.resolve()]
    with TemporaryDirectory(prefix="mca-players-") as temp, args.csv.open("x", newline="") as out:
        writer = csv.writer(out)
        writer.writerow(["round", "position", "program", "threads", "players", "chunks", "ms", "peak_mib"])
        compare(Path(temp), programs, args, writer)


if __name__ == "__main__":
    main()
