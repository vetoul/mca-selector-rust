"""Check copies of MCWorldLib's sample save with an independent NBT reader.

Test input only, from MestreLion/mcworldlib (GPL v3). Pass its data/New World
folder. No game data is bundled. Only pinned region and entity files are read.
https://github.com/MestreLion/mcworldlib/tree/f9d8970049e4894487d5711a94c29e63eabefbbc/data/New%20World
"""

import argparse
from hashlib import sha1
from pathlib import Path
from tempfile import TemporaryDirectory

import nbtlib as nbt

from validate_anvil import parse, records
from validate_scripts import canonical, run

BLOBS = {
    "entities/r.-1.-1.mca": "3ec2a72df95e1a6833d472b9a0fbee0959ed3b71",
    "entities/r.-1.0.mca": "056765f91188cb37e87efb8f79d93cd386759759",
    "entities/r.-2.-1.mca": "768d82fa44c188ddeba53134534de948b561d45b",
    "entities/r.-2.0.mca": "f51aae37ff250b22f433eb162aeab965233e390e",
    "entities/r.0.-1.mca": "7e5ce526c56df967cb28ff94a8ba4ae4ab3f2ee7",
    "entities/r.0.0.mca": "0120c39dc29655d54eec24fc5f4ccd8ce9a305b9",
    "region/r.-1.-1.mca": "25012649785d75b9a9a38dba81bf666feb01a955",
    "region/r.-1.0.mca": "c6e03c2b59d63e38252f6242fef22bbad16de460",
    "region/r.-2.-1.mca": "87455a87b3400594020f764e6cdcd3a18069290a",
    "region/r.-2.0.mca": "23e4698f6e4e5cce29998bf7f3176e3492652aa9",
    "region/r.0.-1.mca": "0379c36bb0e7b8981766f5cb09e58e4e06a422f3",
    "region/r.0.0.mca": "db40ab947a924024dc2df43205f7c387514e7f57",
}


def sample(path, destination=None):
    for name, expected in BLOBS.items():
        raw = (path / name).read_bytes()
        assert sha1(f"blob {len(raw)}\0".encode() + raw).hexdigest() == expected, name
        if destination:
            out = destination / name
            out.parent.mkdir(parents=True, exist_ok=True)
            out.write_bytes(raw)


def slots(path, layer):
    result = {}
    for file in sorted((path / layer).glob("*.mca")):
        rx, rz = map(int, file.name.split(".")[1:3])
        for i, stamp, raw in records(file):
            coord = (rx * 32 + i % 32, rz * 32 + i // 32)
            assert coord not in result
            result[coord] = stamp, raw
    return result


def compare_filter(command, src, csv):
    expected = sorted(f"{x // 32};{z // 32};{x};{z}" for x, z in slots(src, "entities"))
    run(*command, "-m", "select", "-w", src, "-q", "#Entities > 0", "-o", csv,
        "--process-threads", "1")
    assert len(expected) == 201 and sorted(csv.read_text(encoding="utf-8").splitlines()) == expected
    print(csv.stem, "verified 201 entity-bearing chunks")


def compare_entities(src, out, dx, dz):
    before, after = slots(src, "entities"), slots(out, "entities")
    assert len(before) == len(after) == 201
    originals, copies = set(), set()
    count = 0
    for (x, z), (stamp, raw) in before.items():
        target = x + dx, z + dz
        saved, moved = after[target]
        assert saved == stamp
        a, b = parse(raw), parse(moved)
        assert tuple(a["Position"]) == (x, z) and a.root_name == b.root_name
        a["Position"] = nbt.IntArray(target)
        for old, new in zip(a["Entities"], b["Entities"], strict=True):
            originals.add(tuple(old["UUID"]))
            copies.add(tuple(new["UUID"]))
            assert type(new["UUID"]) == nbt.IntArray and len(new["UUID"]) == 4
            old["UUID"] = new["UUID"]
            for axis, index, delta in [("X", 0, dx * 16), ("Z", 2, dz * 16)]:
                old["Pos"][index] = nbt.Double(old["Pos"][index] + delta)
                for prefix in ("TravelPos", "TreasurePos", "HomePos"):
                    key = prefix + axis
                    if key in old:
                        old[key] = nbt.Int(old[key] + delta)
            count += 1
        assert canonical(a) == canonical(b), (x, z, "entity tags")
    assert count == len(originals) == len(copies) == 395
    assert copies.isdisjoint(originals)
    return copies


def compare_terrain(src, out, dx, dz):
    before, after = slots(src, "region"), slots(out, "region")
    assert len(before) == len(after) == 1967
    for (x, z), (stamp, raw) in before.items():
        saved, moved = after[x + dx, z + dz]
        assert saved == stamp
        if not (dx or dz):
            assert raw == moved
            continue
        a, b = parse(raw), parse(moved)
        assert a.root_name == b.root_name
        old, new = a["Level"], b["Level"]
        assert (old["xPos"], old["zPos"]) == (x, z)
        assert (new["xPos"], new["zPos"]) == (x + dx, z + dz)
        for key in ("Sections", "Biomes", "Heightmaps", "InhabitedTime", "LastUpdate", "Status"):
            assert canonical(old.get(key)) == canonical(new.get(key)), (x, z, key)


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("sample", type=Path)
    parser.add_argument("--jar", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory(prefix="mca-entities-") as tmp:
        root = Path(tmp)
        src, dst = root / "source", root / "destination"
        sample(args.sample, src)
        (dst / "region").mkdir(parents=True)
        compare_filter([args.exe.resolve()], src, root / "rust.csv")
        if args.jar:
            compare_filter(["java", "-jar", args.jar.resolve()], src, root / "java.csv")
        sample(src)
        ids = set()
        for dx, dz in [(0, 0), (35, -33)]:
            out = root / f"copy-{dx}"
            run(args.exe.resolve(), "-m", "import", "-w", dst, "--source-world", src,
                "--x-offset", str(dx), "--z-offset", str(dz), "-o", out)
            current = compare_entities(src, out, dx, dz)
            assert current.isdisjoint(ids)
            ids.update(current)
            compare_terrain(src, out, dx, dz)
            sample(src)
            assert not any((dst / "region").iterdir())
            print(f"Offset {dx}, {dz} verified 395 entities, 201 entity records and 1967 terrain chunks")
    sample(args.sample)


if __name__ == "__main__":
    main()
