"""Time a scoped search over 2,097,152 CSV rows on the generated --side 64 fixture.

Use Python 3.10+, nbtlib, NumPy, two Windows Rust builds and a trusted 2.9
JAR. All three programs only select chunks. CSVs live in a temporary folder.
"""
import argparse
import csv
from hashlib import sha256
from itertools import permutations
from pathlib import Path
from statistics import median
from tempfile import TemporaryDirectory

from benchmark_import import java_runtime
from benchmark_layer_edits import timed
from verify_optional import JAVA_SHA256, generated


def write_scope(path, interleaved):
    # Half the positions in every region. Never collapse a mask to a full region.
    axis = range(-32, 32)
    with path.open("w", encoding="ascii", newline="\r\n") as scope:
        def stripe(rx, rz, j):
            z = 32 * rz + j
            for x in range(32 * rx + (z & 1), 32 * rx + 32, 2):
                scope.write(f"{rx};{rz};{x};{z}\n")

        if interleaved:
            for j in range(32):
                for rx in axis:
                    for rz in axis:
                        stripe(rx, rz, j)
        else:
            for rx in axis:
                for rz in axis:
                    for j in range(32):
                        stripe(rx, rz, j)


def compare(args, root, writer):
    world = args.world.resolve(strict=True)
    before = generated(world, 64)
    selection = root / "scope.csv"
    write_scope(selection, args.interleaved)
    source = sha256(selection.read_bytes()).digest()
    # Java's circle includes points within radius + 0.3. Integer tenths
    # make the boundary independent of the implementation under test.
    expected = {f"{x // 32};{z // 32};{x};{z}"
                for x in range(40 - 127, 40 + 128)
                for z in range(16 - 127, 16 + 128)
                if (x + z) % 2 == 0 and ((x - 40)**2 + (z - 16)**2) * 100 <= 1273**2}
    programs = {
        "previous": [args.previous.resolve(strict=True)],
        "current": [args.cli.resolve(strict=True)],
        "java": [java_runtime(), "-Xmx512m", "-jar", args.jar.resolve(strict=True)],
    }
    common = ["-m", "select", "-w", world, "-s", selection, "-q", 'Circle contains "40;16;127"',
              "--process-threads", "1", "--write-threads", "1"]
    samples = {name: [] for name in programs}
    for turn, order in enumerate([tuple(programs), *permutations(programs)]):
        for position, name in enumerate(order):
            output = root / f"{turn}-{name}.csv"
            ms, peak = timed([*programs[name], *common, "-o", output], root)
            rows = output.read_text(encoding="ascii").splitlines()
            if len(rows) != len(expected) or set(rows) != expected:
                raise ValueError(f"{name} run {turn} returned {len(rows)} rows, "
                                 f"{len(set(rows) ^ expected)} different from expected")
            if sha256(selection.read_bytes()).digest() != source:
                raise ValueError(f"{name} changed the input CSV")
            writer.writerow([turn, position, name, round(ms, 3), peak, len(rows)])
            if turn:
                samples[name].append((ms, peak))
            print(f"{turn} {name} {ms:.2f} ms, {len(rows)} rows", flush=True)
    if before != generated(world, 64):
        raise ValueError("Generated input files changed during the benchmark")
    for name, measurements in samples.items():
        times, peaks = zip(*measurements)
        memory = f", {median(peaks):.2f} MiB" if peaks[0] is not None else ""
        print(f"{name} median {median(times):.2f} ms{memory}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("world", type=Path)
    parser.add_argument("previous", type=Path)
    parser.add_argument("cli", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("csv", type=Path, help="New file. Run zero is the warmup.")
    parser.add_argument("--interleaved", action="store_true", help="Revisit each region 32 times")
    args = parser.parse_args()
    if sha256(args.jar.read_bytes()).hexdigest() != JAVA_SHA256:
        parser.error("Expected the original 2.9 JAR")
    if args.csv.resolve().is_relative_to(args.world.resolve(strict=True)):
        parser.error("Keep benchmark output outside the input")
    with TemporaryDirectory(prefix="MCA CSV ") as tmp, args.csv.open("x", encoding="utf8", newline="") as file:
        writer = csv.writer(file)
        writer.writerow(["turn", "order", "program", "ms", "peak_mib", "rows"])
        compare(args, Path(tmp), writer)
