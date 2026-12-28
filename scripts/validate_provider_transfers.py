"""Verify round-trip offset imports of the pinned PrismarineJS samples.

Use the same test/fixtures directory as validate_provider.py. Never invoke
an editor on those files directly. Only copies in a temporary folder are used.
"""
import argparse
from collections import Counter
import hashlib
import math
from pathlib import Path
import struct
from tempfile import TemporaryDirectory

from benchmark_scripts import snapshot
from validate_anvil import parse, records
from validate_provider import SAMPLES
from validate_scripts import canonical, run


def chunks(world):
    result = {}
    for path in (world / "region").glob("*.mca"):
        rx, rz = map(int, path.name.split(".")[1:3])
        for slot, timestamp, raw in records(path):
            pos = rx * 32 + slot % 32, rz * 32 + slot // 32
            assert pos not in result, pos
            result[pos] = timestamp, raw
    return result


def move(exe, base, source, output, dx, dz):
    before, marker = snapshot(source), snapshot(base)
    run(exe, "-m", "import", "-w", base, "--source-world", source,
        "--x-offset", str(dx), "--z-offset", str(dz), "-o", output)
    assert snapshot(source) == before and snapshot(base) == marker


def offset(tag, dx, dz, x="x", z="z"):
    for key, delta in ((x, dx), (z, dz)):
        if key in tag:
            tag[key] = type(tag[key])(int(tag[key]) + delta)


def structures(tags, dx, dz, counts):
    refs = tags.get("References", {})
    for key, links in refs.items():
        moved = []
        for value in links:
            x, z = struct.unpack("<ii", struct.pack("<q", int(value)))
            moved.extend(struct.unpack("<q", struct.pack("<ii", x + dx, z + dz)))
        refs[key] = type(links)(moved)
        counts["references"] += len(moved)

    def translated(box):
        counts["boxes"] += 1
        delta = (dx * 16, 0, dz * 16) * 2
        return type(box)([int(v) + d for v, d in zip(box, delta, strict=True)])

    for start in tags.get("Starts", tags.get("starts", {})).values():
        if start.get("id") == "INVALID":
            continue
        counts["starts"] += 1
        offset(start, dx, dz, "ChunkX", "ChunkZ")
        for piece in [start, *start.get("Children", ())]:
            if "BB" in piece:
                piece["BB"] = translated(piece["BB"])
            for i, box in enumerate(piece.get("Entrances", ())):
                piece["Entrances"][i] = translated(box)
            offset(piece, dx * 16, dz * 16, "TPX", "TPZ")
            offset(piece, dx * 16, dz * 16, "PosX", "PosZ")
            for junction in piece.get("junctions", ()):
                offset(junction, dx * 16, dz * 16, "source_x", "source_z")
                counts["junctions"] += 1


def position(old, new, x, z):
    # Two floating-point additions need not cancel exactly on the return trip.
    for i, delta in ((0, x), (2, z)):
        expected = float(old["Pos"][i]) + delta
        actual = new["Pos"][i]
        assert type(old["Pos"][i]) is type(actual)
        assert math.isclose(expected, actual, abs_tol=1e-9, rel_tol=0), (expected, actual)
        old["Pos"][i] = actual


def identity(mob):
    if "UUID" in mob:
        return struct.pack(">4i", *mob["UUID"])
    return struct.pack(">qq", mob["UUIDMost"], mob["UUIDLeast"])


def compare(source, output, dx, dz):
    before, after = chunks(source), chunks(output)
    assert set(after) == {(x + dx, z + dz) for x, z in before}
    counts = Counter()
    original, fresh = set(), set()
    for (x, z), (stamp, raw) in before.items():
        timestamp, moved = after[x + dx, z + dz]
        assert timestamp == stamp, (x, z)
        expected, actual = parse(raw), parse(moved)
        assert expected.root_name == actual.root_name
        old = expected.get("Level", expected)
        new = actual.get("Level", actual)
        assert (old["xPos"], old["zPos"]) == (x, z)
        offset(old, dx, dz, "xPos", "zPos")
        for key in ("Structures", "structures"):
            if key in old:
                structures(old[key], dx, dz, counts)
        for key in ("TileTicks", "LiquidTicks", "block_ticks", "fluid_ticks"):
            for tick in old.get(key, ()):
                offset(tick, dx * 16, dz * 16)
                counts["ticks"] += 1
        for key in ("TileEntities", "block_entities"):
            for tile, updated in zip(old.get(key, ()), new.get(key, ()), strict=True):
                offset(tile, dx * 16, dz * 16)
                counts["block entities"] += 1
                if tile["id"] in ("MobSpawner", "minecraft:mob_spawner"):
                    counts["spawners"] += 1
                for bee, occupant in zip(tile.get("Bees", ()), updated.get("Bees", ()), strict=True):
                    if "Pos" in bee["EntityData"]:
                        position(bee["EntityData"], occupant["EntityData"], dx * 16, dz * 16)
                        counts["stored bee positions"] += 1
                    counts["hive occupants"] += 1
        for key in ("Entities", "entities"):
            for mob, updated in zip(old.get(key, ()), new.get(key, ()), strict=True):
                fields = ("UUID",) if "UUID" in mob else ("UUIDMost", "UUIDLeast")
                original.add(identity(mob))
                fresh.add(identity(updated))
                for field in fields:
                    assert type(mob[field]) is type(updated[field])
                    mob[field] = updated[field]
                position(mob, updated, dx * 16, dz * 16)
                if mob["id"] == "minecraft:dolphin":
                    offset(mob, dx * 16, dz * 16, "TreasurePosX", "TreasurePosZ")
                    counts["dolphins"] += 1
                counts["mobs"] += 1
        assert canonical(expected) == canonical(actual), (x, z)
        counts["chunks"] += 1
    assert len(original) == len(fresh) == counts["mobs"] and original.isdisjoint(fresh)
    return counts, fresh


def check(exe, sample, expected):
    data = sample.read_bytes()
    assert hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest() == expected, sample
    with TemporaryDirectory(prefix="transfer-") as tmp:
        base, src, dst, back = (Path(tmp) / name for name in ("base", "source", "out", "back"))
        (base / "region").mkdir(parents=True)
        (base / "region/r.111.111.mca").write_bytes(bytes(8192))
        (src / "region").mkdir(parents=True)
        (src / "region" / sample.name).write_bytes(data)
        move(exe, base, src, dst, 33, -35)
        first, copied = compare(src, dst, 33, -35)
        move(exe, base, dst, back, -33, 35)
        restored, returned = compare(src, back, 0, 0)
        assert first == restored and returned.isdisjoint(copied)
        assert (src / "region" / sample.name).read_bytes() == data
    assert sample.read_bytes() == data
    return first


def main():
    if not __debug__:
        raise RuntimeError("Enable assertions")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("fixtures", type=Path)
    args = parser.parse_args()
    totals = Counter()
    for version, (blob, _) in SAMPLES.items():
        sample, = (args.fixtures / version).glob("*.mca")
        counts = check(args.exe.resolve(strict=True), sample, blob)
        totals.update(counts)
        print(version, dict(counts), flush=True)
    assert totals["chunks"] == 2903 and totals["mobs"] == 917 and totals["spawners"] == 23
    print("Verified outward transfers and returns", dict(totals))


if __name__ == "__main__":
    main()
