"""Compare zero-offset imports of a generated ZLIB terrain world.

The reference editor requires at least one region in the destination.
Every trial gets a fresh directory with the same empty region. Setup and
verification are outside the timer. Requires nbtlib and NumPy.
"""
import argparse
from hashlib import sha256
from itertools import permutations
import os
from pathlib import Path
from random import Random
from statistics import median
import subprocess
import tempfile
from time import perf_counter

from validate_anvil import parse, records
from validate_scripts import canonical


def digest(path):
    return sha256(path.read_bytes()).digest()


def java_runtime():
    # Oracle's Windows PATH entry can be a launcher. Measuring the parent
    # would report its small working set instead of the JVM's.
    if os.name != "nt":
        return "java"
    info = subprocess.run(["java", "-XshowSettings:properties", "-version"], capture_output=True,
                          check=True, text=True, timeout=30)
    for line in info.stderr.splitlines():
        key, _, value = line.partition("=")
        if key.strip() == "java.home":
            runtime = Path(value.strip()) / "bin" / "java.exe"
            if runtime.is_file():
                return runtime
    raise RuntimeError("Cannot locate java.home for working set measurement")


def peak_mib(process):
    """Read the final peak working set while CPython still holds the process handle."""
    if os.name != "nt":
        return None
    import ctypes as c

    class Counters(c.Structure):
        _fields_ = [("size", c.c_uint32), ("faults", c.c_uint32), ("peak", c.c_size_t),
                    ("remaining", c.c_size_t * 7)]

    usage = Counters()
    handle = c.c_void_p(int(process._handle))
    if not c.windll.psapi.GetProcessMemoryInfo(handle, c.byref(usage), c.sizeof(usage)):
        raise c.WinError()
    assert usage.peak > 0
    return usage.peak / 2**20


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
        with subprocess.Popen(args, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process:
            try:
                stdout, stderr = process.communicate(timeout=180)
            except subprocess.TimeoutExpired:
                process.kill()
                process.communicate()
                raise
            elapsed = (perf_counter() - start) * 1000
            if process.returncode:
                raise subprocess.CalledProcessError(process.returncode, args, stdout, stderr)
            peak = peak_mib(process)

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
        return elapsed, peak


def sparse_copy(source, destination):
    """Repack even slots in deterministic shuffled order, without free sectors."""
    rng = Random(42)
    region = destination / "region"
    region.mkdir()
    for file in sorted((source / "region").glob("r.*.*.mca")):
        chunks = list(records(file))
        assert len(chunks) == 1024
        chunks = chunks[::2]
        rng.shuffle(chunks)
        packed = bytearray(8192)
        for slot, timestamp, raw in chunks:
            offset = len(packed) // 4096
            count = (len(raw) + 4095) // 4096
            assert 1 <= count <= 255
            entry = offset * 256 + count
            packed[4 * slot:4 * slot + 4] = entry.to_bytes(4, "big")
            packed[4096 + 4 * slot:4100 + 4 * slot] = timestamp
            packed.extend(raw)
            packed.extend(bytes(count * 4096 - len(raw)))
        target = region / file.name
        target.write_bytes(packed)
        assert list(records(target)) == sorted(chunks)


def main():
    if not __debug__:
        raise RuntimeError("Enable assertions for output verification")
    parser = argparse.ArgumentParser(description=__doc__)
    for param in ("rust", "jar", "fixture"):
        parser.add_argument(param, type=Path)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--baseline-only", action="store_true",
                        help="compare two Rust builds and skip Java")
    parser.add_argument("--sparse", action="store_true",
                        help="import the even slots from shuffled copies of full regions")
    parser.add_argument("--runs", type=int, default=6)
    args = parser.parse_args()
    if args.runs < 1 or (args.baseline_only and args.baseline is None):
        parser.error("positive --runs required, --baseline-only needs --baseline")
    source = args.fixture.resolve()
    assert not (source / "entities").exists() and not (source / "poi").exists()
    if args.sparse:
        with tempfile.TemporaryDirectory(prefix="mca-sparse-") as tmp:
            sparse_copy(source, Path(tmp))
            compare(args, Path(tmp), 512)
    else:
        compare(args, source, 1024)


def compare(args, source, per_region):
    files = sorted((source / "region").glob("r.*.*.mca"))
    expected = {p.name: digest(p) for p in files}
    assert files and all(sum(1 for _ in records(p)) == per_region for p in files)
    print(f"Generated terrain fixture, {len(files) * per_region} chunks")
    commands = {"rust": [args.rust.resolve()]}
    if not args.baseline_only:
        java = java_runtime()
        print("Runtime", java)
        commands["java"] = [java, "-jar", args.jar.resolve()]
    if args.baseline:
        commands["baseline"] = [args.baseline.resolve()]
    values = {k: [] for k in commands}
    memory = {k: [] for k in commands}
    verified = set()
    orders = list(permutations(commands))
    for pair in range(args.runs + 1):
        for name in orders[(pair - 1) % len(orders)]:
            ms, peak = run(name, commands[name], source, expected, verified)
            working_set = f", {peak:.2f} MiB" if peak is not None else ""
            print(f"{pair} {name} {ms:.2f} ms{working_set}, verified", flush=True)
            if pair:
                values[name].append(ms)
                if peak is not None:
                    memory[name].append(peak)
    assert expected == {p.name: digest(p) for p in (source / "region").glob("r.*.*.mca")}
    print("Median ms", {name: round(median(samples), 2) for name, samples in values.items()})
    if all(memory.values()):
        print("Peak MiB (median)", {name: round(median(samples), 2) for name, samples in memory.items()})


if __name__ == "__main__":
    main()
