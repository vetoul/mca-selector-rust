"""Check old IDs against three release registries extracted by misode/mcmeta.

Supply a directory with the three named JSON files from worldgen/biome/data.json
at the corresponding *-registries tags. No external world is read or edited.
"""
import argparse
import hashlib
import io
import json
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

import nbtlib as nbt

from validate_anvil import REGION, parse, records
from validate_scripts import canonical, run
from validate_versions import fixture

VERSIONS = (
    (2860, "1.18", "ece89f8466db4d7f44c586b1c927d828d96d257d"),
    (3337, "1.19.4", "ca32f90fd328c25a071592efa1f1d29985d838cd"),
    (4189, "1.21.4", "a46ca28d90d4accfe8acf1a77012fc25db2e1ef2"),
)


def create(world, source):
    registries = {}
    data = bytearray(8192)
    for x, (version, tag, digest) in enumerate(VERSIONS):
        raw = (source / (tag + "-registries.json")).read_bytes().replace(b"\r\n", b"\n")
        assert hashlib.sha1(f"blob {len(raw)}\0".encode() + raw).hexdigest() == digest, tag
        registries[x] = set(json.loads(raw))
        section = nbt.Compound(Y=nbt.Byte(-4), biomes=nbt.Compound(
            palette=nbt.List[nbt.String]([nbt.String("minecraft:plains")])
        ), other=nbt.ByteArray([1, 2, 3]))
        f = nbt.File(dict(DataVersion=nbt.Int(version), sections=nbt.List([section]),
                          xPos=nbt.Int(x), zPos=nbt.Int(0), Status=nbt.String("minecraft:full")))
        encoded = io.BytesIO()
        f.write(encoded)
        chunk = fixture(encoded.getvalue(), x, 0)
        assert len(chunk) == 12288
        struct.pack_into(">I", data, x * 4, ((x + 2) << 8) | 1)
        struct.pack_into(">I", data, 4096 + x * 4, 1700000000 + x)
        data.extend(chunk[8192:])
    (world / REGION).parent.mkdir(parents=True)
    (world / REGION).write_bytes(data)
    return registries


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("registries", type=Path)
    parser.add_argument("--jar", type=Path)
    args = parser.parse_args()
    rows = (Path(__file__).resolve().parents[1] / "rust/data/legacy.txt").read_text().splitlines()
    ids = {int(row.split()[2]) for row in rows if row.startswith("M ")}
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        world = base / "input"
        registries = create(world, args.registries)
        original = (world / REGION).read_bytes()
        seen = set()
        for number in sorted(ids):
            out = base / f"result{number}"
            command = [args.exe, "-m", "change", "-w", world, "--fields", f"Biome={number}", "-o", out]
            if number in (-1, 47):
                result = subprocess.run(command, timeout=30, capture_output=True)
                assert result.returncode and b"No biome name" in result.stderr and not out.exists()
                continue
            run(*command)
            for before, after in zip(records(world / REGION), records(out / REGION), strict=True):
                i = before[0]
                assert before[:2] == after[:2]
                expected = parse(before[2])
                actual = parse(after[2])
                name, = actual["sections"][0]["biomes"]["palette"]
                assert name.startswith("minecraft:") and name[10:] in registries[i], (number, name)
                expected["sections"][0]["biomes"]["palette"][0] = nbt.String(name)
                assert canonical(actual) == canonical(expected)
                seen.add((number, i))
            csv = base / f"check{number}.csv"
            run(args.exe, "-m", "select", "-w", out, "-q", f"Biome = {number}", "-o", csv)
            assert sorted(csv.read_text().splitlines()) == [f"0;0;{i};0" for i in registries]
        assert len(seen) == (len(ids) - 2) * len(registries)
        print(f"Verified {len(seen)} versioned biome writes and selections and two rejected IDs")
        if args.jar:
            java = base / "java"
            shutil.copytree(world, java)
            run("java", "-jar", args.jar, "-m", "change", "-w", java, "--fields", "Biome=3")
            for label, path in [("Rust", base / "result3"), ("Java", java)]:
                names = [str(parse(r)["sections"][0]["biomes"]["palette"][0])
                         for _, _, r in records(path / REGION)]
                print(label, "Biome=3", names)
        assert original == (world / REGION).read_bytes()


if __name__ == "__main__":
    main()
