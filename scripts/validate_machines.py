"""Exercise partial property edits with item payloads through validate_vanilla.py."""

import io
from itertools import product

import nbtlib as n

import validate_mounts as mounts

from validate_anvil import REGION, parse, records
from validate_inventories import FACES, container
from validate_scripts import canonical, run
from validate_storage import (CHESTS, FIRES, FURNACES, HIVES, STATUES, entity, entity_id,
                              families, placements)
from validate_materials import scheduled_water
from validate_transfers import put
from validate_versions import fixture


def examples(version):
    yield "furnace", "furnace", "lit", "false"
    yield "dispenser", "dropper", "facing", "up"
    yield "dropper", "dispenser", "triggered", "false"
    yield "hopper", "hopper", "enabled", "true"
    yield "brewing_stand", "brewing_stand", "has_bottle_1", "false"
    if version >= 1976:
        yield "blast_furnace", "smoker", "facing", "west"
        yield "smoker", "blast_furnace", "lit", "true"
        yield "barrel", "barrel", "open", "false"


def settings(name):
    flags = ("false", "true")
    if name == "brewing_stand":
        for bottles in product(flags, repeat=3):
            yield {f"has_bottle_{i}": v for i, v in enumerate(bottles)}
        return
    if name in FURNACES:
        faces, key = FACES[2:], "lit"
    elif name == "hopper":
        faces, key = [f for f in FACES if f != "up"], "enabled"
    else:
        faces, key = FACES, "open" if name == "barrel" else "triggered"
    for face, flag in product(faces, flags):
        yield {"facing": face, key: flag}


def machine_entity(version, pos, name):
    if name == "sign" or name.endswith("_sign"):
        x, y, z = pos
        kind = "hanging_sign" if name.endswith("_hanging_sign") else "sign"
        tile = mounts.entity(version, x, y // 16, kind)
        tile.update(z=n.Int(z), history=n.List[n.Long]())
        if version >= 4325:
            for side in ("front_text", "back_text"):
                tile[side]["messages"] = n.List([n.String(f"世界 {x},{y // 16}"), n.String(side),
                                                n.String(""), n.String("")])
        return tile
    if name in CHESTS:
        kind = "chest" if version < 1624 else entity_id(name)
        return container(version, pos, "minecraft:" + kind)
    if name in FURNACES or name in FIRES or name in HIVES or name in STATUES or name.endswith("_shelf"):
        return entity(version, pos, name)
    tile = container(version, pos, "minecraft:" + name)
    if name == "hopper":
        tile["TransferCooldown"] = n.Int(6)
    if name == "brewing_stand":
        tile.update(BrewTime=n.Short(24), Fuel=n.Byte(6))
        tile["Items"][0].update(id=n.String("minecraft:blaze_powder"), Slot=n.Byte(4))
    return tile


def signs(version):
    return sign_edits(version, False)


def hanging(version):
    return sign_edits(version, True)


def sign_edits(version, suspended):
    """Vary the old direction, attachment and water state independently of the edit."""
    before, after, rules = {}, {}, {}
    sign, wall = ("sign", "wall_sign") if version == 1631 else ("oak_sign", "oak_wall_sign")
    for section in range(16):
        facing = list(mounts.STANDING)[section % 4]
        for z, wet in enumerate(("false", "true"), 1):
            standing = dict(rotation=str(section), waterlogged=wet)
            on_wall = dict(facing=facing, waterlogged=wet)
            if not suspended:
                cases = [
                    (sign, sign, standing, "rotation:'13'", dict(standing, rotation="13")),
                    (wall, wall, on_wall, "facing:east", dict(on_wall, facing="east")),
                ]
                if version >= 1976:
                    cases.extend([
                        ("spruce_sign", "birch_sign", standing, "rotation:'6'", dict(standing, rotation="6")),
                        ("birch_wall_sign", "spruce_wall_sign", on_wall, "facing:west", dict(on_wall, facing="west")),
                        ("jungle_sign", "jungle_wall_sign", standing, "facing:north", dict(on_wall, facing="north")),
                        ("jungle_wall_sign", "jungle_sign", on_wall, "rotation:'5'", dict(standing, rotation="5")),
                    ])
                    if wet == "true":
                        cases.extend([
                            ("acacia_sign", "birch_wall_sign", standing, "waterlogged:'true'",
                             dict(on_wall, facing=mounts.WALL[section])),
                            ("acacia_wall_sign", "birch_sign", on_wall, "waterlogged:'true'",
                             dict(standing, rotation=mounts.STANDING[facing])),
                        ])
            else:
                ceiling = dict(standing, attached="true" if section % 2 else "false")
                cases = [
                    ("spruce_hanging_sign", "cherry_hanging_sign", ceiling, "attached:'false'",
                     dict(ceiling, attached="false")),
                    ("oak_hanging_sign", "oak_hanging_sign", ceiling, "rotation:'9'", dict(ceiling, rotation="9")),
                    ("cherry_wall_hanging_sign", "birch_hanging_sign", on_wall, "attached:'true'",
                     dict(ceiling, rotation=mounts.STANDING[facing], attached="true")),
                    ("oak_wall_hanging_sign", "birch_hanging_sign", on_wall, "rotation:'5'",
                     dict(ceiling, rotation="5", attached="false")),
                    ("jungle_hanging_sign", "oak_wall_hanging_sign", ceiling, "facing:west",
                     dict(on_wall, facing="west")),
                    ("acacia_wall_hanging_sign", "spruce_wall_hanging_sign", on_wall, "facing:north",
                     dict(on_wall, facing="north")),
                ]
            for x, (old, new, initial, patch, target) in enumerate(cases):
                pos = (x, section * 16, z)
                before[pos] = "minecraft:" + old, initial
                after[pos] = "minecraft:" + new, target
                rules[old] = f"{{Name:{new},Properties:{{{patch}}}}}"
    return build_chunk(version, before), rules, before, after


def machines(version):
    before, after, rules = {}, {}, {}
    for y, (name, target, key, value) in enumerate(examples(version)):
        rules[name] = f"{{Name:{target},Properties:{{{key}:'{value}'}}}}"
        for x, props in enumerate(settings(name)):
            pos = x, 16 * y, 1
            before[pos] = ("minecraft:" + name, props)
            after[pos] = ("minecraft:" + target, {**props, key: value})
    return build_chunk(version, before), rules, before, after


def chestwater(version):
    """Drain paired and single chests without changing their material."""
    return chest_edits(version, False)


def chestturn(version):
    """Reverse each pair and change material without moving any inventories."""
    return chest_edits(version, True)


def chest_edits(version, turn):
    before, after, rules = {}, {}, {}
    names = CHESTS if version >= 4554 else CHESTS[:2]
    # Offset from left to right, looking in the direction the chest faces.
    offsets = {"north": (1, 0), "east": (0, 1), "south": (-1, 0), "west": (0, -1)}
    directions = list(offsets)
    for i, name in enumerate(names):
        target = names[(i + 1) % len(names)] if turn else name
        other = directions[(i + 2) % 4]
        field = f"facing:{other}" if turn else "waterlogged:'false'"
        rules[name] = f"{{Name:{target},Properties:{{{field}}}}}"
        for j in range(4):
            face = directions[i % 4] if turn else directions[j]
            dx, dz = offsets[face]
            x, z = 2 + 6 * (j % 2), 2 + 6 * (j // 2)
            wet = "true" if not turn or j % 2 else "false"
            for side, new_side, a, b in [
                    ("left", "right", x, z),
                    ("right", "left", x + dx, z + dz),
                    ("single", "single", x + 3, z + 3)]:
                pos = a, 16 * i, b
                assert pos not in before
                props = dict(facing=face, type=side, waterlogged=wet)
                before[pos] = ("minecraft:" + name, props)
                edited = dict(props, facing=other, type=new_side) if turn else dict(props, waterlogged="false")
                after[pos] = ("minecraft:" + target, edited)
    return build_chunk(version, before), rules, before, after


def furnishings(version):
    """Edit one property on blocks that retain their original block entity."""
    rules, before, after = {}, {}, {}
    swaps = {"campfire": "campfire"}
    for family in families(version):
        if family in (FIRES, HIVES, STATUES) or family[0].endswith("_shelf"):
            swaps.update(zip(family, family[1:] + family[:1], strict=True))
    for row, (name, target) in enumerate(swaps.items()):
        if name in HIVES:
            field = ("honey_level", "1") if name == "bee_nest" else ("facing", "east")
        elif name in FIRES:
            field = ("lit", "false") if name == "campfire" else ("signal_fire", "true")
        elif name in STATUES:
            field = ("copper_golem_pose", "sitting")
        else:
            field = ("powered", "false")
        key, value = field
        rules[name] = f"{{Name:{target},Properties:{{{key}:'{value}'}}}}"
        for x, props in placements(name):
            pos = x, (row // 3) * 16, (row % 3) * 4
            if name in FIRES and x in (0, 6):
                props.update(lit="false", waterlogged="true")
            before[pos] = "minecraft:" + name, props
            after[pos] = "minecraft:" + target, {**props, key: value}
    return build_chunk(version, before), rules, before, after


def check_bee_sites(exe, case, version, source, before):
    """Keep occupied nest sites on a honey edit. A changed type needs a rescan."""
    sections = n.Compound()
    for pos, (name, _) in before.items():
        if name not in ("minecraft:bee_nest", "minecraft:beehive"):
            continue
        site = n.Compound(type=n.String(name), pos=n.IntArray(pos), free_tickets=n.Int(0))
        section = sections.setdefault(str(pos[1] // 16), n.Compound(Valid=n.Byte(1), Records=n.List[n.Compound]()))
        section["Records"].append(site)
    assert sum(len(section["Records"]) for section in sections.values()) == 8
    world = case / "sites"
    (world / REGION).parent.mkdir(parents=True)
    (world / REGION).write_bytes(source)
    poi, raw = put(world, "poi", n.File(dict(Sections=sections, DataVersion=n.Int(version))), (0, 0))
    for target in ("bee_nest", "beehive"):
        rule = f"bee_nest={{Name:{target},Properties:{{honey_level:'0'}}}}"
        dest = case / target
        run(exe, "-m", "change", "-w", world, "-o", dest, "--fields", f'ReplaceBlocks="{rule}"')
        assert poi.read_bytes() == raw and (world / REGION).read_bytes() == source
        [(_, _, record)] = records(dest / "poi" / REGION.name)
        actual = parse(record)["Sections"]
        assert set(actual) == set(sections)
        for key, section in sections.items():
            expected = [r for r in section["Records"]
                        if target == "bee_nest" or r["type"] != "minecraft:bee_nest"]
            assert list(map(canonical, actual[key]["Records"])) == list(map(canonical, expected))
            assert int(actual[key]["Valid"]) == int(len(expected) == len(section["Records"]))


def check_rejected_edit(exe, case, source, rule, reason):
    entries = set(case.iterdir())
    for flags in ([], ["--force"]):
        try:
            run(exe, "-m", "change", "-w", case / "input", "-o", case / "conflict",
                "--fields", f'ReplaceBlocks="{rule}"', *flags)
        except RuntimeError as error:
            assert reason in str(error), error
        else:
            raise AssertionError(f"Accepted invalid block edit {rule}")
        assert set(case.iterdir()) == entries
        assert (case / "input" / REGION).read_bytes() == source


def check_campfire_conflicts(exe, case, source):
    """The same chunk contains a dry lit campfire and a submerged unlit one."""
    for field in ("lit", "waterlogged"):
        rule = f"campfire={{Name:campfire,Properties:{{{field}:'true'}}}}"
        check_rejected_edit(exe, case, source, rule, "waterlogged campfire")


def check_sign_conflicts(exe, case, source):
    check_rejected_edit(exe, case, source, "oak_hanging_sign={Name:oak_hanging_sign,Properties:{rotation:'16'}}",
                        "invalid minecraft:oak_hanging_sign rotation")
    # A pattern defers validation until it matches a block in the chunk.
    for name in ("oak_hanging_sign", "minecraft:oak_hanging_s[i]gn"):
        rule = name + "={Name:oak_wall_hanging_sign,Properties:{attached:'true'}}"
        check_rejected_edit(exe, case, source, rule, "unknown minecraft:oak_wall_hanging_sign property attached")


def build_chunk(version, before):
    """Four bits per block, with records in the same order as the test positions."""
    sections, tiles = n.List[n.Compound](), n.List[n.Compound]()
    modern = version >= 5141
    for y in sorted({pos[1] // 16 for pos in before}):
        palette = n.List([n.Compound({"" if modern else "Name": n.String("minecraft:air")})])
        data = [0] * 256
        for pos, (block, props) in before.items():
            x, height, z = pos
            if height // 16 != y:
                continue
            assert height % 16 == 0 and len(palette) < 16 and 0 <= x < 15 and 0 <= z < 16
            attrs = n.Compound({k: n.String(v) for k, v in props.items()})
            data[z] |= len(palette) << (4 * x)
            palette.append(n.Compound(id=n.String(block), properties=attrs) if modern
                           else n.Compound(Name=n.String(block), Properties=attrs))
            tiles.append(machine_entity(version, pos, block.removeprefix("minecraft:")))
        section = n.Compound(Y=n.Byte(y))
        if version < 2800:
            section.update(Palette=palette, BlockStates=n.LongArray(data))
        else:
            section["block_states"] = n.Compound(palette=palette, data=n.LongArray(data))
        sections.append(section)
    body = n.Compound(xPos=n.Int(0), zPos=n.Int(0))
    water = scheduled_water((pos, name, props, 0) for pos, (name, props) in before.items())
    if water:
        body["LiquidTicks" if version < 2800 else "fluid_ticks"] = water
    if version < 2800:
        body.update(Status=n.String("full"), Sections=sections, TileEntities=tiles)
        body = n.Compound(Level=body)
    else:
        body.update(sections=sections, block_entities=tiles, yPos=n.Int(-4))
        body["status" if modern else "Status"] = n.String("minecraft:full")
    buf = io.BytesIO()
    n.File(dict(body, DataVersion=n.Int(version))).write(buf)
    return bytes(fixture(buf.getvalue(), 0, 0))


def check_machines(case, version, expected):
    """Check all raw tags, including empty list types and fields stripped during upgrade."""
    [(slot, stamp, raw)] = records(case / "edited" / REGION)
    assert slot == 0 and int.from_bytes(stamp, "big") == 1700000000
    chunk = parse(raw)
    assert int(chunk["DataVersion"]) == version
    body = chunk.get("Level", chunk)
    sections = {int(s["Y"]): s for s in body.get("sections", body.get("Sections"))}
    tiles = body.get("block_entities", body.get("TileEntities"))
    actual = body.get("LiquidTicks", body.get("fluid_ticks", []))
    water = scheduled_water((pos, name, props, 0) for pos, (name, props) in expected.items())
    assert len(actual) == len(water)
    for old, new in zip(water, actual, strict=True):
        assert canonical(old) == canonical(new)
    for tile, (pos, (name, props)) in zip(tiles, expected.items(), strict=True):
        x, y, z = pos
        section = sections[y // 16]
        table = section.get("block_states", section)
        index = (int(table.get("data", table.get("BlockStates"))[z]) >> (4 * x)) & 15
        state = table.get("palette", table.get("Palette"))[index]
        assert state.get("Name", state.get("id")) == name, (pos, state)
        assert state.get("Properties", state.get("properties")).unpack() == props, (pos, state, props)
        wanted = machine_entity(version, pos, name.removeprefix("minecraft:"))
        assert canonical(tile) == canonical(wanted), (pos, tile)
        assert tile["history"].subtype == n.Long
