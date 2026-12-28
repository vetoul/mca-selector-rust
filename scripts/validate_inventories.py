"""Check inventory preservation on generated numeric, classic and modern chunks."""

import argparse
import hashlib
import io
import json
from pathlib import Path
import tempfile

import nbtlib as n
import numpy as np

from validate_anvil import REGION, SHA256, parse, records, states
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


CHESTS = {"chest": "trapped_chest", "trapped_chest": "chest"}
FACING = {2: "north", 3: "south", 4: "west", 5: "east"}


def container(version, pos, tile_id):
    x, y, z = pos
    level = y // 16
    note = n.Compound(note=n.String(f"地図 {x},{level},{z}"))
    stack = n.Compound(id=n.String("minecraft:diamond"), Slot=n.Byte(2))
    if version >= 3837:
        stack.update(count=n.Int(1 + x + level), components=n.Compound({"minecraft:custom_data": note}))
    else:
        stack.update(Count=n.Byte(1 + x + level), tag=note)
    return n.Compound(id=n.String(tile_id), x=n.Int(x), y=n.Int(y), z=n.Int(z),
                      Items=n.List([stack]), history=n.List[n.Long]())


DEVICE_VERSIONS = (512, 703, 704, 922, 1343, 1519, 2230, 2730, 3465, 4189)
DEVICES = {"dispenser": "dropper", "dropper": "dispenser"}
FACES = ("down", "up", "north", "south", "west", "east")


def devices(version):
    """Test all six facings with an item in each device and a tick for every triggered device."""
    numeric = version < 1451
    sections, entities, ticks = (n.List[n.Compound]() for _ in range(3))
    before, after = {}, {}
    for level in (0, 1):
        section = n.Compound(Y=n.Byte(level))
        palette = n.List([n.Compound(Name=n.String("minecraft:air"))])
        blocks, metadata, data = bytearray(4096), bytearray(2048), [0] * 256
        for x in range(12):
            name = "dispenser" if x < 6 else "dropper"
            pos = x, level * 16, 0
            props = dict(facing=FACES[x % 6], triggered="true" if level else "false")
            before[pos] = ("minecraft:" + name, props)
            after[pos] = ("minecraft:" + DEVICES[name], props)
            if numeric:
                blocks[x] = 23 if x < 6 else 158
                metadata[x // 2] |= (x % 6 + 8 * level) << (4 * (x % 2))
            else:
                data[0] |= len(palette) << (4 * x)
                palette.append(n.Compound(Name=n.String(before[pos][0]),
                                          Properties=n.Compound({k: n.String(v) for k, v in props.items()})))
            tile_id = before[pos][0] if version >= 704 else ("Trap" if x < 6 else "Dropper")
            entities.append(container(version, pos, tile_id))
            if level:
                coords = {k: n.Int(v) for k, v in zip("xyz", pos)}
                ticks.append(n.Compound(**coords, i=n.String(before[pos][0]), t=n.Int(4 + x), p=n.Int(x % 3 - 1)))
        if numeric:
            section.update(Blocks=n.ByteArray(memoryview(blocks).cast("b")),
                           Data=n.ByteArray(memoryview(metadata).cast("b")))
        elif version < 2800:
            section.update(Palette=palette, BlockStates=n.LongArray(data))
        else:
            section["block_states"] = n.Compound(palette=palette, data=n.LongArray(data))
        sections.append(section)
    body = n.Compound(xPos=n.Int(0), zPos=n.Int(0), Status=n.String("full"))
    if version < 2800:
        body.update(Sections=sections, TileEntities=entities, TileTicks=ticks)
        body = n.Compound(Level=body)
    else:
        body.update(sections=sections, block_entities=entities, block_ticks=ticks, yPos=n.Int(-4))
    raw = io.BytesIO()
    n.File(dict(body, DataVersion=n.Int(version))).write(raw)
    return bytes(fixture(raw.getvalue(), 0, 0)), DEVICES, before, after


def verify_devices(exe, root, version):
    source, rules, before, after = devices(version)
    world = root / "input"
    (world / REGION).parent.mkdir(parents=True)
    (world / REGION).write_bytes(source)
    stamp = (world / REGION).stat().st_mtime_ns
    entry, = records(world / REGION)
    legacy = version < 2800
    tile_key, tick_key = ("TileEntities", "TileTicks") if legacy else ("block_entities", "block_ticks")
    initial = parse(entry[2])
    original = initial.get("Level", initial)
    fields = ",".join(f"{a}={b}" for a, b in rules.items())
    for label, wanted in [("swapped", after), ("back", before)]:
        dest = root / label
        run(exe, "-m", "change", "-w", world, "-o", dest, "--fields", f'ReplaceBlocks="{fields}"')
        record, = records(dest / REGION)
        assert record[:2] == entry[:2]
        doc = parse(record[2])
        body = doc.get("Level", doc)
        sections = body["Sections" if legacy else "sections"]
        assert len(body[tile_key]) == 24 and len(body[tick_key]) == 12
        for key in (tile_key, tick_key):
            for old, new in zip(original[key], body[key], strict=True):
                x, y, z = (int(old[k]) for k in "xyz")
                name, props = wanted[x, y, z]
                expected = n.Compound(old)
                if key == tick_key:
                    expected["i"] = n.String(name)
                else:
                    tile_id = name
                    if version < 704:
                        tile_id = "Trap" if name == "minecraft:dispenser" else "Dropper"
                    expected["id"] = n.String(tile_id)
                    assert new["history"].subtype == n.Long
                    section = sections[y // 16]
                    if "Blocks" in section:
                        block = 23 if name == "minecraft:dispenser" else 158
                        assert int(section["Blocks"][x]) & 255 == block
                        meta = (int(section["Data"][x // 2]) >> (4 * (x % 2))) & 15
                        assert meta == FACES.index(props["facing"]) + 8 * int(props["triggered"] == "true")
                    else:
                        states = section.get("block_states", section)
                        index = (int(states.get("BlockStates", states.get("data"))[0]) >> (4 * x)) & 15
                        state = states.get("Palette", states.get("palette"))[index]
                        assert state["Name"] == name and state["Properties"].unpack() == props
                assert canonical(new) == canonical(expected)
        world = dest
    assert (root / "input" / REGION).read_bytes() == source
    assert (root / "input" / REGION).stat().st_mtime_ns == stamp
    print(f"DataVersion {version} verified 24 dispenser and dropper swaps, 12 ticks and reversals")


def chests(version):
    """Both directions, four facings, and paired halves with distinct inventories."""
    numeric = version == 1343
    before, after = {}, {}
    section = n.Compound(Y=n.Byte(0))
    entities = n.List[n.Compound]()
    palette = n.List[n.Compound]([n.Compound(Name=n.String("minecraft:air"))])
    blocks, metadata, data = bytearray(4096), bytearray(2048), [0] * 256
    for index, name in enumerate(CHESTS):
        positions = [(x * 2 + 8 * index, 0, facing, "single") for x, facing in enumerate(FACING)]
        if not numeric:
            positions += [(8 * index + half, 3, 2, side) for half, side in enumerate(("left", "right"))]
        for x, z, facing, side in positions:
            pos = (x, 0, z)
            props = dict(facing=FACING[facing], waterlogged="true" if z else "false", type=side)
            before[pos] = ("minecraft:" + name, props)
            after[pos] = ("minecraft:" + CHESTS[name], props)
            if numeric:
                blocks[x] = (54, 146)[index]
                metadata[x // 2] = facing
            else:
                properties = n.Compound({key: n.String(value) for key, value in props.items()})
                data[z] |= len(palette) << (4 * x)
                palette.append(n.Compound(Name=n.String(before[pos][0]), Properties=properties))
            tile = "minecraft:chest" if version < 1624 else before[pos][0]
            entities.append(container(version, pos, tile))
    if numeric:
        section.update(Blocks=n.ByteArray(memoryview(blocks).cast('b')), Data=n.ByteArray(list(metadata)))
    elif version < 2800:
        section.update(Palette=palette, BlockStates=n.LongArray(data))
    else:
        section["block_states"] = n.Compound(palette=palette, data=n.LongArray(data))
    body = n.Compound(xPos=n.Int(0), zPos=n.Int(0), Status=n.String("full"))
    if version < 2800:
        body.update(Sections=n.List([section]), TileEntities=entities)
        body = n.Compound(Level=body)
    else:
        body.update(sections=n.List([section]), block_entities=entities, yPos=n.Int(-4))
    raw = io.BytesIO()
    n.File(dict(body, DataVersion=n.Int(version))).write(raw)
    return bytes(fixture(raw.getvalue(), 0, 0)), CHESTS, before, after


def verify_chests(exe, root, version):
    source, rules, before, after = chests(version)
    world = root / "input"
    (world / REGION).parent.mkdir(parents=True)
    (world / REGION).write_bytes(source)
    entry, = records(world / REGION)
    doc = parse(entry[2])
    body = doc.get("Level", doc)
    original = body.get("TileEntities", body.get("block_entities"))
    fields = ",".join(f"{a}={b}" for a, b in rules.items())
    for label, wanted in [("swapped", after), ("back", before)]:
        dest = root / label
        run(exe, "-m", "change", "-w", world, "-o", dest, "--fields", f'ReplaceBlocks="{fields}"')
        record, = records(dest / REGION)
        assert record[:2] == entry[:2]
        doc = parse(record[2])
        body = doc.get("Level", doc)
        section, = body.get("Sections", body.get("sections"))
        tiles = body.get("TileEntities", body.get("block_entities"))
        assert len(tiles) == len(wanted)
        for old, tile in zip(original, tiles, strict=True):
            x, y, z = (int(old[k]) for k in "xyz")
            name, props = wanted[x, y, z]
            if version == 1343:
                assert int(section["Blocks"][x]) & 255 == (54 if name == "minecraft:chest" else 146)
                assert FACING[int(section["Data"][x // 2]) & 15] == props["facing"]
            else:
                states = section.get("block_states", section)
                words = states.get("BlockStates", states.get("data"))
                state = states.get("Palette", states.get("palette"))[(int(words[z]) >> (4 * x)) & 15]
                assert state["Name"] == name and state["Properties"].unpack() == props
            expected = n.Compound(old)
            if version >= 1624:
                expected["id"] = n.String(name)
            assert canonical(tile) == canonical(expected) and tile["history"].subtype == n.Long
        world = dest
    if version != 1343:
        # Turning a pair sideways changes its axis. A failed edit must leave
        # neither a destination nor a staging directory, even under --force.
        for flags in ([], ["--force"]):
            entries = set(root.iterdir())
            try:
                run(exe, "-m", "change", "-w", root / "input", "-o", root / "sideways",
                    "--fields", 'ReplaceBlocks="chest={Name:chest,Properties:{facing:east}}"', *flags)
            except RuntimeError as error:
                assert "double chest" in str(error), error
            else:
                raise AssertionError("Implicitly disconnected a double chest")
            assert set(root.iterdir()) == entries
    # Supplying a replacement block entity is an intentional inventory reset.
    # Check by position because newly created entities can be appended in any order.
    dest = root / "reset"
    tile_id = "minecraft:chest" if version < 1624 else "minecraft:trapped_chest"
    template = f"{{id:'{tile_id}',CustomName:'Empty'}}"
    run(exe, "-m", "change", "-w", root / "input", "-o", dest,
        "--fields", f'ReplaceBlocks="chest=trapped_chest;{template}"')
    record, = records(dest / REGION)
    assert record[:2] == entry[:2]
    doc = parse(record[2])
    body = doc.get("Level", doc)
    tiles = body.get("TileEntities", body.get("block_entities"))
    by_pos = {tuple(int(tile[k]) for k in "xyz"): tile for tile in tiles}
    assert len(tiles) == len(by_pos) == len(original)
    for old in original:
        pos = tuple(int(old[k]) for k in "xyz")
        tile = by_pos[pos]
        if before[pos][0] == "minecraft:chest":
            assert tile["id"] == tile_id and tile["CustomName"] == "Empty" and "Items" not in tile
        else:
            assert canonical(tile) == canonical(old)
    assert (root / "input" / REGION).read_bytes() == source
    print(f"DataVersion {version} verified {len(before)} chest swaps and reversals, plus explicit resets")


def palette_values(section):
    # All three pinned regions use padded words, including the pre-1.18 one.
    if "Palette" in section:
        return states({"block_states": {"palette": section["Palette"], "data": section["BlockStates"]}})
    if "block_states" in section:
        return states(section)
    return None


def check_chest_records(original, edited, swap, wet=None):
    names = {"minecraft:" + a: "minecraft:" + b for a, b in CHESTS.items()}
    filled = loot = empty = changed = 0
    for src, out in zip(records(original), records(edited), strict=True):
        assert src[:2] == out[:2]
        old = parse(src[2])
        before = old.get("Level", old)
        tiles = before.get("TileEntities", before.get("block_entities", []))
        chests = [tile for tile in tiles if tile["id"] in names]
        if not chests:
            assert src == out, src[0]
            continue
        changed += 1
        new = parse(out[2])
        after = new.get("Level", new)
        for tile in chests:
            if tile.get("Items"):
                filled += 1
            elif "LootTable" in tile:
                loot += 1
            else:
                empty += 1
            if swap:
                tile["id"] = n.String(names[tile["id"]])
        # Compare every block entity, including adjacent hoppers and ender chests.
        assert canonical(tiles) == canonical(after.get("TileEntities", after.get("block_entities"))), src[0]
        old_sections = before.get("Sections", before.get("sections"))
        new_sections = after.get("Sections", after.get("sections"))
        for a, b in zip(old_sections, new_sections, strict=True):
            assert a["Y"] == b["Y"]
            if swap or wet is not None:
                for state in a.get("Palette", a.get("block_states", {}).get("palette", [])):
                    if state["Name"] in names:
                        if wet is not None:
                            state["Properties"]["waterlogged"] = n.String(wet)
                        if swap:
                            state["Name"] = n.String(names[state["Name"]])
            assert np.array_equal(palette_values(a), palette_values(b)), (src[0], a["Y"])
    return filled, loot, empty, changed


def chest_links(region, wet):
    """Decode the actual state at every chest, including across chunk boundaries."""
    offsets = {"north": (1, 0), "south": (-1, 0), "east": (0, 1), "west": (0, -1)}
    pairs = {}
    count = 0
    for _, _, raw in records(region):
        chunk = parse(raw)
        for section in chunk["sections"]:
            palette = section.get("block_states", {}).get("palette", [])
            if not any(s["Name"] in ("minecraft:chest", "minecraft:trapped_chest") for s in palette):
                continue
            values = palette_values(section)
            for encoded in set(values):
                state = json.loads(encoded)
                if state["Name"] not in ("minecraft:chest", "minecraft:trapped_chest"):
                    continue
                props = state["Properties"]
                assert props["waterlogged"] == wet
                indices = np.flatnonzero(values == encoded)
                count += len(indices)
                if props["type"] == "single":
                    continue
                sign = {"left": 1, "right": -1}[props["type"]]
                dx, dz = offsets[props["facing"]]
                for index in indices:
                    x = int(chunk["xPos"]) * 16 + int(index) % 16
                    y = int(section["Y"]) * 16 + int(index) // 256
                    z = int(chunk["zPos"]) * 16 + int(index) // 16 % 16
                    pairs[x, y, z] = (x + sign * dx, y, z + sign * dz), state["Name"], props["facing"]
    boundary = 0
    for pos, (neighbor, name, face) in pairs.items():
        assert pairs[neighbor] == (pos, name, face), (pos, neighbor)
        boundary += (pos[0] // 16, pos[2] // 16) != (neighbor[0] // 16, neighbor[2] // 16)
    assert (count, len(pairs), boundary) == (1120, 1000, 112)
    return pairs


def verify_public_water(exe, source, root, region, expected):
    links = chest_links(source / region, "false")
    world = source
    for label, wet in (("wet", "true"), ("drained", "false")):
        dest = root / label
        snapshot = (world / region).read_bytes()
        rules = ",".join(f"{name}={{Name:{name},Properties:{{waterlogged:'{wet}'}}}}" for name in CHESTS)
        run(exe, "-m", "change", "-w", world, "-o", dest, "--fields", f'ReplaceBlocks="{rules}"')
        assert (world / region).read_bytes() == snapshot
        totals = check_chest_records(source / region, dest / region, swap=False, wet=wet)
        assert totals == (*expected, 81), totals
        assert chest_links(dest / region, wet) == links
        world = dest
    print(f"{region.name} waterlogged and drained 1120 chests in 81 chunks, "
          "500 pairs including 56 across chunk boundaries")


def verify_public_machines(exe, source, dest, region):
    """Check every used state and inventory on the pinned rust-anvil hopper build."""
    edits = {"minecraft:hopper": ("enabled", "false"), "minecraft:furnace": ("lit", "true"),
             "minecraft:brewing_stand": ("has_bottle_2", "true")}
    rules = ",".join(f"{name}={{Name:'{name}',Properties:{{{key}:'{value}'}}}}"
                     for name, (key, value) in edits.items())
    run(exe, "-m", "change", "-w", source, "-o", dest, "--fields", f'ReplaceBlocks="{rules}"')
    seen = dict.fromkeys(edits, 0)
    loaded = changes = rewritten = 0
    for src, out in zip(records(source / region), records(dest / region), strict=True):
        assert src[:2] == out[:2]
        old = parse(src[2])
        before = old.get("Level", old)
        tiles = before.get("TileEntities", before.get("block_entities", []))
        for tile in tiles:
            if tile["id"] in edits:
                seen[tile["id"]] += 1
                loaded += bool(tile.get("Items"))
        sections = before.get("Sections", before.get("sections"))
        changed = False
        for section in sections:
            palette = section.get("Palette", section.get("block_states", {}).get("palette", []))
            original = None
            for state in palette:
                if state["Name"] in edits:
                    key, value = edits[state["Name"]]
                    if state["Properties"][key] != value:
                        if original is None:
                            original = palette_values(section)
                        state["Properties"][key] = n.String(value)
            if original is not None:
                wanted = palette_values(section)
                count = np.count_nonzero(wanted != original)
                if count:
                    changes += count
                    changed = True
        if not changed:
            assert src == out, src[0]
            continue
        rewritten += 1
        new = parse(out[2])
        after = new.get("Level", new)
        assert canonical(tiles) == canonical(after.get("TileEntities", after.get("block_entities"))), src[0]
        for a, b in zip(sections, after.get("Sections", after.get("sections")), strict=True):
            assert a["Y"] == b["Y"]
            assert np.array_equal(palette_values(a), palette_values(b)), (src[0], a["Y"])
    assert seen == {"minecraft:hopper": 822, "minecraft:furnace": 14, "minecraft:brewing_stand": 4}
    assert loaded == 146
    assert (changes, rewritten) == (831, 32), (changes, rewritten)
    print(f"{region.name} verified {changes} machine edits in {rewritten} chunks, "
          f"{sum(seen.values())} records including {loaded} stocked inventories")


def verify_public_chests(exe, root, fixture_path, digest, region, expected):
    data = fixture_path.read_bytes()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"Expected the pinned test region for {region.name}")
    src = root / "input"
    (src / region).parent.mkdir(parents=True)
    (src / region).write_bytes(data)
    world = src
    for label in ("swapped", "restored"):
        snapshot = (world / region).read_bytes()
        dest = root / label
        run(exe, "-m", "change", "-w", world, "-o", dest,
            "--fields", 'ReplaceBlocks="chest=trapped_chest,trapped_chest=chest"')
        assert (world / region).read_bytes() == snapshot
        totals = check_chest_records(src / region, dest / region, label == "swapped")
        assert totals[:3] == expected, totals
        world = dest
    if region.name == "r.8.-9.mca":
        verify_public_machines(exe, src, root / "machines", region)
        verify_public_water(exe, src, root, region, expected)
    assert (src / region).read_bytes() == data
    filled, loot, empty, changed = totals
    print(f"{region.name} swapped and restored {filled} filled, {loot} loot and {empty} empty chests "
          f"in {changed} chunks")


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
    parser.add_argument("--fastanvil", type=Path, help="Pinned FastAnvil 1.19.4 region")
    parser.add_argument("--rust-anvil", type=Path, help="Pinned rust-anvil assets directory")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        for version in (1343, 2230, 2730, 3465):
            verify(args.exe.resolve(), Path(tmp) / str(version), version)
        verify_furnaces(args.exe.resolve(), Path(tmp) / "furnaces")
        for version in DEVICE_VERSIONS:
            verify_devices(args.exe.resolve(), Path(tmp) / f"devices-{version}", version)
        for version in (1343, 1519, 1623, 1624, 1631, 2230, 2730, 3465, 4189):
            verify_chests(args.exe.resolve(), Path(tmp) / f"chests-{version}", version)
        if args.fastanvil:
            verify_public_chests(args.exe.resolve(), Path(tmp) / "fastanvil", args.fastanvil,
                                 SHA256, REGION, (0, 14, 0))
        if args.rust_anvil:
            from validate_rust_anvil import SAMPLES
            expected = {(11, -5): (0, 12, 0), (8, -9): (776, 32, 312)}
            for rx, rz, _, _, digest in SAMPLES:
                name = f"r.{rx}.{rz}.mca"
                verify_public_chests(args.exe.resolve(), Path(tmp) / name, args.rust_anvil / name,
                                     digest, Path("region") / name, expected[rx, rz])
