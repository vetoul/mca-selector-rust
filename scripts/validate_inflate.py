"""Test compressed and plain Anvil reads in selections, totals and staged edits.

Requires Python 3.10+ and nbtlib. The three-chunk worlds are generated in
temporary directories. The final record is either inline or an external file.
"""
import argparse
import gzip
import io
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory
import zlib

import nbtlib as nbt

LIMIT = 32 * 1024 * 1024
SIZES = (220, 323)
PROBES = {"checksum": 12_500, "exact": LIMIT, "over": LIMIT + 1, "inline": 255 * 4096 - 5}
ENCODE = {1: lambda raw: gzip.compress(raw, mtime=0), 2: zlib.compress, 3: bytes}
DECODE = {1: gzip.decompress, 2: zlib.decompress, 3: bytes}


def chunk(x, length):
    stream = io.BytesIO()
    nbt.File({"DataVersion": nbt.Int(3465), "xPos": nbt.Int(x), "zPos": nbt.Int(0),
              "InhabitedTime": nbt.Long(200 + x), "Status": nbt.String("minecraft:full")}).write(stream)
    # Append a byte array before TAG_End to reach the exact decoded size.
    prefix = stream.getvalue()[:-1] + b"\x07\x00\x03pad"
    size = length - len(prefix) - 5
    return prefix + struct.pack(">i", size) + bytes(size + 1)


def generate(world, codec, external, probe):
    folder = world / "region"
    folder.mkdir(parents=True)
    data = bytearray(8192)
    for x, size in enumerate((*SIZES, PROBES[probe])):
        raw = chunk(x, size)
        payload = ENCODE[codec](raw)
        if x == 2 and probe == "checksum":
            # The short input must outgrow the initial scratch buffer.
            assert len(payload) <= 512
            payload = bytearray(payload)
            payload[-8 if codec == 1 else -4] ^= 1  # CRC32 or Adler-32
        method = codec
        if x == 2 and external:
            (folder / "c.2.0.mcc").write_bytes(payload)
            payload = b""
            method |= 128
        record = struct.pack(">IB", len(payload) + 1, method) + payload
        sectors = (len(record) + 4095) // 4096
        assert 1 <= sectors <= 255
        struct.pack_into(">I", data, 4 * x, (len(data) // 4096) << 8 | sectors)
        struct.pack_into(">I", data, 4096 + 4 * x, 100 + x)
        data += record.ljust(sectors * 4096, b"\0")
    (folder / "r.0.0.mca").write_bytes(data)


def record(world, x):
    folder = world / "region"
    data = (folder / "r.0.0.mca").read_bytes()
    offset = int.from_bytes(data[4*x:4*x+3], "big") * 4096
    length, method = struct.unpack_from(">IB", data, offset)
    timestamp = struct.unpack_from(">I", data, 4096 + 4 * x)[0]
    if method & 128:
        assert length == 1 and x == 2
        payload = (folder / "c.2.0.mcc").read_bytes()
    else:
        payload = data[offset+5:offset+4+length]
    return timestamp, method, payload


def check_edit(world, output, codec):
    assert record(output, 2) == record(world, 2)
    for x, size in enumerate(SIZES):
        _, method, payload = record(output, x)
        assert method == codec
        raw = DECODE[method](payload)
        saved = nbt.File.parse(io.BytesIO(raw))
        expected = nbt.File.parse(io.BytesIO(chunk(x, size)))
        expected["InhabitedTime"] = nbt.Long(91)
        assert saved == expected


def snapshot(world):
    return {p.relative_to(world): p.read_bytes() for p in world.rglob("*") if p.is_file()}


def verify(exe, root, codec, external, probe):
    world = root / "world"
    generate(world, codec, external, probe)
    selection = root / "valid.csv"
    selection.write_text("0;0;0;0\n0;0;1;0\n", encoding="ascii")
    before = snapshot(world)
    runs = 0
    for restricted in (False, True):
        expected_success = restricted or probe in ("exact", "inline")
        commands = {
            "select": ["-q", "InhabitedTime > 0", "-o", root / f"hits-{restricted}.csv"],
            "sum": ["--overlay-type", "InhabitedTime"],
        }
        # An exact-limit record can be scanned. Re-encoding it is a separate
        # operation with its own edit budget.
        if restricted or probe not in ("exact", "inline"):
            commands["change"] = ["--fields", "InhabitedTime=91", "-o", root / f"edit-{restricted}"]
        for mode, options in commands.items():
            args = [exe, "-w", world, "-m", mode, *options]
            if restricted:
                args.extend(["-s", selection])
            prior = set(root.iterdir())
            result = subprocess.run(args, cwd=root, capture_output=True, timeout=90)
            runs += 1
            context = (codec, external, probe, mode, restricted, result.returncode, result.stderr[-500:])
            assert (result.returncode == 0) == expected_success, context
            if not expected_success:
                error = b"oversized external record" if codec == 3 else b"decompression failed"
                assert error in result.stderr, context
                assert set(root.iterdir()) == prior, context
            elif mode == "select":
                lines = options[-1].read_text(encoding="utf-8-sig").splitlines()
                assert sorted(lines) == [f"0;0;{x};0" for x in range(2 if restricted else 3)], context
            elif mode == "sum":
                assert int(result.stdout) == (401 if restricted else 603), context
            else:
                check_edit(world, options[-1], codec)
            assert snapshot(world) == before, context
    return runs


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    exe = parser.parse_args().exe.resolve(strict=True)
    runs = 0
    for codec in (1, 2, 3):
        for external in (False, True):
            if codec == 3:
                probes = ("exact", "over") if external else ("inline",)
            else:
                probes = ("checksum", "exact", "over")
            for probe in probes:
                with TemporaryDirectory(prefix="mca-inflate-") as tmp:
                    runs += verify(exe, Path(tmp), codec, external, probe)
    print(f"Passed {runs} CLI checks for inline and external GZIP, ZLIB and plain records")


if __name__ == "__main__":
    main()
