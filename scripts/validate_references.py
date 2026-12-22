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


# Each case covers both legacy and modern chunks. The final chunk stays
# unselected. Absent references and empty compounds have distinct meanings.
CASES = {
    -9: "no structures", -8: "no structures",
    -7: "start only", -6: "start only",
    -5: "empty references", -4: "empty references",
    -3: "links", -2: "links", -1: "links",
}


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
    legacy = x % 2 == 0
    case = CASES[x]
    if case != "no structures":
        if case == "start only":
            del structures["References"]
        elif case == "empty references":
            structures["References"] = nbt.Compound()
        start = nbt.Compound({"id": nbt.String("Village"), "ChunkX": nbt.Int(x),
                              "ChunkZ": nbt.Int(-1)})
        structures["Starts" if legacy else "starts"] = nbt.Compound({"Village": start})
        body["Structures" if legacy else "structures"] = structures
    if legacy:
        return nbt.File({"DataVersion": nbt.Int(2230), "Level": body})
    body["DataVersion"] = nbt.Int(3465)
    return nbt.File(body)


def fixture():
    region = bytearray(8192)
    for sector, x in enumerate(CASES, 2):
        buf = io.BytesIO()
        record(x, False).write(buf)
        payload = b"\x02" + zlib.compress(buf.getvalue())
        assert len(payload) <= 4092
        slot = 1024 + x
        struct.pack_into(">I", region, slot * 4, (sector << 8) + 1)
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
        selected = [x for x in CASES if x != -1]
        pick.write_text("".join(f"-1;-1;{x};-1\n" for x in selected), encoding="ascii")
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
                assert x not in seen, (dst, x)
                seen.add(x)
                if dst == rust:
                    assert int.from_bytes(stamp, "big") == 1700000000 + x
                assert canonical(parse(raw)) == canonical(record(x, x in selected)), (dst, x, parse(raw))
            assert seen == set(CASES)
            print(dst.name, "verified selection, 8/9 chunk boundary, signs, absent and empty",
                  "reference tables and untouched starts across", len(seen), "chunks")


if __name__ == "__main__":
    main()
