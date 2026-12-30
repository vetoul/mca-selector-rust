"""Compare two Rust builds using a read-only fixture from legacy_fixture.py."""
import argparse
from hashlib import file_digest
from pathlib import Path
from statistics import median
import subprocess
import tempfile
from time import perf_counter_ns


ALL = b"-1;-1\n-1;0\n0;-1\n0;0\n"
SEARCHES = (
    ("lilac", ALL),
    ("stone", ALL),
    ("diamond_block", b""),
    ('"stone,lilac"', ALL),
    ('"stone,granite,diorite,andesite"', ALL),
)


def timed_run(exe, world, name, expected, output):
    args = [exe, "--process-threads", "1", "-w", world]
    if name:
        args += ["-m", "select", "-q", f"Palette contains {name}", "-o", output]
    else:
        args += ["-m", "sum", "--overlay-type", "#Blocks", "--overlay-data", "stone"]
    start = perf_counter_ns()
    process = subprocess.run(args, check=True, stdout=subprocess.PIPE, timeout=60)
    elapsed = (perf_counter_ns() - start) / 1e6
    actual = output.read_bytes() if name else int(process.stdout)
    if actual != expected:
        raise ValueError(f"Unexpected result from {exe} for {name or 'stone sum'}: {str(actual)[:100]}")
    return elapsed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("world", type=Path)
    parser.add_argument("--runs", type=int, default=7, help="timed pairs after one warmup")
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    binaries = (args.baseline.resolve(), args.candidate.resolve())
    for exe in binaries:
        with exe.open("rb") as binary:
            print(exe, file_digest(binary, "sha256").hexdigest())
    for name, expected in (*SEARCHES, (None, 52_113_408)):
        times = ([], [])
        with tempfile.TemporaryDirectory() as tmp:
            for i in range(args.runs + 1):
                for k in ((0, 1) if i % 2 == 0 else (1, 0)):
                    output = Path(tmp) / f"{i}-{k}.csv"
                    ms = timed_run(binaries[k], args.world, name, expected, output)
                    if i:
                        times[k].append(ms)
        print(name or "stone sum")
        for role, values in zip(("baseline", "candidate"), times):
            print(f"{role} {median(values):.2f} ms", *(f"{v:.2f}" for v in values))


if __name__ == "__main__":
    main()
