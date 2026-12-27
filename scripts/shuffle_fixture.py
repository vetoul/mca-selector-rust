"""Copy a dense generated fixture into a fresh folder with scrambled sector order.

Use with mca-selector-cli -m fixture --side 12 -o Bench. Scratch data only.
Requires standard Python 3.10 or newer. Never rewrites source files.
"""
from pathlib import Path
import argparse
import random
import struct

SECTOR = 4096


def permute(data, rng, gap=0):
    # The fixture generator writes every slot in logical order, one sector each.
    if len(data) != 1026 * SECTOR:
        raise ValueError("expected a dense 1,024-chunk fixture")
    order = list(range(1024))
    rng.shuffle(order)
    # Keep the permutation identical across runs with and without gaps.
    # Simulate abandoned storage between the 128 groups of eight chunks.
    dest = bytearray(len(data) + 127 * gap * SECTOR)
    dest[SECTOR:2 * SECTOR] = data[SECTOR:2 * SECTOR]
    for index, slot in enumerate(order):
        physical = 2 + index + (index // 8) * gap
        loc, = struct.unpack_from(">I", data, slot * 4)
        start = (slot + 2) * SECTOR
        if loc != ((slot + 2) << 8) | 1 or data[start + 4] != 2:
            raise ValueError("expected sequential, zlib-compressed fixture chunks")
        struct.pack_into(">I", dest, slot * 4, physical << 8 | 1)
        dest[physical * SECTOR:(physical + 1) * SECTOR] = data[start:start + SECTOR]
    return dest


def verify(before, after):
    assert before[SECTOR:2 * SECTOR] == after[SECTOR:2 * SECTOR]
    for slot in range(1024):
        loc, = struct.unpack_from(">I", after, slot * 4)
        start = (slot + 2) * SECTOR
        end = (loc >> 8) * SECTOR
        assert loc & 255 == 1
        assert before[start:start + SECTOR] == after[end:end + SECTOR]


def main():
    if not __debug__:
        raise RuntimeError("Verification requires assertions")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("fixture", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--gap-sectors", type=int, default=0,
                        help="Leave 0 to 56 unused 4 KiB sectors between groups of eight chunks")
    args = parser.parse_args()
    if not 0 <= args.gap_sectors <= 56:
        parser.error("--gap-sectors must be between 0 and 56")
    if args.output.resolve().is_relative_to(args.fixture.resolve()):
        parser.error("choose an output outside the fixture")
    files = sorted((args.fixture / "region").glob("r.*.*.mca"))
    if not files:
        parser.error("no fixture regions")
    metadata = (args.fixture / "level.dat").read_bytes()
    args.output.mkdir()
    target = args.output / "region"
    target.mkdir()
    rng = random.Random(12345)
    with (args.output / "level.dat").open("xb") as out:
        out.write(metadata)
    for path in files:
        before = path.read_bytes()
        file = target / path.name
        with file.open("xb") as out:
            out.write(permute(before, rng, args.gap_sectors))
        verify(before, file.read_bytes())
    print(f"Verified every sector and timestamp across {len(files)} regions")


if __name__ == "__main__":
    main()
