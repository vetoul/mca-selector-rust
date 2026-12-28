"""Exercise partial property edits with item payloads through validate_vanilla.py."""

import io
from itertools import product

import nbtlib as n

from validate_anvil import REGION, parse, records
from validate_inventories import FACES, container
from validate_scripts import canonical
from validate_storage import FURNACES, entity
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
    if name in FURNACES:
        return entity(version, pos, name)
    tile = container(version, pos, "minecraft:" + name)
    if name == "hopper":
        tile["TransferCooldown"] = n.Int(6)
    if name == "brewing_stand":
        tile.update(BrewTime=n.Short(24), Fuel=n.Byte(6))
        tile["Items"][0].update(id=n.String("minecraft:blaze_powder"), Slot=n.Byte(4))
    return tile


def machines(version):
    sections, tiles = n.List[n.Compound](), n.List[n.Compound]()
    before, after, rules = {}, {}, {}
    modern = version >= 5141
    for y, (name, target, key, value) in enumerate(examples(version)):
        rules[name] = f"{{Name:{target},Properties:{{{key}:'{value}'}}}}"
        palette = n.List([n.Compound({"" if modern else "Name": n.String("minecraft:air")})])
        data = [0] * 256
        for x, props in enumerate(settings(name)):
            pos = x, 16 * y, 1
            before[pos] = ("minecraft:" + name, props)
            after[pos] = ("minecraft:" + target, {**props, key: value})
            attrs = n.Compound({k: n.String(v) for k, v in props.items()})
            block = n.String(before[pos][0])
            data[1] |= len(palette) << (4 * x)
            palette.append(n.Compound(id=block, properties=attrs) if modern
                           else n.Compound(Name=block, Properties=attrs))
            tiles.append(machine_entity(version, pos, name))
        section = n.Compound(Y=n.Byte(y))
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
        body.update(sections=sections, block_entities=tiles, yPos=n.Int(-4))
        body["status" if modern else "Status"] = n.String("minecraft:full")
    buf = io.BytesIO()
    n.File(dict(body, DataVersion=n.Int(version))).write(buf)
    return bytes(fixture(buf.getvalue(), 0, 0)), rules, before, after


def check_machines(case, version, expected):
    """Check all raw tags, including empty list types and fields stripped during upgrade."""
    [(slot, stamp, raw)] = records(case / "edited" / REGION)
    assert slot == 0 and int.from_bytes(stamp, "big") == 1700000000
    chunk = parse(raw)
    assert int(chunk["DataVersion"]) == version
    body = chunk.get("Level", chunk)
    sections = {int(s["Y"]): s for s in body.get("sections", body.get("Sections"))}
    tiles = body.get("block_entities", body.get("TileEntities"))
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
