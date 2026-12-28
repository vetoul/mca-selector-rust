"""Verify benchmark.ps1 outputs for InhabitedTime < 1200 AND Status = full.

Use the generated --side 64 fixture without --terrain. Read only the benchmark
directory. No Minecraft installation, world or application cache is needed.
"""
import argparse
from collections import Counter
import csv
from pathlib import Path
from statistics import median


def expected_rows():
    # Every generated chunk is full. No region matches in its entirety,
    # so each matching slot must have one four-column CSV row.
    return {f"{x // 32};{z // 32};{x};{z}" for x in range(-1024, 1024)
            for z in range(-1024, 1024) if (193 * x + 317 * z) % 12000 < 1200}


def check_selection(path, expected):
    missing = expected.copy()
    extra = 0
    with path.open(encoding="utf-8-sig") as stream:
        for line in stream:
            row = line.rstrip("\n")
            if row in missing:
                missing.remove(row)
            else:
                extra += 1
    if missing or extra:
        regions = Counter(row.rsplit(";", 2)[0] for row in missing)
        print(f"{path.name} missing {len(missing)}, duplicate or unexpected {extra}, "
              f"regions with most missing chunks {regions.most_common(5)}")
        return False
    return True


def read_runs(path, programs, turns):
    with path.open(encoding="utf-8-sig", newline="") as stream:
        samples = list(csv.DictReader(stream))
    wanted = Counter((name, turn) for name in programs for turn in turns)
    if Counter((r["Program"], int(r["Run"])) for r in samples) != wanted:
        raise ValueError(f"Incomplete or duplicate measurements in {path}")
    return samples


def verify(folder, runs):
    programs = ("Rust", "Java")
    warmup = read_runs(folder / "warmup.csv", programs, [0])
    timed = read_runs(folder / "runs.csv", programs, range(1, runs + 1))
    expected = expected_rows()
    if len(expected) != 419428:
        raise ValueError("Unexpected fixture selection size")
    failures = 0
    for row in warmup + timed:
        path = folder / f"{row['Program']}-{int(row['Run'])}.csv"
        if not check_selection(path, expected):
            failures += 1
    if failures:
        raise ValueError(f"Excluded comparison with {failures} incorrect selections")
    print(f"All {len(warmup) + len(timed)} outputs matched {len(expected):,} coordinates")
    for name in programs:
        rows = [r for r in timed if r["Program"] == name]
        time, peak = (median(float(r[key]) for r in rows) for key in ("Milliseconds", "PeakMiB"))
        print(f"{name} median {time:,.2f} ms, median peak working set {peak:,.2f} MiB")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, help="Output directory printed by benchmark.ps1")
    parser.add_argument("--runs", type=int, default=4, help="Number of timed pairs")
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("Use at least one timed pair")
    verify(args.folder, args.runs)
