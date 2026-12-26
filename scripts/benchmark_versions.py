"""Time two searches in separate processes sharing one fresh profile.

Generate temporary terrain, then mark one quarter of its chunks with an
older DataVersion. Check both results against the layout before reporting.
"""
import argparse
import csv
from hashlib import sha256
from itertools import permutations
import os
from pathlib import Path
from statistics import median
import subprocess
from tempfile import TemporaryDirectory

from benchmark_import import java_runtime
from benchmark_misplaced import snapshot
from benchmark_totals import measure, ticks
from validate_anvil import parse, records
from validate_layer_filters import coordinates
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


def benchmark(args, root, writer):
    world, queries = fixture(args.cli, root, args.side)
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
    args = parser.parse_args()
    for key in ("cli", "previous", "jar"):
        setattr(args, key, getattr(args, key).resolve(strict=True))
    if sha256(args.jar.read_bytes()).hexdigest() != JAVA_SHA256:
        parser.error("Expected the original MCA Selector 2.9 release JAR")
    with TemporaryDirectory(prefix="MCA versions ") as tmp, args.csv.open("x", encoding="utf8", newline="") as out:
        writer = csv.writer(out)
        writer.writerow(["run", "order", "program", "activity_ms", "version_ms", "total_ms",
                         "activity_peak_mib", "version_peak_mib"])
        benchmark(args, Path(tmp), writer)


if __name__ == "__main__":
    main()
