"""Compare zero-offset imports of a generated ZLIB terrain world.

The reference editor requires at least one region in the destination.
Every trial gets a fresh directory with the same empty region. Setup and
verification are outside the timer. Requires nbtlib and NumPy.
"""
import argparse
from hashlib import sha256
from pathlib import Path
from statistics import median
import subprocess
import tempfile
from time import perf_counter

from validate_anvil import parse, records
from validate_scripts import canonical


def digest(path):
    return sha256(path.read_bytes()).digest()


def run(label, command, source, expected, verified):
    with tempfile.TemporaryDirectory(prefix="mca-import-") as temp:
        base = Path(temp) / "destination"
        (base / "region").mkdir(parents=True)
        marker = "r.111.111.mca"
        assert marker not in expected
        (base / "region" / marker).write_bytes(bytes(8192))
        output = base if label == "java" else Path(temp) / "copy"
        args = [*command, "-m", "import", "-w", base, "--source-world", source,
                "--process-threads", "4", "--write-threads", "2"]
        if label != "java":
            args += ["-o", output]
        start = perf_counter()
        subprocess.run(args, capture_output=True, check=True, timeout=180)
        elapsed = (perf_counter() - start) * 1000

        actual = {p.name: digest(p) for p in (output / "region").glob("r.*.*.mca")
                  if p.name != marker}
        assert actual.keys() == expected.keys(), (label, actual.keys() ^ expected.keys())
        for name, fingerprint in actual.items():
            # Both Java and Rust may emit different compressed streams.
            # Check each distinct representation once against the input.
            if fingerprint == expected[name] or (name, fingerprint) in verified:
                continue
            old = records(source / "region" / name)
            new = records(output / "region" / name)
            for a, b in zip(old, new, strict=True):
                assert a[:2] == b[:2], (name, a[0])
                if a[2] != b[2]:
                    assert canonical(parse(a[2])) == canonical(parse(b[2])), (name, a[0])
            verified.add((name, fingerprint))
        return elapsed


def main():
    if not __debug__:
        raise RuntimeError("Enable assertions for output verification")
    parser = argparse.ArgumentParser(description=__doc__)
    for param in ("rust", "jar", "fixture"):
        parser.add_argument(param, type=Path)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--baseline-only", action="store_true",
                        help="compare two Rust builds and skip Java")
    parser.add_argument("--runs", type=int, default=6)
    args = parser.parse_args()
    if args.runs < 1 or (args.baseline_only and args.baseline is None):
        parser.error("positive --runs required, --baseline-only needs --baseline")
    source = args.fixture.resolve()
    assert not (source / "entities").exists() and not (source / "poi").exists()
    files = sorted((source / "region").glob("r.*.*.mca"))
    expected = {p.name: digest(p) for p in files}
    assert files and all(sum(1 for _ in records(p)) == 1024 for p in files)
    print(f"Generated terrain fixture, {len(files) * 1024} chunks")
    commands = {"rust": [args.rust.resolve()], "java": ["java", "-jar", args.jar.resolve()]}
    if args.baseline:
        commands["baseline"] = [args.baseline.resolve()]
    if args.baseline_only:
        del commands["java"]
    values = {k: [] for k in commands}
    verified = set()
    for pair in range(args.runs + 1):
        order = list(commands)
        if pair % 2 == 0:
            order.reverse()
        for name in order:
            ms = run(name, commands[name], source, expected, verified)
            print(f"{pair} {name} {ms:.2f} ms, verified", flush=True)
            if pair:
                values[name].append(ms)
    assert expected == {p.name: digest(p) for p in (source / "region").glob("r.*.*.mca")}
    print({name: round(median(samples), 2) for name, samples in values.items()})


if __name__ == "__main__":
    main()
