"""Compare stored-coordinate searches with two misplaced chunks per region.

Requires Windows, PowerShell 7, Java 21+ and a trusted MCA Selector 2.9 JAR.
Build a disposable synthetic world. No existing world is accepted as input.
"""
import argparse
import csv
from hashlib import sha256
import os
from pathlib import Path
from statistics import median
import subprocess
from tempfile import TemporaryDirectory


QUERY = "xPos >= -32 AND xPos < 68 AND zPos >= -32 AND zPos < 68 AND InhabitedTime < 1200"


def transpose(x, z):
    """The first and last entries in each location table trade places."""
    if x % 32 == z % 32 == 0:
        return x + 31, z + 31
    if x % 32 == z % 32 == 31:
        return x - 31, z - 31
    return x, z


def snapshot(world):
    return {p.relative_to(world): (p.stat().st_mtime_ns, sha256(p.read_bytes()).digest())
            for p in world.rglob("*") if p.is_file()}


def swap_corners(world, side):
    paths = list((world / "region").glob("*.mca"))
    assert len(paths) == side * side
    for path in paths:
        with path.open("r+b") as file:
            table = bytearray(file.read(4096))
            assert len(table) == 4096 and table[:4] != table[-4:]
            table[:4], table[-4:] = table[-4:], table[:4]
            file.seek(0)
            file.write(table)


def check(output, expected):
    for name in ("Java", "Baseline", "Rust"):
        for turn in range(7):
            path = output / f"{name}-{turn}.csv"
            rows = path.read_text(encoding="utf-8-sig").splitlines()
            assert len(rows) == len(expected) and set(rows) == expected, path
        for stage in ("warmup", "runs"):
            with (output / f"{stage}.csv").open(encoding="utf-8-sig", newline="") as file:
                values = [r for r in csv.DictReader(file) if r["Program"] == name]
            assert len(values) == (1 if stage == "warmup" else 6)
            ms, peak, reads = (median(float(r[key]) for r in values)
                               for key in ("Milliseconds", "PeakMiB", "ReadMiB"))
            print(f"{name} {stage} {ms:.2f} ms, peak {peak:.2f} MiB, read {reads:.2f} MiB")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("output", type=Path, help="new directory for timings and CSV outputs")
    parser.add_argument("--side", type=int, choices=(8, 16, 32, 64), default=16)
    parser.add_argument("--fresh-cache", action="store_true",
                        help="start each search with an empty application cache")
    args = parser.parse_args()
    cli, baseline, jar = (p.resolve(strict=True) for p in (args.cli, args.baseline, args.jar))
    report = args.output.resolve()
    report.mkdir()
    # The fixture defines activity at the saved position. CSVs identify
    # physical slots, so map each matching source back through the swap.
    expected = set()
    for x in range(-32, 68):
        for z in range(-32, 68):
            if (193 * x + 317 * z) % 12000 < 1200:
                px, pz = transpose(x, z)
                expected.add(f"{px // 32};{pz // 32};{px};{pz}")
    script = Path(__file__).with_name("benchmark.ps1").resolve(strict=True)
    with TemporaryDirectory(prefix="MCA misplaced ") as temp:
        world = Path(temp) / "generated"
        env = dict(os.environ, TMP=str(report), TEMP=str(report), LOCALAPPDATA=temp, APPDATA=temp)
        subprocess.run([cli, "-m", "fixture", "--side", str(args.side), "-o", world],
                       check=True, env=env, cwd=temp)
        swap_corners(world, args.side)
        original = snapshot(world)
        cache_args = [] if args.fresh_cache else ["-ReuseQueryCache"]
        print("Fresh application cache per search" if args.fresh_cache else "One cache per program")
        subprocess.run(["pwsh", "-NoProfile", "-File", script, "-Rust", cli, "-BaselineRust", baseline,
                        "-Jar", jar, "-World", world, "-Query", QUERY, "-Threads", "1", "-WriteThreads", "1",
                        "-Runs", "6", *cache_args, "-TimeoutSeconds", "240"],
                       cwd=temp, check=True, env=env)
        assert snapshot(world) == original, "fixture changed during benchmark"
        output, = report.glob("mca-bench-*")
        check(output, expected)
        print(f"Checked all 21 selections against {len(expected)} slots and verified {len(original)} files.")


if __name__ == "__main__":
    main()
