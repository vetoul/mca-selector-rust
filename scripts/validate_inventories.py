"""Check inventory preservation on generated numeric, classic and modern chunks."""

import argparse
import io
from pathlib import Path
import tempfile

import nbtlib as n

from validate_anvil import REGION, parse, records
from validate_scripts import canonical, run
from validate_versions import fixture


def chest_chunk(version):
    """A chest with a non-default facing and a typed empty list in its payload."""
    items = n.List[n.Compound]([
        n.Compound(id=n.String("minecraft:diamond"), Count=n.Byte(37), Slot=n.Byte(0))
    ])
    chest = n.Compound(id=n.String("minecraft:chest"), x=n.Int(0), y=n.Int(0), z=n.Int(0),
                       Items=items, history=n.List[n.Long](), label=n.String("世界"))
    section = n.Compound(Y=n.Byte(0))
    if version == 1343:
        section.update(Blocks=n.ByteArray([54] + [0] * 4095), Data=n.ByteArray([5] + [0] * 2047))
    else:
        props = n.Compound(facing=n.String("east"), waterlogged=n.String("false"), type=n.String("single"))
        state = n.Compound(Name=n.String("minecraft:chest"), Properties=props)
        palette = n.List[n.Compound]([n.Compound(Name=n.String("minecraft:air")), state])
        data = n.LongArray([1] + [0] * 255)
        if version < 2800:
            section.update(Palette=palette, BlockStates=data)
        else:
            section["block_states"] = n.Compound(palette=palette, data=data)
    body = n.Compound(xPos=n.Int(0), zPos=n.Int(0), Status=n.String("full"))
    body["Sections" if version < 2800 else "sections"] = n.List[n.Compound]([section])
    body["TileEntities" if version < 2800 else "block_entities"] = n.List[n.Compound]([chest])
    doc = n.File({"Level": body} if version < 2800 else body)
    doc["DataVersion"] = n.Int(version)
    buf = io.BytesIO()
    doc.write(buf)
    return bytes(fixture(buf.getvalue(), 0, 0))


def inspect(record):
    root = parse(record)
    body = root.get("Level", root)
    section, = body.get("Sections", body.get("sections"))
    if "Blocks" in section:
        assert section["Blocks"][0] == 54
        facing = {5: "east", 4: "west"}[int(section["Data"][0]) & 15]
    else:
        states = section.get("block_states", section)
        index = int(states.get("BlockStates", states.get("data"))[0]) & 15
        state = states.get("Palette", states.get("palette"))[index]
        assert state["Name"] == "minecraft:chest"
        facing = str(state["Properties"]["facing"])
    chest, = body.get("TileEntities", body.get("block_entities"))
    return facing, chest


def verify(exe, root, version):
    world = root / "source"
    (world / REGION).parent.mkdir(parents=True)
    original = chest_chunk(version)
    (world / REGION).write_bytes(original)
    before, = records(world / REGION)
    facing, chest = inspect(before[2])
    assert facing == "east" and int(chest["Items"][0]["Count"]) == 37

    def change(label, target):
        destination = root / label
        run(exe, "-m", "change", "-w", world, "-o", destination,
            "--fields", f'ReplaceBlocks="chest={target}"')
        result, = records(destination / REGION)
        assert result[:2] == before[:2]
        assert (world / REGION).read_bytes() == original
        return result

    assert change("identical", "minecraft:chest") == before
    if version != 1343:
        rule = "{Name:'minecraft:chest',Properties:{facing:'west',type:'single',waterlogged:'false'}}"
        facing, turned = inspect(change("turned", rule)[2])
        assert facing == "west"
        assert canonical(turned) == canonical(chest)
        assert turned["history"].subtype == n.Long
    facing, empty = inspect(change("new entity", "chest;{id:'minecraft:chest',CustomName:'Empty'}")[2])
    assert facing == "east" and "Items" not in empty and empty["CustomName"] == "Empty"
    print(f"DataVersion {version} verified chest facing, contents and explicit replacement")


def verify_furnaces(exe, root):
    """Exercise both numeric IDs, four facings, modded lookalikes and explicit resets."""
    world = root / "source"
    (world / REGION).parent.mkdir(parents=True)
    blocks = [61] * 4 + [62] * 4
    entities = n.List[n.Compound]()
    for x in range(16):
        item = n.Compound(id=n.String("minecraft:iron_ore"), Count=n.Byte(x + 1), Slot=n.Byte(0))
        entities.append(n.Compound(id=n.String("minecraft:furnace"), x=n.Int(x), y=n.Int(0), z=n.Int(0),
                                   Items=n.List[n.Compound]([item]), BurnTime=n.Short(120 + x),
                                   CookTime=n.Short(x), history=n.List[n.Int]()))
    # Cover modded IDs with stone so height repair can resolve every column.
    roof = [0] * 240 + [1] * 16 + [0] * 3824
    section = n.Compound(Y=n.Byte(0), Blocks=n.ByteArray(blocks * 2 + roof),
                         Data=n.ByteArray([0x32, 0x54] * 4 + [0] * 2040),
                         Add=n.ByteArray([0] * 4 + [17] * 4 + [0] * 2040))
    body = n.Compound(xPos=n.Int(0), zPos=n.Int(0), Sections=n.List([section]), TileEntities=entities)
    buf = io.BytesIO()
    n.File({"Level": body, "DataVersion": n.Int(1343)}).write(buf)
    source = bytes(fixture(buf.getvalue(), 0, 0))
    (world / REGION).write_bytes(source)
    before, = records(world / REGION)
    for label, rule in (("lit", "furnace=furnace_on"), ("generic", "furnace_on=furnace"),
                        ("template", "furnace=furnace_on;{id:'minecraft:furnace',CustomName:'New'}")):
        dst = root / label
        run(exe, "-m", "change", "-w", world, "-o", dst, "--fields", f'ReplaceBlocks="{rule}"')
        after, = records(dst / REGION)
        assert (world / REGION).read_bytes() == source and before[:2] == after[:2]
        if label == "generic":
            assert after == before
            continue
        output = parse(after[2])["Level"]
        result, = output["Sections"]
        assert bytes(result["Blocks"]) == bytes([62] * 8 + blocks + roof)
        for name in ("Data", "Add"):
            assert bytes(result[name]) == bytes(section[name])
        assert len(output["TileEntities"]) == 16
        for x, tile in enumerate(sorted(output["TileEntities"], key=lambda t: t["x"])):
            assert tile["x"] == x
            if label == "template" and x < 8:
                assert tile["CustomName"] == "New" and "Items" not in tile
            else:
                assert canonical(tile) == canonical(entities[x])
                assert tile["history"].subtype == n.Int
    print("Verified furnace inventories, cook times, facings, Add controls and explicit replacements")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        for version in (1343, 2230, 2730, 3465):
            verify(args.exe.resolve(), Path(tmp) / str(version), version)
        verify_furnaces(args.exe.resolve(), Path(tmp) / "furnaces")
