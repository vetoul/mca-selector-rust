"""Measure an activity total, stored-coordinate search and selected total.

Use a trusted 2.9 JAR and a JDK. Java's CLI has no sum mode, so the two
totals call its desktop SelectionSummer via the precompiled SumBenchmark.
All three operations use separate processes and share a private profile.
"""
import argparse
import csv
from itertools import permutations
import os
from pathlib import Path
from statistics import median
import subprocess
from tempfile import TemporaryDirectory
from time import perf_counter

from benchmark_import import digest, java_runtime, peak_mib
from validate_layer_filters import coordinates
from verify_optional import generated


def measure(command, profile, env):
    start = perf_counter()
    with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          cwd=profile, env=env) as proc:
        try:
            output, errors = proc.communicate(timeout=210)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.communicate()
            raise
        elapsed = (perf_counter() - start) * 1000
        if proc.returncode:
            raise RuntimeError((command, output[-500:], errors[-1000:]))
        return output, elapsed, peak_mib(proc)


def ticks(x, z):
    # Independent of the values read by either program. See fixture.rs.
    return (193 * x + 317 * z) % 12000


def benchmark(args, root, writer):
    world = root / "generated"
    subprocess.run([args.cli, "-m", "fixture", "--side", str(args.side), "--terrain", "-o", world],
                   capture_output=True, check=True, timeout=180)
    before = generated(world, args.side, terrain=True)
    hashes = {p: digest(p) for p in before}
    whole = root / "whole.csv"
    regions = range(-args.side // 2, args.side // 2)
    whole.write_text("".join(f"{x};{z}\n" for x in regions for z in regions), encoding="ascii")
    axis = range(-args.side * 16, args.side * 16)
    total = sum(ticks(x, z) for x in axis for z in axis)
    expected = {(x, z) for x in axis for z in axis if -32 <= x < 68 and -32 <= z < 68}
    partial = sum(ticks(x, z) for x, z in expected)
    print(f"{len(axis)**2:,} chunks, sum {total}, {len(expected):,} selected, sum {partial}")
    subprocess.run(["javac", "-proc:none", "-cp", args.jar, "-d", root,
                    Path(__file__).resolve().with_name("SumBenchmark.java")], check=True)
    java = [java_runtime(), "-Xmx512m"]
    apps = {"rust": args.cli, "java": None}
    if args.previous:
        apps["previous"] = args.previous
    options = ["-w", world, "--process-threads", "1", "--write-threads", "1"]
    query = "xPos >= -32 AND xPos < 68 AND zPos >= -32 AND zPos < 68"
    samples = {name: [] for name in apps}
    orders = list(permutations(apps)) * args.cycles
    for turn, order in enumerate([tuple(apps), *orders]):
        for name in order:
            profile = root / f"{turn}-{name}"
            profile.mkdir()
            env = dict(os.environ, LOCALAPPDATA=str(profile), APPDATA=str(profile))
            if apps[name] is None:
                worker = [*java, f"-Duser.home={profile}", f"-DlogDir={profile}"]
                select = [*worker, "-jar", args.jar]
                run_sum = [*worker, "-cp", os.pathsep.join(map(str, (root, args.jar))),
                           "SumBenchmark", world]
            else:
                select = [apps[name]]
                run_sum = [*select, *options, "-m", "sum", "--overlay-type", "InhabitedTime", "-s"]
            hits = profile / "found.csv"
            first, a, ma = measure([*run_sum, whole], profile, env)
            assert int(first) == total, (name, first)
            _, b, mb = measure([*select, *options, "-m", "select", "-q", query, "-o", hits], profile, env)
            # The coordinate set catches wrong hits. Count expanded rows
            # separately so duplicates cannot disappear in a set.
            assert coordinates(hits) == expected, name
            rows = hits.read_text(encoding="utf-8").splitlines()
            assert sum(1024 if row.count(";") == 1 else 1 for row in rows) == len(expected), name
            last, c, mc = measure([*run_sum, hits], profile, env)
            assert int(last) == partial, (name, last)
            row = (a, b, c, a + b + c)
            writer.writerow([turn, name, *row, ma, mb, mc])
            if turn:
                samples[name].append(row)
            print(turn, name, *(round(n, 1) for n in row), flush=True)
    assert generated(world, args.side, terrain=True) == before
    assert all(digest(p) == first for p, first in hashes.items())
    for name, rows in samples.items():
        print(name, "median ms", *(round(median(col), 2) for col in zip(*rows)))
    print(f"Verified {(1 + len(orders)) * len(apps)} selections, both totals and unchanged terrain")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("csv", type=Path)
    parser.add_argument("--previous", type=Path)
    parser.add_argument("--side", type=int, choices=range(4, 17, 2), default=8)
    parser.add_argument("--cycles", type=int, default=1)
    args = parser.parse_args()
    if args.cycles < 1:
        parser.error("At least one cycle is required")
    for key in ("cli", "jar", "previous"):
        if path := getattr(args, key):
            setattr(args, key, path.resolve(strict=True))
    with TemporaryDirectory(prefix="MCA sums ") as tmp, args.csv.open("x", newline="") as output:
        writer = csv.writer(output)
        writer.writerow(["run", "program", "sum_ms", "search_ms", "selected_sum_ms", "total_ms",
                         "sum_mib", "search_mib", "selected_sum_mib"])
        benchmark(args, Path(tmp), writer)


if __name__ == "__main__":
    main()
