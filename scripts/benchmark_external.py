"""Time external-chunk ownership checks on a generated region. No save is accepted."""
import argparse
from pathlib import Path
from statistics import median
import struct
import subprocess
from tempfile import TemporaryDirectory
from time import perf_counter


def run(exe, *args):
    subprocess.run([exe, *args, "--process-threads", "1", "--write-threads", "4"],
                   stdout=subprocess.DEVNULL, timeout=120, check=True)


def files(root):
    return {p.relative_to(root): p.read_bytes() for p in root.rglob("*") if p.is_file()}


def generate(exe, source):
    run(exe, "-m", "fixture", "--side", "1", "-o", source)
    region = source / "region"
    file = region / "r.0.0.mca"
    data = bytearray(file.read_bytes())
    assert len(data) == 1026 * 4096
    for i in range(1024):
        start = int.from_bytes(data[4*i:4*i+3], "big") * 4096
        length, codec = struct.unpack_from(">IB", data, start)
        assert start == (i + 2) * 4096 and codec == 2 and 1 < length <= 4092
        path = region / f"c.{i % 32}.{i // 32}.mcc"
        path.write_bytes(data[start+5:start+4+length])
        data[start:start+4096] = bytes([0, 0, 0, 1, 130]).ljust(4096, b"\0")
    file.write_bytes(data)
    (region / "c.-1.0.mcc").write_bytes(b"no owning region")
    (region / "c.01.0.mcc").write_bytes(b"noncanonical name")
    return files(source)


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--runs", type=int, default=7)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    tools = [args.before.resolve(), args.after.resolve()]
    with TemporaryDirectory() as folder:
        root = Path(folder)
        world = root / "generated"
        original = generate(tools[0], world)
        selection = root / "all.csv"
        selection.write_text("0;0\n", encoding="ascii")
        for mode in ["delete", "change"]:
            if mode == "delete":
                options = ["-s", selection]
                expected = {p: data for p, data in original.items()
                            if p.name in {"level.dat", "c.-1.0.mcc", "c.01.0.mcc"}}
            else:
                options = ["--fields", "Timestamp=42"]
                expected = original.copy()
                path = Path("region/r.0.0.mca")
                data = bytearray(original[path])
                data[4096:8192] = struct.pack(">I", 42) * 1024
                expected[path] = data
            times = [[], []]
            for i in range(args.runs + 1):
                for index in (0, 1) if i % 2 else (1, 0):
                    with TemporaryDirectory(dir=root) as work:
                        output = Path(work) / "out"
                        start = perf_counter()
                        run(tools[index], "-m", mode, "-w", world, "-o", output, *options)
                        elapsed = 1000 * (perf_counter() - start)
                        if i:
                            times[index].append(elapsed)
                        actual = files(output)
                        assert actual == expected, (mode, i, index, (actual.keys() ^ expected.keys()))
                        print(mode, i, index, f"{elapsed:.2f} ms", len(expected), "files verified", flush=True)
                assert files(world) == original
            before, after = map(median, times)
            print(f"{mode}: {before:.2f} ms vs {after:.2f} ms ({before/after:.2f}x)", flush=True)


if __name__ == "__main__":
    main()
