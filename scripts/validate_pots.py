"""Exercise pre-flattening flower pots using generated NBT and independent reads."""
import argparse
import io
from pathlib import Path
import struct
import subprocess
import tempfile

import nbtlib as nbt

from validate_anvil import REGION, parse, records
from validate_scripts import canonical, rows, run
from validate_versions import fixture


def plants():
    # Independent item families, covering the namespaced Item form and numeric Item.
    yield "flower_pot", "air", 0, 0
    for data, wood in enumerate("oak spruce birch jungle acacia dark_oak".split()):
        yield "potted_" + wood + "_sapling", "sapling", 6, data
    for data, flower in enumerate(("poppy blue_orchid allium azure_bluet red_tulip "
                                   "orange_tulip white_tulip pink_tulip oxeye_daisy").split()):
        yield "potted_" + flower, "red_flower", 38, data
    yield "potted_dandelion", "yellow_flower", 37, 0
    yield "potted_fern", "tallgrass", 31, 2
    yield "potted_dead_bush", "deadbush", 32, 0
    for name, block in [("cactus", 81), ("brown_mushroom", 39), ("red_mushroom", 40)]:
        yield "potted_" + name, name, block, 0


PLANTS = list(plants())
N = len(PLANTS)
SLOT = 2 * 256 + 4 * 16 + 3


def region(malformed=False, *, decorated=False):
    result = bytearray(8192)
    extra = [("unknown", "mod:plant", 0, 0), ("custom", "air", 0, 0),
             ("invalid", "red_flower", 38, 0)]
    for i, (name, item, numeric, data) in enumerate(PLANTS * 3 + extra):
        x, z = i % 32, i // 32
        old = N <= i < 2*N
        blocks = nbt.ByteArray([1] * 4096)
        blocks[SLOT] = -116  # 140
        bits = nbt.ByteArray([0] * 2048)
        bits[SLOT // 2] = 0x05 if not old else 0x15  # stale poppy metadata and an unrelated neighbor
        section = nbt.Compound(Y=nbt.Byte(3), Blocks=blocks, Data=bits)
        if 2*N <= i < 3*N:
            section["Add"] = nbt.ByteArray([0] * 2048)
            section["Add"][SLOT // 2] = 16
        entity = nbt.Compound(
            id=nbt.String("FlowerPot" if old else "minecraft:flower_pot"),
            x=nbt.Int(x*16 + 3), y=nbt.Int(50), z=nbt.Int(z*16 + 4),
            Item=nbt.Int(numeric) if old else nbt.String(item if ":" in item else "minecraft:" + item),
            Data=nbt.Int(data))
        if name == "custom":
            entity["id"] = nbt.String("mod:planter")
        if name == "invalid":
            entity["Data"] = nbt.Float(0.75)
        neighbor = nbt.Compound(id=nbt.String("mod:test"), x=nbt.Int(x*16 + 2),
                                y=nbt.Int(50), z=nbt.Int(z*16 + 4), value=nbt.Long(17))
        tiles = [neighbor, entity]
        if decorated and i < 2*N:
            # Preserve private data, empty list types, and the record's position.
            entity["CustomName"] = nbt.String("Planter " + str(i))
            entity["Extra"] = nbt.Compound(seed=nbt.Long(10**15 + i), names=nbt.List[nbt.String]())
            entity["Data"] = (nbt.Byte, nbt.Short, nbt.Int, nbt.Long)[i % 4](data)
            if old:
                entity["Item"] = (nbt.Short, nbt.Int, nbt.Long, nbt.Byte)[i % 4](numeric)
            if i % 2 == 0:
                tiles.reverse()
        if malformed and i == N:
            tiles.append(entity)
        level = nbt.Compound(xPos=nbt.Int(x), zPos=nbt.Int(z), Sections=nbt.List([section]),
                             TileEntities=nbt.List(tiles), HeightMap=nbt.IntArray([64]*256))
        buf = io.BytesIO()
        tree = nbt.File({"Level": level})
        if not old:
            tree["DataVersion"] = nbt.Int(1343)
        tree.write(buf)
        slot = fixture(buf.getvalue(), x, z)
        assert len(slot) == 12288
        struct.pack_into(">I", result, 4*i, ((2+i) << 8) + 1)
        struct.pack_into(">I", result, 4096 + 4*i, 1700000000 + i)
        result.extend(slot[8192:])
    return result


def main(exe, root):
    world = root / "source"
    (world / REGION).parent.mkdir(parents=True)
    source = region()
    (world / REGION).write_bytes(source)
    cmd = [exe, "-w", world]
    for i, (name, *_) in enumerate(PLANTS):
        csv = root / f"{i}.csv"
        run(*cmd, "-m", "select", "-q", "Palette contains " + name, "-o", csv)
        assert rows(csv) == {i, i + N}, (name, rows(csv))
        value = subprocess.check_output([*cmd, "-m", "sum", "--overlay-type", "#Blocks",
                                         "--overlay-data", name], timeout=60)
        assert int(value) == 2, (name, value)
    print(f"Verified filters and counts for {N} different pots")
    # Move all plants forward one position. This includes filling and emptying,
    # stale nonzero metadata and changes where the nibble remains zero.
    def edit(shift, folder):
        rules = ",".join(p[0] + "=" + PLANTS[(i+shift) % N][0] for i, p in enumerate(PLANTS))
        return [*cmd, "-m", "change", "--fields", f'ReplaceBlocks="{rules}"', "-o", root / folder]

    run(*edit(0, "same"))
    assert list(records(world / REGION)) == list(records(root / "same" / REGION))
    run(*edit(1, "rotated"))
    for old, new in zip(records(world / REGION), records(root / "rotated" / REGION), strict=True):
        assert old[:2] == new[:2]
        i = old[0]
        if i >= 2*N:
            assert old == new, i
            continue
        _, item, number, data = PLANTS[(i+1) % N]
        before, after = parse(old[2]), parse(new[2])
        level = before["Level"]
        section, = level["Sections"]
        section["Data"] = section["Data"].copy()
        section["Data"][SLOT // 2] = 5
        neighbor, pot = level["TileEntities"]
        pot["Item"] = nbt.Int(number) if i >= N else nbt.String("minecraft:" + item)
        pot["Data"] = nbt.Int(data)
        actual = after["Level"]
        assert canonical(actual["TileEntities"]) == canonical(nbt.List([neighbor, pot])), i
        assert canonical(actual["Sections"]) == canonical(level["Sections"]), i
        assert before.get("DataVersion") == after.get("DataVersion")
    print(f"Verified {2*N} replacements, {N} extended IDs, custom tiles, invalid data and neighboring metadata")
    assert (world / REGION).read_bytes() == source

    decorated = region(decorated=True)
    (world / REGION).write_bytes(decorated)
    run(*edit(1, "decorated"))
    output = root / "decorated" / REGION
    for old, new in zip(records(world / REGION), records(output), strict=True):
        assert old[:2] == new[:2]
        i = old[0]
        if i >= 2*N:
            assert old == new, i
            continue
        expected = parse(old[2])["Level"]["TileEntities"]
        pot = expected[i % 2]
        _, item, number, damage = PLANTS[(i+1) % N]
        pot["Item"] = type(pot["Item"])(number if i >= N else "minecraft:" + item)
        pot["Data"] = type(pot["Data"])(damage)
        actual = parse(new[2])["Level"]["TileEntities"]
        assert canonical(actual) == canonical(expected), (i, actual, expected)
    assert (world / REGION).read_bytes() == decorated
    print(f"Verified {2*N} decorated pots with intact tag widths, order and custom fields")

    bad = region(malformed=True)
    (world / REGION).write_bytes(bad)
    result = subprocess.run(edit(1, "bad"), capture_output=True, timeout=60)
    assert result.returncode and b"duplicate flower pot" in result.stderr, result.stderr
    assert (world / REGION).read_bytes() == bad and not (root / "bad").exists()
    print("Rejected duplicate records without publishing a partial edit")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Enable assertions for validation")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    with tempfile.TemporaryDirectory() as temp:
        main(parser.parse_args().exe, Path(temp))
