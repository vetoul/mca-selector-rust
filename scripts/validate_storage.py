"""Exercise storage material swaps on disposable regions with real block entity layouts."""

import argparse
import io
from pathlib import Path
from tempfile import TemporaryDirectory

import nbtlib as n

from validate_anvil import REGION, parse, records
from validate_inventories import container
from validate_scripts import canonical, run
from validate_versions import fixture


VERSIONS = (1976, 2230, 2730, 3465, 4189, 4554, 5141)
FURNACES = ["furnace", "blast_furnace", "smoker"]
HIVES = ["bee_nest", "beehive"]
FIRES = ["campfire", "soul_campfire"]
BRUSHABLE = ["suspicious_sand", "suspicious_gravel"]
COPPER = [wax + age + "copper" for age in ("", "exposed_", "weathered_", "oxidized_")
          for wax in ("", "waxed_")]
CHESTS = ["chest", "trapped_chest"] + [c + "_chest" for c in COPPER]
STATUES = [c + "_golem_statue" for c in COPPER]
WOODS = "oak birch spruce jungle acacia dark_oak mangrove cherry pale_oak bamboo crimson warped".split()


def families(version):
    yield FURNACES
    if version >= 2230:
        yield HIVES
    if version >= 2730:
        yield FIRES
    if version >= 3465:
        yield BRUSHABLE
    if version >= 4554:
        yield CHESTS
        yield STATUES
        woods = WOODS + (["poplar"] if version >= 5141 else [])
        yield [wood + "_shelf" for wood in woods]


def entity_id(block):
    if block in CHESTS:
        return "trapped_chest" if block == "trapped_chest" else "chest"
    if block in STATUES:
        return "copper_golem_statue"
    if block in HIVES:
        return "beehive"
    if block in FIRES:
        return "campfire"
    if block in BRUSHABLE:
        return "brushable_block"
    if block.endswith("_shelf"):
        return "shelf"
    assert block in FURNACES
    return block


def entity(version, pos, block):
    kind = entity_id(block)
    tile = container(version, pos, "minecraft:" + kind)
    if kind in FURNACES:
        if version < 4189:
            tile.update(BurnTime=n.Short(42), CookTime=n.Short(13), CookTimeTotal=n.Short(200))
        else:
            tile.update(lit_time_remaining=n.Int(42), lit_total_time=n.Int(80),
                        cooking_time_spent=n.Int(13), cooking_total_time=n.Int(200))
    elif kind == "campfire":
        tile.update(CookingTimes=n.IntArray([0, 0, 14, 0]), CookingTotalTimes=n.IntArray([0, 0, 600, 0]))
    elif kind == "brushable_block":
        item = tile.pop("Items")[0]
        del item["Slot"]
        if pos[0] % 4 == 0:
            tile["item"] = item
        else:
            tile.update(LootTable=n.String("minecraft:archaeology/desert_pyramid"),
                        LootTableSeed=n.Long(2**33 + pos[0]))
    elif kind == "beehive":
        del tile["Items"]
        bee = n.Compound(id=n.String("minecraft:bee"), HasNectar=n.Byte(1))
        if version < 3837:
            tile["Bees"] = n.List([n.Compound(EntityData=bee, TicksInHive=n.Int(30),
                                             MinOccupationTicks=n.Int(600))])
        else:
            tile["bees"] = n.List([n.Compound(entity_data=bee, ticks_in_hive=n.Int(30),
                                             min_ticks_in_hive=n.Int(600))])
    elif kind == "copper_golem_statue":
        del tile["Items"]
        tile["components"] = n.Compound({"minecraft:custom_data": n.Compound(mark=n.Int(pos[0]))})
    elif kind == "shelf":
        tile["align_items_to_bottom"] = n.Byte(1)
    return tile


def placements(block):
    # Each chest row includes a north-facing pair with distinct inventories.
    for i, facing in enumerate(("north", "south", "east", "west")):
        props = dict(facing=facing)
        x = 2 * i
        wet = "true" if i % 2 else "false"
        if block in CHESTS:
            props.update(type=("left", "right", "single", "single")[i], waterlogged=wet)
            if i < 2:
                x = i
                props.update(facing="north", waterlogged="true")
        elif block in STATUES:
            props.update(copper_golem_pose=("standing", "sitting", "running", "star")[i], waterlogged=wet)
        elif block in FURNACES:
            props.update(lit="true")
        elif block in FIRES:
            props.update(lit="true", signal_fire=wet, waterlogged="false")
        elif block in HIVES:
            props.update(honey_level=str(2 + i))
        elif block in BRUSHABLE:
            props = dict(dusted=str(i))
        else:
            props.update(powered="true", side_chain=("left", "center", "right", "unconnected")[i],
                         waterlogged=wet)
        yield x, props


def updates(states):
    ticks = n.List[n.Compound]()
    for (x, y, z), (name, _) in states.items():
        if name.removeprefix("minecraft:") in BRUSHABLE:
            ticks.append(n.Compound(x=n.Int(x), y=n.Int(y), z=n.Int(z), i=n.String(name),
                                    t=n.Int(2 + x), p=n.Int(x // 2 - 1)))
    return ticks


def storage(version):
    """Emit three rows per section, always using four bits per palette index."""
    rules, before, after = {}, {}, {}
    for names in families(version):
        rules.update(zip(names, names[1:] + names[:1], strict=True))
    sections, tiles = n.List[n.Compound](), n.List[n.Compound]()
    names = list(rules)
    modern = version >= 5141
    for level, start in enumerate(range(0, len(names), 3)):
        air = n.Compound({"" if modern else "Name": n.String("minecraft:air")})
        palette = n.List([air])
        data = [0] * 256
        for row, name in enumerate(names[start:start + 3]):
            z = 4 * row
            for x, props in placements(name):
                pos = x, 16 * level, z
                before[pos] = "minecraft:" + name, props
                after[pos] = "minecraft:" + rules[name], props
                attrs = n.Compound({k: n.String(v) for k, v in props.items()})
                key = n.String(before[pos][0])
                data[z] |= len(palette) << (4 * x)
                palette.append(n.Compound(id=key, properties=attrs) if modern
                               else n.Compound(Name=key, Properties=attrs))
                tiles.append(entity(version, pos, name))
        section = n.Compound(Y=n.Byte(level))
        if version < 2800:
            section.update(Palette=palette, BlockStates=n.LongArray(data))
        else:
            section["block_states"] = n.Compound(palette=palette, data=n.LongArray(data))
        sections.append(section)
    body = n.Compound(xPos=n.Int(0), zPos=n.Int(0))
    if version < 2800:
        body.update(Status=n.String("full"), Sections=sections, TileEntities=tiles)
        body = n.Compound(Level=body)
    else:
        body.update(sections=sections, block_entities=tiles, block_ticks=updates(before), yPos=n.Int(-4))
        body["status" if modern else "Status"] = n.String("minecraft:full")
    buf = io.BytesIO()
    n.File(dict(body, DataVersion=n.Int(version))).write(buf)
    return bytes(fixture(buf.getvalue(), 0, 0)), rules, before, after


def check_region(path, entry, version, before, rules):
    output, = records(path)
    assert output[:2] == entry[:2]
    doc = parse(output[2])
    assert doc["DataVersion"] == n.Int(version)
    body = doc.get("Level", doc)
    sections = {int(s["Y"]): s for s in body.get("sections", body.get("Sections"))}
    tiles = body.get("block_entities", body.get("TileEntities"))
    assert len(tiles) == len(before), (path, len(tiles), len(before))
    wanted = {}
    for tile, (pos, (source, props)) in zip(tiles, before.items(), strict=True):
        x, y, z = pos
        block = source.removeprefix("minecraft:")
        target = rules.get(block, block)
        wanted[pos] = "minecraft:" + target, props
        section = sections[y // 16]
        table = section.get("block_states", section)
        words = table.get("data", table.get("BlockStates"))
        palette = table.get("palette", table.get("Palette"))
        state = palette[(int(words[z]) >> (4 * x)) & 15]
        assert state.get("Name", state.get("id")) == "minecraft:" + target, (pos, state, target)
        assert state.get("Properties", state.get("properties")).unpack() == props
        expected = entity(version, pos, target)
        assert canonical(tile) == canonical(expected), (pos, tile, expected)
        assert tile["history"].subtype == n.Long
    if version >= 3465:
        assert canonical(body["block_ticks"]) == canonical(updates(wanted)), path


def verify(exe, root, version):
    image, _, before, _ = storage(version)
    src = root / "source"
    path = src / REGION
    path.parent.mkdir(parents=True)
    path.write_bytes(image)
    entry, = records(path)
    groups = list(families(version))
    seen = set()
    for offset in range(1, max(map(len, groups))):
        rules = {}
        for group in groups:
            if offset < len(group):
                rules.update(zip(group, group[offset:] + group[:offset], strict=True))
        seen.update(rules.items())
        world = src
        for step in ("swap", "restore"):
            out = root / f"{step}-{offset}"
            fields = ",".join(f"{a}={b}" for a, b in rules.items())
            old = (world / REGION).read_bytes()
            run(exe, "-m", "change", "-w", world, "-o", out, "--fields", f'ReplaceBlocks="{fields}"')
            assert (world / REGION).read_bytes() == old
            check_region(out / REGION, entry, version, before, rules if step == "swap" else {})
            rules = {b: a for a, b in rules.items()}
            world = out
    assert seen == {(a, b) for group in groups for a in group for b in group if a != b}
    assert path.read_bytes() == image
    print(f"DataVersion {version} verified {len(seen)} directed material changes and reversals on {len(before)} records")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    args = parser.parse_args()
    with TemporaryDirectory() as tmp:
        for version in VERSIONS:
            verify(args.exe.resolve(), Path(tmp) / str(version), version)
