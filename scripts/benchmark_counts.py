"""Time checked #Blocks totals on the pinned MCWorldLib test save."""
import argparse
from collections import Counter
from hashlib import file_digest
from pathlib import Path
from statistics import median
import subprocess
from tempfile import TemporaryDirectory
from time import perf_counter_ns

import numpy as np

from validate_mcworldlib import indices, parse, sample, slots


def expected(world):
    counts = Counter()
    for _, raw in slots(world, "region").values():
        for section in parse(raw)["Level"].get("Sections", []):
            if "Palette" not in section:
                continue
            palette = section["Palette"]
            freq = np.bincount(indices(section).astype(np.intp), minlength=len(palette))
            for entry, n in zip(palette, freq, strict=True):
                counts[str(entry["Name"]).removeprefix("minecraft:")] += int(n)
    assert counts["stone"] == 17_622_689 and counts["diamond_ore"] == 3669
    assert "barrier" not in counts
    return counts


def compare(args, world):
    binaries = [args.baseline.resolve(), args.candidate.resolve()]
    for path in binaries:
        with path.open("rb") as source:
            print(path, file_digest(source, "sha256").hexdigest())
    counts = expected(world)
    for name in ["stone", "diamond_ore", "air", "barrier"]:
        elapsed = [[], []]
        flags = ["--process-threads", "1", "-w", world, "-m", "sum",
                 "--overlay-type", "#Blocks", "--overlay-data", name]
        for i in range(args.runs + 1):
            for k in (i % 2, 1 - i % 2):
                start = perf_counter_ns()
                result = subprocess.check_output([binaries[k], *flags], timeout=60)
                ms = (perf_counter_ns() - start) / 1e6
                if int(result) != counts[name]:
                    raise ValueError(f"{binaries[k]}: expected {counts[name]} for {name}, got {result!r}")
                if i:
                    elapsed[k].append(ms)
        print(name, counts[name])
        for build, times in zip(("baseline", "candidate"), elapsed, strict=True):
            print(build, f"{median(times):.2f} ms", *(f"{t:.2f}" for t in times))


def main():
    if not __debug__:
        raise RuntimeError("Enable assertions for validation")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("sample", type=Path)
    parser.add_argument("--runs", type=int, default=12)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    with TemporaryDirectory() as tmp:
        world = Path(tmp) / "sample"
        sample(args.sample, world)
        compare(args, world)
        sample(world)


if __name__ == "__main__":
    main()
