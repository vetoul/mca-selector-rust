"""Compare two Rust CLIs on scoped radius searches in disposable generated worlds.

Each region holds one chunk. A CSV selection can also include empty coordinates.
Run with Python 3.10+, nbtlib and NumPy. Windows also reports peak working set.
"""
import argparse
import csv
from hashlib import sha256
from io import BytesIO
from pathlib import Path
from statistics import median
import tempfile

import nbtlib as nbt

from benchmark_layer_edits import timed
from validate_versions import fixture


def position(x, z):
    return x >> 5, z >> 5, x, z


def encode(rows):
    def key(row):
        return (row[0], row[1], row[3], row[2]) if len(row) == 4 else row

    return "".join(";".join(map(str, row)) + "\n" for row in sorted(rows, key=key)).encode()


def generate(root, side, sparse):
    world = root / "world"
    (world / "region").mkdir(parents=True)
    seeds, scope, expected = [], [], []
    # Separate the sparse discs so each expected result can be calculated
    # independently. At radius 128, (-128, 8) is inside and (-128, 9) outside.
    stride = 12 if sparse else 1
    for i in range(side):
        for j in range(side):
            rx, rz = (i - side // 2) * stride, (j - side // 2) * stride
            x, z = rx * 32 + 16, rz * 32 + 16
            chunk = BytesIO()
            nbt.File(dict(DataVersion=nbt.Int(3465), xPos=nbt.Int(x), zPos=nbt.Int(z),
                          Status=nbt.String("minecraft:full"))).write(chunk)
            path = world / "region" / f"r.{rx}.{rz}.mca"
            path.write_bytes(fixture(chunk.getvalue(), 16, 16))
            seeds.append(position(x, z))
            if sparse:
                for dx, dz in ((0, 0), (1, 0), (31, -32), (-128, 8), (-128, 9), (128, 0)):
                    point = position(x + dx, z + dz)
                    scope.append(point)
                    if (dx * dx + dz * dz) * 100 <= 1283 ** 2:
                        expected.append(point)
            else:
                # Each disc covers its entire starting region.
                scope.append((rx, rz))
                expected.append((rx, rz))
    (root / "seeds.csv").write_bytes(encode(seeds))
    (root / "scope.csv").write_bytes(encode(scope))
    return encode(expected)


def snapshot(root):
    return {p: sha256(p.read_bytes()).digest() for p in root.rglob("*") if p.is_file()}


def compare(args, writer, layout):
    programs = [("before", args.before.resolve(strict=True)), ("after", args.after.resolve(strict=True))]
    with tempfile.TemporaryDirectory(prefix="MCA radius ") as temp:
        root = Path(temp)
        source = root / "input"
        expected = generate(source, args.side, layout == "sparse")
        original = snapshot(source)
        options = ["-m", "select", "-w", source / "world", "--selection", source / "scope.csv",
                   "-q", 'Selection = "input/seeds.csv"', "--radius", "128",
                   "--process-threads", "1", "--write-threads", "1"]
        samples = {label: [] for label, _ in programs}
        for turn in range(1 + 2 * args.cycles):
            for index, (label, exe) in enumerate(programs):
                output = root / f"{label}-{turn}.csv"
                ms, memory = timed([exe, *options, "-o", output], root)
                assert output.read_bytes() == expected, (layout, label, turn)
                writer.writerow([layout, turn, index, label, round(ms, 3), memory, len(expected)])
                if turn:
                    samples[label].append((ms, memory))
            programs.reverse()
        assert original == snapshot(source)
        for label, values in samples.items():
            times, peaks = zip(*values)
            peak = f", {median(peaks):.2f} MiB" if peaks[0] is not None else ""
            print(f"{layout} {label} median {median(times):.2f} ms{peak}", flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Keep Python assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("csv", type=Path, help="New output file. Run zero is a warm-up.")
    parser.add_argument("--side", type=int, default=64, help="Regions per side")
    parser.add_argument("--cycles", type=int, default=3)
    args = parser.parse_args()
    if not 1 <= args.side <= 128 or args.cycles < 1:
        parser.error("Use 1–128 regions per side and at least one cycle")
    with args.csv.open("x", encoding="utf-8", newline="") as out:
        writer = csv.writer(out)
        writer.writerow(["layout", "run", "order", "engine", "ms", "peak_MiB", "csv_bytes"])
        for layout in ("sparse", "dense"):
            compare(args, writer, layout)
            out.flush()
