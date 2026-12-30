"""Replicate the pinned FastAnvil 1.19.4 sample for read-only filter tests.

Only chunk coordinates are moved. Never load this fixture as a playable save.
Optional input directories contain CSVs from benchmark.ps1.
"""
import argparse
import hashlib
import io
from pathlib import Path
import struct
import zlib

import nbtlib as nbt

from validate_anvil import SHA256, parse, records


def read_sample(path):
    if hashlib.sha256(path.read_bytes()).hexdigest() != SHA256:
        raise ValueError("Expected the pinned FastAnvil 1.19.4 region")
    sample = [(i, timestamp, parse(raw)) for i, timestamp, raw in records(path)]
    assert len(sample) == 676
    return sample


def write_region(path, rx, rz, sample):
    header = bytearray(8192)
    with path.open("xb") as out:
        out.write(header)
        for i, stamp, root in sample:
            body = root.get("Level", root)
            body["xPos"] = nbt.Int(rx * 32 + i % 32)
            body["zPos"] = nbt.Int(rz * 32 + i // 32)
            buf = io.BytesIO()
            root.write(buf)
            payload = b"\x02" + zlib.compress(buf.getvalue(), 1)
            record = struct.pack(">I", len(payload)) + payload
            sectors = (len(record) + 4095) // 4096
            sector = out.tell() // 4096
            struct.pack_into(">I", header, i * 4, (sector << 8) | sectors)
            header[4096 + i * 4:4100 + i * 4] = stamp
            out.write(record.ljust(sectors * 4096, b"\0"))
        out.seek(0)
        out.write(header)


def regions():
    for rx in range(-2, 2):
        for rz in range(-2, 2):
            yield rx, rz


def expected_rows(sample):
    result = {k: set() for k in ("lichen", "caves", "both")}
    for slot, _, root in sample:
        lichen = any(entry["Name"] == "minecraft:glow_lichen" for section in root["sections"]
                     for entry in section.get("block_states", {}).get("palette", []))
        caves = any("minecraft:lush_caves" in section.get("biomes", {}).get("palette", [])
                    for section in root["sections"])
        for rx, rz in regions():
            row = f"{rx};{rz};{rx * 32 + slot % 32};{rz * 32 + slot // 32}"
            if lichen:
                result["lichen"].add(row)
            if caves:
                result["caves"].add(row)
            if lichen and caves:
                result["both"].add(row)
    return result


def main():
    if not __debug__:
        raise RuntimeError("Enable assertions for validation")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("region", type=Path)
    parser.add_argument("--output", type=Path, help="new world directory")
    for case in ("lichen", "caves", "both"):
        parser.add_argument("--" + case, type=Path, help="benchmark directory to check")
    args = parser.parse_args()
    sample = read_sample(args.region)
    if args.output:
        args.output.mkdir(parents=True)
        folder = args.output / "region"
        folder.mkdir()
        for rx, rz in regions():
            write_region(folder / f"r.{rx}.{rz}.mca", rx, rz, sample)
    for case, expected in expected_rows(sample).items():
        print(case, len(expected), "matches")
        if path := getattr(args, case):
            for program in ("Baseline", "Rust", "Java"):
                for run in range(7):
                    csv = path / f"{program}-{run}.csv"
                    rows = csv.read_text(encoding="utf-8").splitlines()
                    assert len(rows) == len(expected) and set(rows) == expected, csv
            print("Verified all 21 CSVs for", case)


if __name__ == "__main__":
    main()
