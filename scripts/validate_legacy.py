"""Compare 1.12.2 queries with MCA Selector and inspect every output voxel.

Requires nbtlib 2.0.4 and NumPy. Only writes to a temporary directory.
"""
import argparse
import io
from pathlib import Path
import struct
import subprocess
import tempfile
import zlib

import nbtlib as nbt
import numpy as np
from validate_anvil import REGION, records, parse


def fixture():
    region = bytearray(8192)
    for x in range(16):
        # All blocks have ID 1. Alternate the metadata for every adjacent
        # block in half the chunks, including across the last byte.
        mix = x % 2 != 0
        value = (0x01 if x % 4 == 1 else 0x10) if mix else 0
        section = nbt.Compound({
            "Y": nbt.Byte(3),
            "Blocks": nbt.ByteArray(np.ones(4096, dtype=np.int8)),
            "Data": nbt.ByteArray(np.full(2048, value, dtype=np.int8)),
            "BlockLight": nbt.ByteArray(np.zeros(2048, dtype=np.int8)),
            "SkyLight": nbt.ByteArray(np.zeros(2048, dtype=np.int8)),
        })
        level = nbt.Compound({
            "xPos": nbt.Int(x), "zPos": nbt.Int(0),
            "TerrainPopulated": nbt.Byte(1), "LightPopulated": nbt.Byte(1),
            "Sections": nbt.List[nbt.Compound]([section]),
            "Biomes": nbt.ByteArray(np.full(256, 1 if x < 8 else 4, dtype=np.int8)),
            "HeightMap": nbt.IntArray(np.full(256, 64, dtype=np.int32)),
        })
        buf = io.BytesIO()
        nbt.File({"DataVersion": nbt.Int(1343), "Level": level}).write(buf)
        payload = b"\x02" + zlib.compress(buf.getvalue())
        assert len(payload) < 4092
        struct.pack_into(">I", region, x * 4, ((2 + x) << 8) + 1)
        struct.pack_into(">I", region, 4096 + x * 4, 1700000000 + x)
        region += (struct.pack(">I", len(payload)) + payload).ljust(4096, b"\0")
    return region


def query(cmd, world, output, expr):
    subprocess.run([*cmd, "-m", "select", "-w", world, "-q", expr,
                    "--process-threads", "1", "-o", output], check=True, timeout=60)
    return set(output.read_text().splitlines())


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path, nargs="?")
    args = parser.parse_args()
    rust = [args.exe.resolve()]
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        src, dst = root / "original", root / "changed"
        (src / REGION).parent.mkdir(parents=True)
        original = fixture()
        (src / REGION).write_bytes(original)
        subprocess.run([*rust, "-m", "change", "-w", src, "-q", "Palette contains granite",
                        "--fields", "ReplaceBlocks=granite=red_wool,Biome=desert", "-o", dst],
                       check=True, timeout=60)
        assert (src / REGION).read_bytes() == original
        expected = set(range(16))
        for before, after in zip(records(src / REGION), records(dst / REGION), strict=True):
            x = before[0]
            expected.remove(x)
            assert before[:2] == after[:2]
            if x % 2 == 0:
                assert before == after
                continue
            level = parse(after[2])["Level"]
            section, = level["Sections"]
            assert np.all(np.asarray(level["Biomes"]) == 2) and np.all(np.asarray(level["HeightMap"]) == 64)
            assert all(id_ == (35 if i % 2 == x // 2 % 2 else 1)
                       for i, id_ in enumerate(section["Blocks"]))
            assert np.all(np.asarray(section["Data"]).view(np.uint8) == (14 if x % 4 == 1 else 224))
        assert not expected
        print("Verified 65,536 block states, 16,384 replacements and 8 unmodified records")
        for i, (world, expr, xs) in enumerate([
            (src, "Palette contains granite", range(1, 16, 2)),
            (src, 'Palette contains "\'granite\'"', ()),
            (src, 'Palette contains "\'minecraft:granite\'"', range(1, 16, 2)),
            (src, 'Palette intersects "\'stone\',granite"', range(1, 16, 2)),
            (src, "Biome contains forest", range(8, 16)),
            (dst, 'Palette contains "red_wool"', range(1, 16, 2)),
            (dst, "Biome contains desert", range(1, 16, 2)),
        ]):
            rows = {f"0;0;{x};0" for x in xs}
            assert query(rust, world, root / f"rust{i}.csv", expr) == rows, expr
            if args.jar:
                java = ["java", "-jar", args.jar.resolve()]
                result = query(java, world, root / f"java{i}.csv", expr)
                assert result == rows, (expr, rows ^ result)
                print(f"Java and Rust agree on {len(rows)} rows for {expr}")


if __name__ == "__main__":
    main()
