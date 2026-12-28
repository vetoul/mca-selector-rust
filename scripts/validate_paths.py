"""Check Path overlay sums on generated terrain, POI and entity records."""
import argparse
from collections import Counter
from hashlib import sha256
from pathlib import Path
import struct
import subprocess
import tempfile

import nbtlib as nbt

from palette_fixture import write_region
from validate_versions import fixture


def records(offset, totals):
    for i in range(1024):
        n = i + offset
        rows = nbt.List[nbt.Compound]([
            nbt.Compound(v=nbt.Short(n - 512), arr=nbt.LongArray([-n, 2**42 + n, 3]))
            for _ in range(i % 4)
        ])
        fields = nbt.Compound({
            "L": rows, "I": nbt.IntArray([0, -n, 0]), "b": nbt.ByteArray([n % 256 - 128, 42]),
            "f": nbt.Float(-n + 0.25), "d": nbt.Double(n + 0.5), "text": nbt.String("水"),
            "name/value": nbt.Int(n * 9), "dots.size": nbt.Long(n),
            "g": nbt.Compound({"1": nbt.Int(n + 2), "[1]": nbt.Int(90 - n),
                               "[key]": nbt.Short(321), "name\\": nbt.IntArray([5, 6])}),
        })
        second = n - 512 if len(rows) >= 2 else 0
        totals.update({
            "test.size": len(fields), "test/L.size": len(rows),
            "test/L/[1]/v": second, "test/L/[01]/v": second,
            "test/L/[1]/arr/[1]": 2**42 + n if len(rows) >= 2 else 0,
            "test/L/[0]/arr.size": 3 if rows else 0,
            "test/L/1/v": 0, "test/L/[1]/arr/1": 0, "test/L/[2147483647]": 0,
            "test/f": int(-n + 0.25), "test/d": n, "test/I/[1]": -n, "test/I/1": 0,
            "test/b/[0]": n % 256 - 128, "test/text": 0, "test/absent": 0, "test/f.size": 0,
            r"test/name\/value": n * 9, r"test/dots\.size": n,
            "test/g/1": n + 2, "test/g/[1]": 0, r"test/g/\[1]": 90 - n,
            "test/g/[key]": 321, r"test/g/name\\.size": 2, "test/g/name.size": 0,
        })
        yield i, struct.pack(">I", 1700000000 + i), nbt.File({
            "DataVersion": nbt.Int(3105), "Position": nbt.IntArray([i % 32, i // 32]),
            "test": fields,
        })


def check(exe, world, path, expected):
    result = subprocess.run(
        [exe, "-w", world, "-m", "sum", "--overlay-type", "Path", "--overlay-data", path,
         "--process-threads", "1", "--write-threads", "1"], capture_output=True, timeout=30,
        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
    )
    if isinstance(expected, bytes):
        ok = result.returncode == 1 and not result.stdout.strip() and expected in result.stderr
    else:
        ok = result.returncode == 0 and result.stdout.strip() == str(expected).encode()
    if not ok:
        raise AssertionError((path, expected, result.returncode, result.stdout, result.stderr[-500:]))


def check_layers(exe, world):
    expected, hashes = {}, {}
    for index, layer in enumerate(("region", "poi", "entities")):
        path = world / layer / "r.0.0.mca"
        path.parent.mkdir(parents=True)
        totals = Counter()
        write_region(path, 0, 0, records(index * 1024, totals))
        hashes[path] = sha256(path.read_bytes()).digest()
        expected.update({f"{layer}/{key}": total for key, total in totals.items()})
    for path, total in expected.items():
        check(exe, world, path, total)
    for layer in ("region", "poi", "entities"):
        for suffix in ("", ".size", "/v"):
            check(exe, world, f"{layer}/test/L/[2147483648]{suffix}", b"invalid list index")
    for path, digest in hashes.items():
        assert sha256(path.read_bytes()).digest() == digest, path
    print(f"Verified {len(expected)} totals, 9 invalid indices and unchanged input hashes")


def check_records(exe, world):
    path = world / "region" / "r.0.0.mca"
    path.parent.mkdir(parents=True)
    # A matching field must not hide corruption later in the same chunk.
    prefix = b"\x0a\0\0\x03\0\x01v\0\0\0\x09"
    cases = [
        (b"\0", 9), (b"\0\x01", b"trailing NBT data"),
        (b"\x08\0\x01s\0\x01\xff\0", b"invalid NBT"),
        (b"\x0b\0\x01z\0\0\0\x05\0", b"truncated NBT"),
        (b"\x09\0\x01l\x03\0\0\0\x07\0", b"truncated NBT"),
        (b"\x0a\0\x01w\0", b"truncated NBT"),
    ]
    for depth in (256, 257):
        nested = b"\x0a\0\x01a" * (depth - 1) + b"\x01\0\x01v\x02" + b"\0" * depth
        cases.append((nested, 9 if depth == 256 else b"NBT nesting limit exceeded"))
    for suffix, expected in cases:
        data = fixture(prefix + suffix, 0, 0)
        path.write_bytes(data)
        check(exe, world, "region/v", expected)
        assert path.read_bytes() == data
    print(f"Verified {len(cases)} record boundaries with no partial sums")


def main():
    if not __debug__:
        raise RuntimeError("Enable assertions for validation")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        check_layers(args.exe.resolve(), Path(tmp) / "layers")
        check_records(args.exe.resolve(), Path(tmp) / "bounds")


if __name__ == "__main__":
    main()
