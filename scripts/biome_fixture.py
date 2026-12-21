"""Generate 65,536 numeric biome grids to benchmark read-only filters.

Each region uses one 1.17-style template, with the coordinates set per chunk.
There is no terrain. Do not open this fixture in Minecraft.
"""
import argparse
import io
from pathlib import Path

import nbtlib as nbt

from legacy_fixture import write_region


def template(index):
    # Four equal groups have neither requested ID, only mountains, only
    # lukewarm ocean, or both. Alternate the width and height of the border.
    left = 3 if index & 1 else 1
    right = 45 if index & 2 else 7
    width = 1 + (index // 4) % 3
    height = 8 + index // 4
    cells = [left if x < width else right if y < height else 4
             for y in range(64) for _ in range(4) for x in range(4)]
    level = nbt.Compound(xPos=nbt.Int(0), zPos=nbt.Int(0), Status=nbt.String("full"),
                         Biomes=nbt.IntArray(cells))
    buffer = io.BytesIO()
    nbt.File(dict(DataVersion=nbt.Int(2730), Level=level)).write(buffer)
    return buffer.getvalue()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="new folder for the benchmark")
    args = parser.parse_args()
    args.output.mkdir(parents=True)
    region = args.output / "region"
    region.mkdir()
    for i in range(64):
        rx, rz = i % 8 - 4, i // 8 - 4
        data = template(i)
        x = data.index(b"\x03\x00\x04xPos") + 7
        z = data.index(b"\x03\x00\x04zPos") + 7
        write_region(region / f"r.{rx}.{rz}.mca", data, rx, rz, x, z)


if __name__ == "__main__":
    main()
