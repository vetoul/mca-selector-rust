"""Compare Java's FixStructureReferences heuristic with independently packed coordinates."""
import argparse
import io
from pathlib import Path
import shutil
import struct
import tempfile
import zlib

import nbtlib as nbt
import numpy as np

from validate_anvil import parse, records
from validate_scripts import canonical, run


def packed(x, z):
    return (z << 32) | (x & 0xffffffff)


def record(x, repaired):
    pos = packed(x, -1)
    refs = [packed(x + 8, 7), packed(x - 8, -9), pos, packed(x + 9, -1), packed(x, -10)]
    if repaired:
        refs[3:] = [pos, pos]
    structures = nbt.Compound({
        "References": nbt.Compound({
            "Mineshaft": nbt.LongArray(np.array(refs, np.int64)),
            "Stronghold": nbt.LongArray(np.array([], np.int64)),
        }),
    })
    body = nbt.Compound({"xPos": nbt.Int(x), "zPos": nbt.Int(-1)})
    if x == -2:
        body["Structures"] = structures
        return nbt.File({"DataVersion": nbt.Int(2230), "Level": body})
    body["structures"] = structures
    body["DataVersion"] = nbt.Int(3465)
    return nbt.File(body)


def fixture():
    region = bytearray(8192)
    for x in range(-3, 0):
        buf = io.BytesIO()
        record(x, False).write(buf)
        payload = b"\x02" + zlib.compress(buf.getvalue())
        assert len(payload) <= 4092
        slot = 1024 + x
        struct.pack_into(">I", region, slot * 4, ((5 + x) << 8) + 1)
        struct.pack_into(">I", region, 4096 + slot * 4, 1700000000 + x)
        region += (struct.pack(">I", len(payload)) + payload).ljust(4096, b"\0")
    return bytes(region)


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path, nargs="?")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        src = root / "source"
        region = Path("region/r.-1.-1.mca")
        run(args.exe, "-m", "fixture", "--side", "1", "-o", src)
        (src / "region/r.0.0.mca").unlink()
        original = fixture()
        (src / region).write_bytes(original)
        pick = root / "selected.csv"
        pick.write_text("-1;-1;-2;-1\n-1;-1;-1;-1\n", encoding="ascii")
        command = ["-m", "change", "--fields", "FixStructureReferences=true", "-s", pick,
                   "--process-threads", "1"]
        rust = root / "rust"
        run(args.exe, *command, "-w", src, "-o", rust)
        results = [rust]
        if args.jar:
            java = root / "java"
            shutil.copytree(src, java)
            run("java", "-jar", args.jar, *command, "-w", java)
            results.append(java)
        assert original == (src / region).read_bytes()
        for dst in results:
            seen = set()
            for i, stamp, raw in records(dst / region):
                x = i - 1024
                seen.add(x)
                if dst == rust:
                    assert int.from_bytes(stamp, "big") == 1700000000 + x
                assert canonical(parse(raw)) == canonical(record(x, x != -3)), (dst, x, parse(raw))
            assert seen == {-3, -2, -1}
            print(dst.name, "verified selection, 8/9 chunk boundary, signs and unrelated NBT")


if __name__ == "__main__":
    main()
