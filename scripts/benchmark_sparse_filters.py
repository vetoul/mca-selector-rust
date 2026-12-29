"""Compare the same inline filter on a disposable sparse dimension.

Run with a trusted 2.9 jar, the Rust CLI, a JDK and the fixture dependencies.
All measurements include process startup, locating the files and writing CSV.
"""

import argparse
import io
import os
from pathlib import Path
from statistics import median
from tempfile import TemporaryDirectory

import nbtlib as nbt

from benchmark_import import digest, java_runtime
from benchmark_totals import measure
from validate_versions import fixture


def populate(world, side):
    expected = set()
    for layer in ("region", "poi"):
        (world / layer).mkdir(parents=True)
    for i in range(side * side):
        x, z = i % side - side // 2, i // side - side // 2
        terrain = dict(xPos=nbt.Int(x * 32), zPos=nbt.Int(z * 32), Status=nbt.String("minecraft:full"))
        for layer, slot, tags in [("region", 0, terrain), ("poi", 1, dict(Sections=nbt.Compound()))]:
            record = io.BytesIO()
            nbt.File(dict(DataVersion=nbt.Int(3465), **tags)).write(record)
            file = world / layer / f"r.{x}.{z}.mca"
            file.write_bytes(fixture(record.getvalue(), slot, 0))
        expected.add(f"{x};{z};{x * 32 + 1};{z * 32}")
    return expected


def working_set(peak):
    return "peak unavailable" if peak is None else f"{peak:.2f} MiB"


def benchmark(root, args):
    world = root / "input"
    expected = populate(world, args.side)

    def snapshot():
        return {p.relative_to(world): digest(p) for p in world.rglob("*") if p.is_file()}

    original = snapshot()
    java = [java_runtime(), "-Xmx512m", "-Djava.awt.headless=true", f"-Duser.home={root}",
            f"-DlogDir={root}", "-jar", args.jar.resolve(strict=True)]
    apps = [("Java", java), ("Rust", [args.exe.resolve(strict=True)])]
    if args.previous:
        apps.append(("Previous", [args.previous.resolve(strict=True)]))
    common = ["-m", "select", "-w", world, "-q", 'Custom = "return region == null && poi != null"',
              "--process-threads", "1", "--write-threads", "1"]
    env = dict(os.environ, APPDATA=str(root), LOCALAPPDATA=str(root), RAYON_NUM_THREADS="1")
    samples = {name: [] for name, _ in apps}
    print(f"Regions {len(expected)} slots {1024 * len(expected)} files {len(original)}")
    for cycle in range(args.rounds + 1):
        start = cycle % len(apps)
        for name, command in apps[start:] + apps[:start]:
            csv = root / f"{name}-{cycle}.csv"
            _, elapsed, peak = measure([*command, *common, "-o", csv], root, env)
            rows = csv.read_text(encoding="utf8").splitlines()
            assert len(rows) == len(expected) and set(rows) == expected, (name, cycle, len(rows))
            print(f"Run {cycle} {name} {elapsed:.2f} ms {working_set(peak)} matches {len(rows)}", flush=True)
            if cycle:
                samples[name].append((elapsed, peak))
    assert snapshot() == original, "Unexpected source changes"
    for name, runs in samples.items():
        times, peaks = zip(*runs)
        peak = None if None in peaks else median(peaks)
        print(f"Median {name} {median(times):.2f} ms {working_set(peak)}")
    print("All CSV coordinates verified and source files unchanged")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("--previous", type=Path)
    parser.add_argument("--side", type=int, default=32, help="regions on each side")
    parser.add_argument("--rounds", type=int, default=3, help="measured rounds after one warmup")
    args = parser.parse_args()
    if args.side <= 0 or args.rounds <= 0:
        parser.error("side and rounds must be positive")
    with TemporaryDirectory() as folder:
        benchmark(Path(folder), args)
