"""Build a 4,096-chunk selection/count benchmark from the FastAnvil 1.12 sample.

This only replicates terrain for read benchmarks. Other coordinates in the
sample are deliberately untouched. Never load the fixture as a playable save.
"""
import argparse
import hashlib
from pathlib import Path
import struct
import zlib

from validate_versions import BLOBS


def write_region(path, source, rx, rz, off_x, off_z):
    header = bytearray(8192)
    chunk = bytearray(source)
    with path.open("xb") as output:
        output.write(header)
        for i in range(1024):
            struct.pack_into(">i", chunk, off_x, rx * 32 + i % 32)
            struct.pack_into(">i", chunk, off_z, rz * 32 + i // 32)
            data = zlib.compress(chunk, 1)
            size = len(data) + 5
            sectors = (size + 4095) // 4096
            location = ((output.tell() // 4096) << 8) | sectors
            struct.pack_into(">I", header, 4 * i, location)
            struct.pack_into(">I", header, 4096 + 4 * i, 1700000000)
            output.write(struct.pack(">IB", len(data) + 1, 2))
            output.write(data)
            output.write(bytes(sectors * 4096 - size))
        output.seek(0)
        output.write(header)


def generate(chunk, output):
    source = chunk.read_bytes()
    digest = hashlib.sha1(f"blob {len(source)}\0".encode() + source).hexdigest()
    if digest != BLOBS["fastanvil/resources/1.12.chunk"]:
        raise ValueError("Expected the pinned FastAnvil 1.12 sample")
    # The pinned input has exactly one integer tag of each name.
    off_x = source.index(b"\x03\x00\x04xPos") + 7
    off_z = source.index(b"\x03\x00\x04zPos") + 7
    output.mkdir(parents=True)
    region = output / "region"
    region.mkdir()
    for rx in (-1, 0):
        for rz in (-1, 0):
            write_region(region / f"r.{rx}.{rz}.mca", source, rx, rz, off_x, off_z)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("chunk", type=Path, help="FastAnvil resources/1.12.chunk")
    parser.add_argument("output", type=Path, help="new directory for the generated regions")
    args = parser.parse_args()
    generate(args.chunk, args.output)


if __name__ == "__main__":
    main()
