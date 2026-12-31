"""Measure structure scans with a large, repetitive external reference array.

Only two chunks exist. One points to the other 1,048,576 times. This tests
temporary memory and link deduplication rather than typical world density.
"""
import argparse
from pathlib import Path
from statistics import median
from tempfile import TemporaryDirectory

import nbtlib as nbt
import numpy as np

from benchmark_import import digest
from benchmark_process import measure_process
from validate_layer_filters import coordinates
from validate_sparse import append


def generate(world):
    folder = world / "region"
    folder.mkdir(parents=True)
    data = bytearray(8192)
    key = "minecraft:mineshaft"
    refs = nbt.Compound({key: nbt.LongArray(np.full(1_048_576, 1, dtype=np.int64))})
    starts = nbt.Compound({key: nbt.Compound(id=nbt.String(key))})
    for x, tables in enumerate([nbt.Compound(References=refs), nbt.Compound(starts=starts)]):
        chunk = nbt.File({"DataVersion": nbt.Int(3465), "xPos": nbt.Int(x), "zPos": nbt.Int(0),
                          "structures": tables})
        # The sparse fixture writer stores slot zero externally.
        append(folder, data, x, (x, 0), chunk)
    (folder / "r.0.0.mca").write_bytes(data)
    assert (folder / "c.0.0.mcc").is_file()


def compare(root, programs):
    world = root / "source"
    generate(world)
    files = {p: digest(p) for p in (world / "region").iterdir()}
    for case, flags, expected in [
        ("footprint", ["-q", "Structures contains mineshaft"], {(0, 0)}),
        ("connected", ["-q", "xPos = 0", "--include-structures"], {(0, 0), (1, 0)}),
    ]:
        results = {label: [] for label, _ in programs}
        for turn in range(8):
            for label, exe in (programs if turn % 2 == 0 else reversed(programs)):
                out = root / f"{case}-{label}-{turn}.csv"
                cmd = [exe, "-m", "select", "-w", world, *flags,
                       "--process-threads", "1", "--write-threads", "1", "-o", out]
                _, ms, peak = measure_process(cmd, cwd=root)
                assert coordinates(out) == expected, (case, label, turn)
                if turn >= 2:
                    results[label].append((ms, peak))
        for label, rows in results.items():
            elapsed, memory = zip(*rows)
            peak = f"{median(memory):.2f} MiB" if None not in memory else "unavailable"
            print(f"{case} {label}: {median(elapsed):.2f} ms, peak {peak}")
    assert files == {p: digest(p) for p in (world / "region").iterdir()}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path)
    parser.add_argument("cli", type=Path)
    args = parser.parse_args()
    if not __debug__:
        parser.error("Enable assertions for coordinate and source checks")
    with TemporaryDirectory(prefix="mca-structures-") as tmp:
        compare(Path(tmp), [("previous", args.previous.resolve(strict=True)),
                            ("rust", args.cli.resolve(strict=True))])
