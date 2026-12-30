"""Verify material changes on generated sections, including doors spanning two sections."""

import argparse
from collections import Counter
import hashlib
import io
from itertools import product
import json
from pathlib import Path
import tempfile

import nbtlib as n
import numpy as np

from validate_anvil import REGION, SHA256, parse, records
from validate_fluids import indices
from validate_inventories import palette_values
from validate_scripts import canonical, run
from validate_versions import fixture

VERSIONS = (1343, 1631, 2230, 2730, 3465, 4189, 5141)
RAIL_VERSIONS = tuple(sorted((*VERSIONS, 2586, 2681)))
WOODS = "oak spruce birch jungle acacia dark_oak".split()
STONE = "cobblestone brick stone_brick nether_brick sandstone quartz red_sandstone purpur".split()
COLORS = "white orange magenta light_blue yellow lime pink gray light_gray cyan purple blue brown green red black".split()
FACING = ("east", "south", "west", "north")
SHAPES = ("straight", "inner_left", "outer_right", "inner_right", "outer_left")


def family(names, suffix, ids):
    return {f"{name}_{suffix}": block for name, block in zip(names, ids, strict=True)}


DOORS = family(WOODS + ["iron"], "door", (64, 193, 194, 195, 196, 197, 71))
STAIRS = family(WOODS + STONE, "stairs", (53, 134, 135, 136, 163, 164, 67, 108, 109, 114, 128, 156, 180, 203))
GATES = family(WOODS, "fence_gate", (107, 183, 184, 185, 187, 186))
HATCHES = family(["oak", "iron"], "trapdoor", (96, 167))
LOGS = family(WOODS, "log", (17, 17, 17, 17, 162, 162))
PILLARS = dict(quartz_pillar=155, purpur_pillar=202, bone_block=216, hay_block=170)
DOUBLE_PLANTS = ("sunflower", "lilac", "tall_grass", "large_fern", "rose_bush", "peony")
LEAVES = family(WOODS, "leaves", (18, 18, 18, 18, 161, 161))
SAPLINGS = dict.fromkeys((f"{wood}_sapling" for wood in WOODS), 6)
CROPS = dict(wheat=59, carrots=141, potatoes=142, pumpkin_stem=104, melon_stem=105)
ATTACHED = ("attached_pumpkin_stem", "attached_melon_stem")
GLAZED = family(COLORS, "glazed_terracotta", range(235, 251))
ANVILS = dict.fromkeys(("anvil", "chipped_anvil", "damaged_anvil"), 145)
# Each legacy slab has two physical IDs. Use ordinary doubles here so
# reversing the edit is lossless even for targets without a seamless form.
SLABS = {f"{name}_slab": (single, double, meta)
         for single, double, group in (
             (44, 43, ("stone", "sandstone", "petrified_oak", "cobblestone",
                       "brick", "stone_brick", "nether_brick", "quartz")),
             (126, 125, WOODS), (182, 181, ("red_sandstone",)), (205, 204, ("purpur",)))
         for meta, name in enumerate(group)}
FLUIDS = dict(flowing_water=8, water=9, flowing_lava=10, lava=11)
CONTROLS = dict(stone_button=77, oak_button=143, stone_pressure_plate=70, oak_pressure_plate=72,
                light_weighted_pressure_plate=147, heavy_weighted_pressure_plate=148)
PUMPKINS = dict(carved_pumpkin=86, jack_o_lantern=91)
CAPS = dict(brown_mushroom_block=99, red_mushroom_block=100)
PISTONS = dict(piston=33, sticky_piston=29)
TORCHES = dict(wall_torch=50, redstone_wall_torch=76)
RAILS = dict(rail=66, powered_rail=27, detector_rail=28, activator_rail=157)
MECHANISMS = dict(piston_head=34, redstone_wire=55, unlit_redstone_torch=75, end_portal_frame=120,
                  cocoa=127, daylight_detector=151, daylight_detector_inverted=178)
ATTACHMENTS = dict(fire=51, ladder=65, vine=106, observer=218)
IDS = (ATTACHMENTS | CAPS | MECHANISMS | PISTONS | PUMPKINS | TORCHES | RAILS | CONTROLS | FLUIDS | DOORS | STAIRS | GATES | HATCHES
       | LOGS | PILLARS | LEAVES | GLAZED | ANVILS | SAPLINGS | CROPS)
MATERIAL_BITS = {name: i % 4 for group in (LOGS, LEAVES) for i, name in enumerate(group)}
MATERIAL_BITS.update({name: i for i, name in enumerate(SAPLINGS)})
MATERIAL_BITS.update({name: i * 4 for i, name in enumerate(ANVILS)})


def flag(value):
    return "true" if value else "false"


def leaves(version):
    names = list(LEAVES)
    if version >= 2730:
        names.extend(("azalea_leaves", "flowering_azalea_leaves"))
    if version >= 3465:
        names.extend(("mangrove_leaves", "cherry_leaves"))
    if version >= 4189:
        names.append("pale_oak_leaves")
    if version >= 5141:
        names.extend(f"{color}_poplar_leaves" for color in ("orange", "red", "yellow"))
    return names


def double_plants(version):
    names = list(DOUBLE_PLANTS)
    if version >= 1631:
        names.append("tall_seagrass")
    if version >= 3465:
        names.append("pitcher_plant")
    return names


def pillars(version):
    # Ordinary blocks whose only state property is axis. Use a cycle
    # across families so logs are tested against other encodings too.
    names = [*LOGS, *PILLARS]
    if version >= 1631:
        for wood in WOODS:
            names.extend((f"stripped_{wood}_log", f"{wood}_wood", f"stripped_{wood}_wood"))
    if version >= 2730:
        names.extend(("basalt", "polished_basalt", "deepslate", "infested_deepslate"))
        for wood in ("crimson", "warped"):
            for part in ("stem", "hyphae"):
                names.extend((f"{wood}_{part}", f"stripped_{wood}_{part}"))
    if version >= 3465:
        names.extend(("muddy_mangrove_roots", "bamboo_block", "stripped_bamboo_block",
                      "ochre_froglight", "verdant_froglight", "pearlescent_froglight"))
    for wood, since in (("mangrove", 3465), ("cherry", 3465), ("pale_oak", 4189), ("poplar", 5141)):
        if version >= since:
            for part in ("log", "wood"):
                names.extend((f"{wood}_{part}", f"stripped_{wood}_{part}"))
    if version >= 5141:
        names.append("calcite_pillar")
    return names


def wall_torches(version):
    names = list(TORCHES)
    if version >= 2730:
        names.append("soul_wall_torch")
    if version >= 5141:
        names.append("copper_wall_torch")
    return names


def torch_props(target, facing):
    # Only a redstone torch has a lit property. New ones start lit.
    return dict(facing=facing, lit="true") if target == "redstone_wall_torch" else dict(facing=facing)


def saplings(version):
    names = list(SAPLINGS)
    for wood, since in (("cherry", 3465), ("pale_oak", 4189), ("poplar", 5141)):
        if version >= since:
            names.append(wood + "_sapling")
    return names


def growth(version):
    for name, age in product(CROPS, range(8)):
        yield name, dict(age=str(age)), age
    for name, stage in product(saplings(version), range(2)):
        yield name, dict(stage=str(stage)), stage << 3
    # Numeric stems carry an age. Minecraft derives attachment from neighbors.
    if version != 1343:
        for name, facing in product(ATTACHED, FACING):
            yield name, dict(facing=facing), 0


def placements(version):
    # Use every combination of persistence and pending decay in numeric sections.
    for name in leaves(version):
        if version == 1343:
            for flags in (0, 4, 8, 12):
                yield name, {}, flags
        else:
            wet = (False, True) if version >= 3465 else (None,)
            for distance, persistent, water in product(range(1, 8), (False, True), wet):
                props = dict(distance=str(distance), persistent=flag(persistent))
                if water is not None:
                    props["waterlogged"] = flag(water)
                yield name, props, 0
    for name in wall_torches(version):
        for face, direction in enumerate(("east", "west", "south", "north"), 1):
            yield name, torch_props(name, direction), face
    for name in (*GLAZED, *ANVILS, *PUMPKINS):
        for facing, direction in enumerate(("south", "west", "north", "east")):
            yield name, dict(facing=direction), facing
    sides = (*FACING, "up", "down")
    for name in CAPS:
        if version == 1343:
            # The nine top tiles form a 3x3 grid. Metadata 0 and 14
            # represent faces that are all hidden or all exposed.
            for meta in (*range(10), 14):
                row, col = divmod(meta - 1, 3)
                faces = (col == 2, row == 2, col == 0, row == 0, True, False)
                if meta in (0, 14):
                    faces = (meta == 14,) * 6
                yield name, dict(zip(sides, map(flag, faces), strict=True)), meta
        else:
            for faces in product(("false", "true"), repeat=6):
                yield name, dict(zip(sides, faces, strict=True)), 0
    for name, extended in product(PISTONS, (0, 8)):
        for face, direction in enumerate(("down", "up", "north", "south", "west", "east")):
            yield name, dict(facing=direction, extended=flag(extended)), face | extended


def named_families(version):
    if version != 1343:
        yield [f"{name}_slab" for name in WOODS + STONE]
        yield [f"{name}_fence" for name in WOODS]
        yield ["glass_pane"] + [f"{name}_stained_glass_pane" for name in COLORS]
        yield ["cobblestone_wall", "mossy_cobblestone_wall"]
    if version >= 5141:
        yield ["iron_bars"] + [wax + age + "copper_bars" for wax in ("", "waxed_")
                              for age in ("", "exposed_", "weathered_", "oxidized_")]


def surface_families(version):
    """Groups whose full state survives a change of material or finish."""
    if version == 1343:
        return
    both = ("false", "true")
    yield ["grass_block", "podzol", "mycelium"], dict(snowy=both)
    if version < 2730:
        return
    yield ["water_cauldron", "powder_snow_cauldron"], dict(level=("1", "2", "3"))

    def finishes(base):
        return [wax + age + base for wax in ("", "waxed_")
                for age in ("", "exposed_", "weathered_", "oxidized_")]

    lanterns = ["lantern", "soul_lantern"]
    if version >= 4189:
        yield finishes("copper_grate"), dict(waterlogged=both)
        yield finishes("copper_bulb"), dict(lit=both, powered=both)
    if version >= 5141:
        lanterns.extend(finishes("copper_lantern"))
        yield ["iron_chain", *finishes("copper_chain")], dict(axis="xyz", waterlogged=both)
        yield finishes("lightning_rod"), dict(facing=(*FACING, "up", "down"), powered=both, waterlogged=both)
    yield lanterns, dict(hanging=both, waterlogged=both)


def controls(version):
    types = ["stone", "oak"] if version == 1343 else ["stone", *WOODS]
    if version >= 2730:
        types.extend(("polished_blackstone", "crimson", "warped"))
    if version >= 3465:
        types.extend(("mangrove", "cherry", "bamboo"))
    if version >= 4189:
        types.append("pale_oak")
    if version >= 5141:
        types.append("poplar")
    yield [f"{t}_button" for t in types]
    yield [f"{t}_pressure_plate" for t in types]
    yield ["light_weighted_pressure_plate", "heavy_weighted_pressure_plate"]


def control_states(version):
    buttons, plates, weighted = controls(version)
    for name in buttons:
        if version == 1343:
            for facing, pressed in product(range(6), (0, 8)):
                yield name, {}, facing | pressed
        else:
            for face, facing, powered in product(("floor", "wall", "ceiling"), FACING, ("true", "false")):
                yield name, dict(face=face, facing=facing, powered=powered), 0
    for name, pressed in product(plates, range(2)):
        yield name, dict(powered=flag(pressed)), pressed
    for name, power in product(weighted, range(16)):
        yield name, dict(power=str(power)), power


def scheduled_controls(version, entries, mapping, pending=()):
    # The tick names in a 1.12.2 world predate the oak prefix.
    ticks = n.List[n.Compound]()
    for (x, y, z), name, props, meta in entries:
        # Even persistent leaves can be waiting for a distance update.
        if version != 1343 and name.endswith("_leaves"):
            on = True
        elif name in pending:
            on = True
        elif not name.endswith(("_button", "_pressure_plate", "lightning_rod", "detector_rail")):
            continue
        elif version == 1343:
            on = meta & 8 if name.endswith(("_button", "detector_rail")) else meta
        else:
            on = props.get("powered") == "true" or int(props.get("power", 0))
        if on:
            target = mapping.get(name, name)
            if version == 1343:
                target = target.replace("oak_", "wooden_")
                if target == "redstone_wall_torch":
                    target = "redstone_torch"
            ticks.append(n.Compound(i=n.String("minecraft:" + target), x=n.Int(x), y=n.Int(y), z=n.Int(z),
                                    t=n.Int(len(ticks) + 1), p=n.Int(len(ticks) % 7 - 3)))
    return ticks


def scheduled_water(entries):
    ticks = n.List[n.Compound]()
    for (x, y, z), _, props, _ in entries:
        if props.get("waterlogged") == "true":
            ticks.append(n.Compound(i=n.String("minecraft:water"), x=n.Int(x), y=n.Int(y), z=n.Int(z),
                                    t=n.Int(len(ticks) + 1), p=n.Int(len(ticks) % 7 - 3)))
    return ticks


def candles(version):
    if version >= 2730:
        for block in ("candle", "candle_cake"):
            yield [block] + [f"{color}_{block}" for color in COLORS]


def candle_states(version):
    for group in candles(version):
        for name in group:
            if name.endswith("_cake"):
                for lit in ("false", "true"):
                    yield name, dict(lit=lit)
            else:
                for count in range(1, 5):
                    for lit, wet in ((False, False), (True, False), (False, True)):
                        yield name, dict(candles=str(count), lit=flag(lit), waterlogged=flag(wet))


def connected_states(version):
    # Before 1.16 a wall side was a boolean. Minecraft upgrades true to low.
    boolean = ("false", "true")
    for group in named_families(version):
        for name in group:
            if name.endswith("_slab"):
                for half, wet in product(("bottom", "top", "double"), boolean):
                    if half != "double" or wet == "false":
                        yield name, dict(type=half, waterlogged=wet)
                continue
            wall = name.endswith("_wall")
            sides = ("none", "low", "tall") if wall and version >= 2730 else boolean
            for values in product(sides, repeat=4):
                for waterlogged, up in product(boolean, boolean if wall else (None,)):
                    props = dict(zip(FACING, values, strict=True), waterlogged=waterlogged)
                    if wall:
                        props["up"] = up
                    yield name, props


def layout(version):
    # All legal lower/upper combinations. The halves are stored independently.
    for i, name in enumerate(DOORS):
        for pair in range(32):
            x, z = divmod(i * 32 + pair, 16)
            lower, upper = divmod(pair, 4)
            props = dict(facing=FACING[lower & 3], open=flag(lower & 4),
                         hinge="right" if upper & 1 else "left", powered=flag(upper & 2))
            yield (x, 15, z), name, dict(props, half="lower"), lower
            yield (x, 16, z), name, dict(props, half="upper"), upper | 8
    # A plant crosses the boundary between two independently encoded sections.
    # In 1.12.2 only the lower block carries the species.
    for z, name in enumerate(double_plants(version)):
        yield (14, 15, z), name, dict(half="lower"), z
        yield (14, 16, z), name, dict(half="upper"), 8
    for x, name in enumerate(pillars(version) if version == 1343 else LOGS):
        for z, axis in enumerate("yxz"):
            yield (x, 4, z), name, dict(axis=axis), z * 4
    slot = 0
    for group, count in ((STAIRS, 8), (GATES, 16), (HATCHES, 16)):
        for name in group:
            for meta in range(count):
                props = dict(facing=FACING[meta & 3])
                if group is GATES:
                    props.update(open=flag(meta & 4), powered=flag(meta & 8), in_wall=flag(meta & 2))
                else:
                    props.update(waterlogged=flag(meta & 1))
                    if group is STAIRS:
                        props.update(half="top" if meta & 4 else "bottom", shape=SHAPES[meta % 5])
                    else:
                        props.update(half="top" if meta & 8 else "bottom", open=flag(meta & 4), powered=flag(meta & 2))
                yield (slot % 16, 32, slot // 16), name, props, meta
                slot += 1

    if version == 1343:
        for i, (name, props, bits) in enumerate(growth(version)):
            yield (i % 16, 37, i // 16), name, props, bits
        for i, (name, props, bits) in enumerate(control_states(version)):
            yield (i % 16, 36, i // 16), name, props, bits
        for i, (name, props, bits) in enumerate(placements(version)):
            yield (i % 16, 33, i // 16), name, props, bits
        for z, name in enumerate(FLUIDS):
            for level in range(16):
                yield (level, 35, z), name, dict(level=str(level)), level
        for i, name in enumerate(SLABS):
            yield (i, 34, 0), name, {"type": "bottom"}, 0
            yield (i, 34, 1), name, {"type": "double"}, 0
            yield (i, 34, 2), name + "_top", {"type": "top"}, 8
        return
    # Distribute unique states so every section still has an eight-bit palette.
    states = list(connected_states(version))
    for group, dimensions in surface_families(version):
        for name, *values in product(group, *dimensions.values()):
            states.append((name, dict(zip(dimensions, values, strict=True))))
    states.extend(candle_states(version))
    states.extend((name, props) for name, props, _ in control_states(version))
    states.extend((fluid, dict(level=str(level))) for fluid in ("water", "lava") for level in range(16))
    states.extend((name, dict(axis=axis)) for name in pillars(version) if name not in LOGS for axis in "yxz")
    states.extend((name, props) for name, props, _ in placements(version))
    states.extend((name, props) for name, props, _ in growth(version))
    count = (len(states) + 254) // 255
    for index, (name, props) in enumerate(states):
        slot, section = divmod(index, count)
        yield (slot % 16, (3 + section) * 16, slot // 16), name, props, 0


def make_section(version, y, mapping, entries):
    indices, metadata = bytearray(4096), bytearray(2048)
    # The installed 26.3, 26.4 and 26.4.1 clients all read id/properties.
    # Classic Name/Properties entries decode as air at these data versions.
    modern = version >= 5009
    air = n.Compound({"": n.String("minecraft:air")}) if modern else n.Compound(Name=n.String("minecraft:air"))
    palette = n.List[n.Compound]([air])
    for (x, height, z), source, props, bits in entries:
        if height // 16 != y:
            continue
        name = mapping.get(source, source)
        i = (height % 16) * 256 + z * 16 + x
        if version == 1343:
            if name in DOUBLE_PLANTS:
                indices[i] = 175
                meta = DOUBLE_PLANTS.index(name) if props["half"] == "lower" else 8
                bits = 0
            elif name.removesuffix("_top") in SLABS:
                single, double, meta = SLABS[name.removesuffix("_top")]
                indices[i] = double if props["type"] == "double" else single
            else:
                indices[i], meta = IDS[name], MATERIAL_BITS.get(name, 0)
                if name == "quartz_pillar":
                    # Quartz uses consecutive metadata rather than the high bits.
                    bits = {"y": 2, "x": 3, "z": 4}[props["axis"]]
            metadata[i // 2] |= (bits | meta) << (4 * (i % 2))
        else:
            if name != source and source in wall_torches(version):
                props = torch_props(name, props["facing"])
            block = n.String("minecraft:" + name)
            attrs = n.Compound({k: n.String(v) for k, v in props.items()})
            indices[i] = len(palette)
            palette.append(n.Compound(id=block, properties=attrs) if modern else n.Compound(Name=block, Properties=attrs))
    section = n.Compound(Y=n.Byte(y))
    if version == 1343:
        section.update(Blocks=n.ByteArray(memoryview(indices).cast("b")), Data=n.ByteArray(memoryview(metadata).cast("b")))
    else:
        # Four and eight bits work for both compact and padded encodings.
        if len(palette) <= 16:
            indices = bytes(a | b << 4 for a, b in zip(indices[::2], indices[1::2], strict=True))
        else:
            assert 128 < len(palette) <= 256
        data = n.LongArray([int.from_bytes(indices[i:i+8], "little", signed=True) for i in range(0, len(indices), 8)])
        if version < 2800:
            section.update(Palette=palette, BlockStates=data)
        else:
            section["block_states"] = n.Compound(palette=palette, data=data)
    return section


def replacements(version):
    rules = {}
    for group in (DOORS, STAIRS, GATES, HATCHES, LOGS, leaves(version), GLAZED, ANVILS,
                  PUMPKINS, CAPS, wall_torches(version), *named_families(version), *candles(version), *controls(version)):
        names = list(group)
        rules.update(zip(names, names[1:] + names[:1]))
    if version == 1343:
        names = list(SLABS)
        for old, new in zip(names, names[1:] + names[:1], strict=True):
            rules[old] = new
            rules[old + "_top"] = new + "_top"
    return rules


def material_chunk(version, entries, *, pending=()):
    ys = sorted({pos[1] // 16 for pos, *_ in entries})
    sections = n.List([make_section(version, y, {}, entries) for y in ys])
    body = n.Compound(xPos=n.Int(0), zPos=n.Int(0))
    body["status" if version >= 5116 else "Status"] = n.String("minecraft:full" if version >= 2800 else "full")
    body["TileTicks" if version < 2800 else "block_ticks"] = scheduled_controls(version, entries, {}, pending)
    if version != 1343:
        body["LiquidTicks" if version < 2800 else "fluid_ticks"] = scheduled_water(entries)
    if version < 2800:
        body.update(Sections=sections, TileEntities=n.List[n.Compound]())
        body = n.Compound(Level=body)
    else:
        body.update(sections=sections, block_entities=n.List[n.Compound](), yPos=n.Int(-4))
    return n.File(dict(body, DataVersion=n.Int(version)))


def material_region(version, entries, *, pending=()):
    buf = io.BytesIO()
    material_chunk(version, entries, pending=pending).write(buf)
    return bytes(fixture(buf.getvalue(), 0, 0))


def materials(version):
    rules = replacements(version)
    rules.update(piston="sticky_piston", sticky_piston="piston")
    for group, _ in surface_families(version):
        rules.update(zip(group, group[1:] + group[:1], strict=True))
    rules.update(water="lava", lava="water")
    if version == 1343:
        rules.update(flowing_water="flowing_lava", flowing_lava="flowing_water")
    if version != 1343:
        rules.update(zip(ATTACHED, reversed(ATTACHED), strict=True))
    for names in (pillars(version), double_plants(version), saplings(version), list(CROPS)):
        rules.update(zip(names, names[1:] + names[:1], strict=True))
    entries = list(layout(version))
    source = material_region(version, entries)

    def upgraded(name):
        if version == 1343:
            name = name.removesuffix("_top").removeprefix("flowing_")
            if name == "stone_slab":
                name = "smooth_stone_slab"
        return "minecraft:" + name

    before, after = {}, {}
    for pos, name, props, _ in entries:
        # Let the game's data fixer derive the full states from numeric metadata.
        if version < 2730 and name.endswith("_wall"):
            props = {k: ("low" if v == "true" else "none") if k in FACING else v for k, v in props.items()}
        check_props = (version != 1343 or "type" in props or "axis" in props or name in DOUBLE_PLANTS
                       or name in FLUIDS or name in CROPS or name in SAPLINGS or name in PISTONS or name in CAPS)
        if name in wall_torches(version):
            before[pos] = (upgraded(name), props)
            after[pos] = (upgraded(rules[name]), torch_props(rules[name], props["facing"]))
        else:
            before[pos] = (upgraded(name), props if check_props or name in PUMPKINS else {})
            after[pos] = (upgraded(rules[name]), before[pos][1])
    expected = {1343: 1116, 1631: 2360, 2230: 2360, 2730: 3278, 3465: 3570, 4189: 3686, 5141: 4383}
    assert len(before) == len(entries) == expected[version], (version, len(before), len(entries))
    return source, rules, before, after


def rails(version):
    """Cover all legal shapes, both power levels and, from 20w45a, both fluid states."""
    shapes = ("north_south", "east_west", "ascending_east", "ascending_west", "ascending_north",
              "ascending_south", "south_east", "south_west", "north_west", "north_east")
    entries, rules, before, after = [], {}, {}, {}
    for row, name in enumerate(RAILS):
        target = "powered_rail" if name == "activator_rail" else name
        if name == "powered_rail":
            key, value = "powered", "true"
        else:
            key, value = "shape", "north_east" if name == "rail" else "ascending_south"
        rules[name] = f"{{Name:{target},Properties:{{{key}:'{value}'}}}}"
        for wet in range(2 if version >= 2681 else 1):
            for x in range(10 if name == "rail" else 12):
                pos = (x, 16 * (1 + row + 4 * wet), 1)
                bits = x if name == "rail" or x < 6 else x + 2
                props = dict(shape=shapes[x if name == "rail" else x % 6])
                if name != "rail":
                    props["powered"] = flag(bits & 8)
                if version >= 2681:
                    props["waterlogged"] = flag(wet)
                entries.append((pos, name, props, bits))
                before[pos] = "minecraft:" + name, props
                after[pos] = "minecraft:" + target, props | {key: value}
    return material_region(version, entries), rules, before, after


def verify_rails(exe, root, version):
    source, rules, before, after = rails(version)
    folder = root / "input"
    (folder / REGION).parent.mkdir(parents=True)
    (folder / REGION).write_bytes(source)
    fields = ",".join(f"{old}={new}" for old, new in rules.items())
    run(exe, "-m", "change", "-w", folder, "-o", root / "edited", "--fields", f'ReplaceBlocks="{fields}"')
    assert (folder / REGION).read_bytes() == source

    def chunk(directory):
        [(slot, stamp, data)] = records(directory / REGION)
        assert slot == 0 and int.from_bytes(stamp, "big") == 1700000000
        tag = parse(data)
        return tag.get("Level", tag)

    old, new = chunk(folder), chunk(root / "edited")
    for key in ("TileTicks", "LiquidTicks", "block_ticks", "fluid_ticks"):
        if key in old:
            assert canonical(old[key]) == canonical(new[key]), (version, key, len(old[key]), len(new[key]))
    checked = set()
    for section in new.get("Sections", new.get("sections")):
        y = int(section["Y"]) * 16
        if version != 1343:
            blocks = section.get("block_states", section)
            palette = blocks.get("palette", blocks.get("Palette"))
            slots = indices(blocks.get("data", blocks.get("BlockStates")), len(palette), version >= 2529)
        for pos, (name, props) in after.items():
            if pos[1] != y:
                continue
            i = pos[2] * 16 + pos[0]
            if version == 1343:
                assert int(section["Blocks"][i]) & 255 == RAILS[name.removeprefix("minecraft:")]
                bits = (int(section["Data"][i // 2]) >> (4 * (i % 2))) & 15
                expected = 9 if name == "minecraft:rail" else 5 | (8 if props["powered"] == "true" else 0)
                if before[pos][0] == "minecraft:powered_rail":
                    expected = pos[0] % 6 | 8
                assert bits == expected, (pos, bits, expected)
            else:
                state = palette[int(slots[i])]
                got = state.get("id", state.get("Name")), state.get("properties", state.get("Properties"))
                assert got == (name, props), (version, pos, got, after[pos])
            checked.add(pos)
    assert checked == after.keys()
    print(f"DataVersion {version} verified {len(checked)} rail edits and scheduled updates")


def verify(exe, root, version):
    source, rules, before, _ = materials(version)
    entries = list(layout(version))
    world = root / "source"
    (world / REGION).parent.mkdir(parents=True)
    (world / REGION).write_bytes(source)
    original, = records(world / REGION)
    verify_doors(exe, root, version, entries, original)
    for label, changes, expected in (("edited", rules, rules), ("restored", {v: k for k, v in rules.items()}, {})):
        dst = root / label
        fields = ",".join(f"{old}={new}" for old, new in changes.items())
        run(exe, "-m", "change", "-w", world, "-o", dst, "--fields", f'ReplaceBlocks="{fields}"')
        updated, = records(dst / REGION)
        assert original[:2] == updated[:2]
        chunk = parse(updated[2])
        body = chunk.get("Level", chunk)
        sections = {int(s["Y"]): s for s in body.get("Sections", body.get("sections"))}
        assert set(sections) == {pos[1] // 16 for pos in before}
        for y, actual in sections.items():
            wanted = make_section(version, y, expected, entries)
            if version == 1343:
                for key in ("Blocks", "Data"):
                    assert actual[key].tobytes() == wanted[key].tobytes(), (version, label, y, key)
            else:
                got, want = palette_values(actual), palette_values(wanted)
                different = (got != want).nonzero()[0]
                if len(different):
                    i = different[0]
                    raise AssertionError((version, label, y, i, got[i], want[i]))
        ticks = body["TileTicks" if version < 2800 else "block_ticks"]
        wanted = scheduled_controls(version, entries, expected)
        assert canonical(ticks) == canonical(wanted), (version, label, len(ticks), len(wanted))
        if version != 1343:
            water = body["LiquidTicks" if version < 2800 else "fluid_ticks"]
            wanted = scheduled_water(entries)
            assert canonical(water) == canonical(wanted), (version, label, "water", len(water), len(wanted))
        world = dst
    if version != 1343:
        verify_water_edits(exe, root, version, entries, original)
    assert (root / "source" / REGION).read_bytes() == source
    print(f"DataVersion {version} changed and restored {len(before)} blocks across {len(sections)} sections")


def numeric_mechanism(name, props):
    # 1.12.2 stores the torch and detector switches in the block ID.
    six = ("down", "up", "north", "south", "west", "east")
    side = ("south", "west", "north", "east")
    if name in PISTONS:
        return name, six.index(props["facing"]) | (8 if props["extended"] == "true" else 0)
    if name == "piston_head":
        return name, six.index(props["facing"])
    if name == "cocoa":
        return name, side.index(props["facing"]) | (int(props["age"]) << 2)
    if name == "end_portal_frame":
        return name, side.index(props["facing"]) | (4 if props["eye"] == "true" else 0)
    if name in TORCHES:
        block = "unlit_redstone_torch" if props.get("lit") == "false" else name
        return block, 1 + ("east", "west", "south", "north").index(props["facing"])
    if name == "daylight_detector":
        return ("daylight_detector_inverted" if props["inverted"] == "true" else name), int(props["power"])
    assert name == "redstone_wire"
    return name, int(props["power"])


def mechanisms(version):
    """Patch one property at a time across numeric and named palettes."""
    rules = {}
    before, after, entries = {}, {}, []

    def place(x, y, name, props, field, value, target=None):
        target = target or name
        pos = (x, 16 * y, 0)
        stored, bits = numeric_mechanism(name, props) if version == 1343 else (name, 0)
        entries.append((pos, stored, props, bits))
        before[pos] = "minecraft:" + name, props
        after[pos] = "minecraft:" + target, props | {field: value}
        rule = f"{{Name:{target},Properties:{{{field}:'{value}'}}}}"
        assert rules.setdefault(name, rule) == rule

    for y in range(16):
        side = FACING[y % 4]
        face = ("up", "down", *FACING)[y % 6]
        state = flag(y & 1)
        place(0, y, "piston", dict(facing=face, extended=flag(y & 2)), "facing", "east", "sticky_piston")
        place(1, y, "sticky_piston", dict(facing=face, extended=flag(y & 2)), "extended", "false", "piston")
        place(2, y, "piston_head", dict(facing=face, type="normal", short=flag(version != 1343 and y & 2)), "type", "sticky")
        place(3, y, "end_portal_frame", dict(facing=side, eye=flag(y & 4)), "eye", "true")
        place(4, y, "cocoa", dict(facing=side, age=str(y % 3)), "age", "1")
        place(5, y, "redstone_wall_torch", dict(facing=side, lit=flag(y & 4)), "facing", "east")
        place(6, y, "wall_torch", dict(facing=side), "lit", "false", "redstone_wall_torch")
        place(7, y, "daylight_detector", dict(power=str(y), inverted=state), "power", "7")
        wire = dict(north="up" if y & 1 else "side", south="side", east="none", west="none", power=str(y))
        if version == 1343:
            wire = dict(power=str(y))  # Connections follow neighboring blocks.
        place(8, y, "redstone_wire", wire, "power", "5")
    pending = ("redstone_wall_torch", "unlit_redstone_torch", "redstone_wire",
               "daylight_detector", "daylight_detector_inverted")
    return material_region(version, entries, pending=pending), rules, before, after


def attachments(version):
    """Edit one setting while retaining all other faces, pulse states and water."""
    rules, before, after, entries = {}, {}, {}, []

    def place(x, name, props, field, value, bits=0, target=None):
        pos = (x, 16 * row, 0)
        target = target or name
        entries.append((pos, name, props, bits))
        before[pos] = "minecraft:" + name, props
        after[pos] = "minecraft:" + target, props | {field: value}
        rule = f"{{Name:{target},Properties:{{{field}:'{value}'}}}}"
        assert rules.setdefault(name, rule) == rule

    directions = ("down", "up", "north", "south", "west", "east")
    for row in range(16):
        face = directions[row % 6]
        side = FACING[row % 4]
        wet = flag(row & 1)
        sides = {key: flag(row & 1 << bit) for bit, key in enumerate(("south", "west", "north", "east"))}
        # The old format derives the top of a vine and every face of a fire.
        vine = sides if version == 1343 else dict(sides, up=flag(row & 4))
        fire = dict(age=str(row))
        ladder = dict(facing=side)
        if version != 1343:
            fire.update(vine)
            ladder["waterlogged"] = wet
        observer = dict(facing=face, powered=flag(row & 8))
        place(0, "observer", observer, "facing", "east", directions.index(face) | (row & 8))
        place(1, "ladder", ladder, "facing", "west", directions.index(side))
        place(2, "vine", vine, "north", "true", row)
        place(3, "fire", fire, "age", "5", row)
        if version == 1343:
            continue
        faces = dict(vine, down=flag(row & 8))
        place(4, "chorus_plant", faces, "north", "true")
        place(5, "mushroom_stem", faces, "up", "true")
        place(6, "brown_mushroom_block", faces, "east", "false", target="red_mushroom_block")
        place(7, "red_mushroom_block", faces, "west", "true", target="brown_mushroom_block")
        if version >= 2230:
            place(8, "bamboo", dict(age=str(row & 1), stage=str((row >> 1) & 1),
                                    leaves=("none", "small", "large")[row % 3]), "leaves", "small")
            place(9, "scaffolding", dict(bottom=flag(row & 4), distance=str(row % 8), waterlogged=wet),
                  "distance", "3")
        if version >= 2730:
            size = ("tip_merge", "tip", "frustum", "middle", "base")[row % 5]
            drip = dict(vertical_direction=directions[(row >> 1) & 1], thickness=size, waterlogged=wet)
            place(10, "pointed_dripstone", drip, "thickness", "tip")
            place(11, "glow_lichen", dict(faces, waterlogged=wet, south="true"), "north", "true")
        if version >= 3465:
            place(12, "sculk_vein", dict(faces, waterlogged=wet, south="true"), "up", "true")
    pending = ("fire", "observer", "chorus_plant", "bamboo", "scaffolding", "pointed_dripstone")
    return material_region(version, entries, pending=pending), rules, before, after


def check_partial_states(root, exe, version):
    """Make one real edit per multi-property block using the game's state registry."""
    from validate_colors import parse_state

    defaults = dict(parse_state(s) for s in (root / "defaults.txt").read_text(encoding="utf-8").splitlines())
    blocks = [name for name, props in defaults.items() if len(props) > 1]
    targets = {}
    for line in (root / "expected.tsv").read_text(encoding="utf-8").splitlines():
        name, props = parse_state(line.split("\t")[1])
        initial = defaults[name]
        if len(initial) < 2 or name in targets:
            continue
        # Preserve the pair layout. Test note pitch independently of instrument.
        key = next(iter(initial))
        if name.endswith("_door"):
            key = "open"
        elif name.endswith("_bed"):
            key = "occupied"
        elif name == "note_block":
            key = "note"
        elif name in ("pitcher_crop", "small_dripleaf"):
            key = "age" if name == "pitcher_crop" else "facing"
        if initial[key] != props[key] and (initial | {key: props[key]}) == props:
            targets[name] = key, props[key]
    assert set(blocks) == set(targets), set(blocks) - targets.keys()

    # Four independent 8-bit sections keep the test below the Windows
    # command-line limit and include the other half of each paired block.
    for batch in range(4):
        entries, expected, rules = [], [], []
        for i, name in enumerate(blocks[batch::4]):
            props = defaults[name]
            key, value = targets[name]
            rules.append(f"{name}={{Name:{name},Properties:{{{key}:'{value}'}}}}")
            x, z = i % 16, i // 16 + 1
            positions = [((x, 2, z), props)]
            if "half" in props and props["half"] == "lower":
                positions.append(((x, 3, z), dict(props, half="upper")))
            elif name.endswith("_bed"):
                assert props["part"] == "foot" and props["facing"] == "north"
                positions = [((x, 6, z), props), ((x, 6, z - 1), dict(props, part="head"))]
            for pos, state in positions:
                entries.append((pos, name, state, 0))
                expected.append((pos, name, state | {key: value}, 0))
        assert len(entries) == len({pos for pos, *_ in entries})
        data = material_region(version, entries)
        src = root / f"partial-{batch}"
        dst = root / f"patched-{batch}"
        (src / REGION).parent.mkdir(parents=True)
        (src / REGION).write_bytes(data)
        run(exe, "-m", "change", "-w", src, "-o", dst, "--fields", 'ReplaceBlocks="' + ",".join(rules) + '"')
        record, = records(dst / REGION)
        got = palette_values(parse(record[2])["sections"][0])
        want = palette_values(make_section(version, 0, {}, expected))
        different = (got != want).nonzero()[0]
        if len(different):
            i = different[0]
            raise AssertionError((version, i, got[i], want[i]))
        assert (src / REGION).read_bytes() == data
    print(f"Verified one-property edits on all {len(blocks)} multi-property blocks at DataVersion {version}")


def buildings(version):
    """Patch one field per placement. Keep wet positions and tick delays fixed."""
    source, _, before, _ = materials(version)
    after = before.copy()
    rules = {}
    patches = {}

    def group(names, key, value):
        names = list(names)
        for name, target in zip(names, names[1:] + names[:1], strict=True):
            patches[name] = target, key, value
            rules[name] = f"{{Name:{target},Properties:{{{key}:'{value}'}}}}"

    group(STAIRS, "half", "top")
    group(GATES, "open", "false")
    group(HATCHES, "facing", "west")
    if version == 1343:
        # The two old IDs group all six species. Work from the actual
        # numeric metadata, independent of the named fixture's test values.
        rules["wooden_slab"] = "{Name:wooden_slab,Properties:{type:double}}"
        rules["double_wooden_slab"] = "{Name:wooden_slab,Properties:{type:top}}"
    else:
        for names in named_families(version):
            if names[0].endswith("_slab"):
                group(names, "type", "top")
            elif names[0].endswith("_wall"):
                group(names, "west", "true" if version < 2503 else "tall")
            else:
                group(names, "north", "true")
        for names in candles(version):
            if names[0] == "candle":
                group(names, "candles", "3")
            else:
                group(names, "lit", "true")
        for names, _ in surface_families(version):
            if names[0] == "lantern":
                group(names, "hanging", "true")
            elif names[0] == "iron_chain":
                group(names, "axis", "z")
            elif names[0] == "copper_bulb":
                group(names, "lit", "false")
            elif names[0] == "lightning_rod":
                group(names, "facing", "west")

    for pos, name, props, meta in layout(version):
        if version == 1343:
            if name in STAIRS:
                props = dict(facing=("east", "west", "south", "north")[meta & 3],
                             half="top" if meta & 4 else "bottom")
            elif name in GATES:
                props = dict(facing=("south", "west", "north", "east")[meta & 3],
                             open=flag(meta & 4), powered=flag(meta & 8))
            elif name in HATCHES:
                props = dict(facing=("north", "south", "west", "east")[meta & 3],
                             half="top" if meta & 8 else "bottom", open=flag(meta & 4))
            elif SLABS.get(name.removesuffix("_top"), (None,))[0] == 126:
                goal = "top" if props["type"] == "double" else "double"
                after[pos] = before[pos][0], dict(type=goal)
                continue
            else:
                continue
            before[pos] = "minecraft:" + name, props
        if name in patches:
            target, key, value = patches[name]
            # The game reads booleans as low or absent sides after upgrading.
            if name.endswith("_wall") and version < 2503:
                value = "low"
            after[pos] = "minecraft:" + target, before[pos][1] | {key: value}
    return source, rules, before, after


def door_changes(step):
    names = list(DOORS)
    patches = [
        dict(open="true"), dict(hinge="left"), dict(powered="false"), dict(facing="south"),
        dict(open="false", facing="west"), dict(hinge="right", powered="true"),
        dict(facing="north", open="true", hinge="left", powered="false"),
    ]
    mapping = dict(zip(names, names[step:] + names[:step], strict=True))
    edits = dict(zip(names, patches[step:] + patches[:step], strict=True))
    fields = {}
    for source, target in mapping.items():
        attrs = ",".join(f"{k}:'{v}'" for k, v in edits[source].items())
        fields[source] = f"{{Name:{target},Properties:{{{attrs}}}}}"
    return mapping, edits, fields


def doors(version):
    """Full before and after states for the Minecraft load and resave check."""
    source, _, before, _ = materials(version)
    mapping, edits, rules = door_changes(1)
    after = before.copy()
    for pos, name, props, _ in layout(version):
        if name in edits:
            before[pos] = ("minecraft:" + name, props)
            after[pos] = ("minecraft:" + mapping[name], props | edits[name])
    return source, rules, before, after


def verify_doors(exe, root, version, entries, original):
    """Check the 32 placements of each material, including edits that leave one half unchanged."""
    def values(section):
        # Merging identical placements can shrink the palette to seven bits.
        # Before 1.16 those indices can straddle two consecutive words.
        if version >= 2529:
            return palette_values(section)
        palette = np.array([json.dumps(b.unpack(), sort_keys=True) for b in section["Palette"]], object)
        return palette[indices(section["BlockStates"], len(palette), padded=False)]

    for step in (0, 1):
        mapping, edits, rules = door_changes(step)
        fields = [f"{k}={v}" for k, v in rules.items()]
        dst = root / f"doors-{step}"
        run(exe, "-m", "change", "-w", root / "source", "-o", dst,
            "--fields", 'ReplaceBlocks="' + ",".join(fields) + '"')
        updated, = records(dst / REGION)
        assert updated[:2] == original[:2]
        chunk = parse(updated[2])
        body = chunk.get("Level", chunk)
        sections = {int(s["Y"]): s for s in body.get("Sections", body.get("sections"))}
        expected = []
        for pos, name, props, bits in entries:
            if name in edits:
                props = props | edits[name]
                if props["half"] == "lower":
                    bits = FACING.index(props["facing"]) + 4 * (props["open"] == "true")
                else:
                    bits = 8 + (props["hinge"] == "right") + 2 * (props["powered"] == "true")
            expected.append((pos, name, props, bits))
        for y in (0, 1):
            actual = sections[y]
            wanted = make_section(version, y, mapping, expected)
            if version == 1343:
                for key in ("Blocks", "Data"):
                    assert actual[key].tobytes() == wanted[key].tobytes(), (version, step, y, key)
            else:
                assert np.array_equal(values(actual), values(wanted)), (version, step, y)
    pairs = sum(name in DOORS and props["half"] == "lower" for _, name, props, _ in entries)
    assert pairs == len(DOORS) * 32
    print(f"DataVersion {version} checked {pairs} door pairs in place and across materials")


def verify_water_edits(exe, root, version, entries, original):
    """Check water, distance and power updates independently on partial edits."""
    stairs = dict(half="top", shape="straight", facing="east")
    edits = {
        "oak_stairs": ("spruce_stairs", dict(stairs, waterlogged="true")),
        "birch_stairs": ("birch_stairs", dict(stairs, waterlogged="true")),
        "jungle_stairs": ("oak_slab", dict(type="top", waterlogged="true")),
        "acacia_stairs": ("oak_stairs", dict(stairs, waterlogged="false")),
        "spruce_stairs": ("spruce_stairs", stairs),
        "oak_leaves": ("birch_leaves", dict(persistent="false")),
        "spruce_leaves": ("spruce_leaves", dict(distance="2")),
    }
    if version >= 2730:
        edits.update(
            candle=("magenta_candle", dict(candles="2")),
            red_candle=("red_candle", dict(lit="false")),
            blue_candle=("lime_candle", dict(waterlogged="false")),
            lantern=("soul_lantern", dict(hanging="true")),
            soul_lantern=("soul_lantern", dict(waterlogged="false")),
        )
    if version >= 3465:
        edits["jungle_leaves"] = ("oak_leaves", dict(waterlogged="false"))
    if version >= 4189:
        edits.update(
            copper_bulb=("exposed_copper_bulb", dict(lit="false")),
            weathered_copper_bulb=("weathered_copper_bulb", dict(powered="true")),
        )
    if version >= 5141:
        edits.update(
            iron_chain=("copper_chain", dict(axis="x")),
            waxed_copper_chain=("waxed_copper_chain", dict(waterlogged="false")),
            lightning_rod=("oxidized_lightning_rod", dict(facing="down")),
            exposed_lightning_rod=("exposed_lightning_rod", dict(waterlogged="false")),
            waxed_lightning_rod=("waxed_lightning_rod", dict(powered="false")),
        )
    rules = []
    for source, (name, props) in edits.items():
        attrs = ",".join(f"{k}:'{v}'" for k, v in props.items())
        rules.append(f"{source}={{Name:{name},Properties:{{{attrs}}}}}")
    dst = root / "water"
    run(exe, "-m", "change", "-w", root / "source", "-o", dst,
        "--fields", 'ReplaceBlocks="' + ",".join(rules) + '"')
    updated, = records(dst / REGION)
    assert updated[:2] == original[:2]
    chunk = parse(updated[2])
    body = chunk.get("Level", chunk)
    sections = {int(s["Y"]): palette_values(s) for s in body.get("Sections", body.get("sections"))}
    removed = set()
    unpowered = set()
    checked = kept = 0
    for pos, source, props, _ in entries:
        if source not in edits:
            continue
        name, attrs = edits[source]
        x, y, z = pos
        actual = json.loads(sections[y // 16][(y % 16) * 256 + z * 16 + x])
        block = "minecraft:" + name
        # Only the stair-to-slab rule crosses families and replaces the full state.
        if source != "jungle_stairs":
            attrs = props | attrs
        if props.get("powered") == "true" and attrs.get("powered") == "false":
            unpowered.add(pos)
        expected = dict(id=block, properties=attrs) if version >= 5009 else dict(Name=block, Properties=attrs)
        assert actual == expected, (version, pos, actual, expected)
        checked += 1
        if props.get("waterlogged") == "true":
            if attrs.get("waterlogged") == "true":
                kept += 1
            else:
                removed.add(pos)
    expected_counts = {
        1631: (68, 16, 4, 0), 2230: (68, 16, 4, 0), 2730: (112, 26, 10, 0),
        3465: (168, 54, 24, 0), 4189: (176, 54, 24, 0), 5141: (260, 81, 39, 12),
    }
    actual_counts = (checked, kept, len(removed), len(unpowered))
    assert actual_counts == expected_counts[version], (version, actual_counts)
    water = body["LiquidTicks" if version < 2800 else "fluid_ticks"]
    wanted = n.List[n.Compound]([t for t in scheduled_water(entries) if (t["x"], t["y"], t["z"]) not in removed])
    assert canonical(water) == canonical(wanted), (version, "explicit water", len(water), len(wanted))
    ticks = body["TileTicks" if version < 2800 else "block_ticks"]
    mapping = {old: new for old, (new, _) in edits.items()}
    wanted = n.List[n.Compound]([t for t in scheduled_controls(version, entries, mapping)
                                 if (t["x"], t["y"], t["z"]) not in unpowered])
    assert canonical(ticks) == canonical(wanted), (version, "explicit controls", len(ticks), len(wanted))
    if unpowered:
        print(f"Cleared {len(unpowered)} lightning rod updates without dropping their water ticks")
    print(f"DataVersion {version} explicit edits at {checked} positions kept {kept} and cleared {len(removed)} water ticks")


def public_region(exe, root, fixture_path, digest, region):
    """Check every block position against a direct substitution in the source palettes."""
    data = fixture_path.read_bytes()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"Expected the pinned test region for {region.name}")
    src, dst = root / "source", root / "edited"
    (src / region).parent.mkdir(parents=True)
    (src / region).write_bytes(data)
    rules = replacements(3465)
    rules.update(redstone_wall_torch="wall_torch", wheat="carrots",
                 pumpkin_stem="melon_stem", melon_stem="pumpkin_stem",
                 smooth_stone_slab="quartz_slab", prismarine_brick_slab="quartz_slab",
                 mossy_stone_brick_slab="stone_brick_slab", mossy_stone_brick_wall="cobblestone_wall")
    for old, new in list(rules.items()):
        if old in LOGS:
            rules[old.replace("_log", "_wood")] = new.replace("_log", "_wood")
    if region.name == "r.11.-5.mca":
        # Preserve the whole-region negative control before editing fences and torches.
        control = root / "unmatched"
        other = ",".join(f"{k}={v}" for k, v in rules.items() if k not in {"oak_fence", "wall_torch"})
        run(exe, "-m", "change", "-w", src, "-o", control, "--fields", f'ReplaceBlocks="{other}"')
        assert list(records(control / region)) == list(records(src / region))
    fields = ",".join(f"{old}={new}" for old, new in rules.items())
    run(exe, "-m", "change", "-w", src, "-o", dst, "--fields", f'ReplaceBlocks="{fields}"')
    assert (src / region).read_bytes() == data
    names = {"minecraft:" + old: "minecraft:" + new for old, new in rules.items()}
    expected = {
        "r.0.0.mca": (43, dict(log=405, stairs=132, door=2, trapdoor=11, fence=202, wall=19,
                              slab_bottom=19, slab_top=3, leaves=3912, torch=2)),
        "r.8.-9.mca": (681, dict(log=2849, stairs=402, gate=18, trapdoor=64, fence=4225,
                                 slab_bottom=8573, slab_top=40, slab_double=978, leaves=55677, anvil=2,
                                 torch=1513, pumpkin=2, wheat=58, stem=56)),
        "r.11.-5.mca": (176, dict(fence=3535, torch=8)),
    }
    counts = Counter()
    changed = 0
    for original, edited in zip(records(src / region), records(dst / region), strict=True):
        assert original[:2] == edited[:2]
        old, new = parse(original[2]), parse(edited[2])
        before, after = old.get("Level", old), new.get("Level", new)
        assert canonical(before.get("TileEntities", before.get("block_entities"))) == canonical(
            after.get("TileEntities", after.get("block_entities"))), original[0]
        touched = False
        for a, b in zip(before.get("Sections", before.get("sections")),
                        after.get("Sections", after.get("sections")), strict=True):
            assert a["Y"] == b["Y"]
            palette = a.get("Palette", a.get("block_states", {}).get("palette", []))
            if any(state["Name"] in names for state in palette):
                values, amounts = np.unique(palette_values(a), return_counts=True)
                for value, amount in zip(values, amounts):
                    state = json.loads(value)
                    name = state["Name"]
                    if name in names:
                        touched = True
                        kind = name.removeprefix("minecraft:").rsplit("_", 1)[-1]
                        if kind == "slab":
                            kind += "_" + state["Properties"]["type"]
                        counts[kind] += int(amount)
                for state in palette:
                    if state["Name"] in names:
                        # Compare with a direct edit of the original palette, keeping
                        # the facing even when the source torch was switched off.
                        if state["Name"] == "minecraft:wall_torch":
                            state["Properties"]["lit"] = n.String("true")
                        elif state["Name"] == "minecraft:redstone_wall_torch":
                            del state["Properties"]["lit"]
                        state["Name"] = n.String(names[state["Name"]])
            if original != edited or touched:
                assert np.array_equal(palette_values(a), palette_values(b)), (original[0], a["Y"])
        if touched:
            changed += 1
        else:
            assert original == edited, original[0]
    assert (changed, counts) == expected[region.name], (region.name, changed, counts)
    print(f"{region.name} verified {sum(counts.values())} replacements across {changed} chunks {dict(counts)}")


def compare_materials(exe, root, jar, version):
    """Run identical rules on two disposable copies. Java edits its input in place."""
    original, _, before, _ = materials(version)
    rules = {"stone_button": "oak_button", "oak_pressure_plate": "stone_pressure_plate",
             "wheat": "carrots", "pumpkin_stem": "melon_stem", "oak_sapling": "dark_oak_sapling",
             "light_weighted_pressure_plate": "heavy_weighted_pressure_plate",
             "brown_mushroom_block": "red_mushroom_block",
             "oak_door": "birch_door", "oak_leaves": "acacia_leaves",
             "quartz_pillar": "purpur_pillar", "hay_block": "bone_block",
             "water": "lava", "carved_pumpkin": "jack_o_lantern", "piston": "sticky_piston",
             "white_glazed_terracotta": "red_glazed_terracotta", "damaged_anvil": "anvil"}
    # Java 2.9 applies numeric rules in sequence. Use one direction for
    # both programs here. The independent round trip tests both directions.
    if version == 3465:
        rules.update(candle="blue_candle", red_candle_cake="candle_cake",
                     lantern="soul_lantern", grass_block="podzol", water_cauldron="powder_snow_cauldron",
                     attached_pumpkin_stem="attached_melon_stem",
                     redstone_wall_torch="wall_torch",
                     oak_slab="birch_slab", oak_fence="spruce_fence",
                     glass_pane="blue_stained_glass_pane", cobblestone_wall="mossy_cobblestone_wall")
    changes = ",".join(f"{a}={b}" for a, b in rules.items())
    fields = f'ReplaceBlocks="{changes}"'
    for app in ("Java", "Rust"):
        src = root / app
        path = src / REGION
        path.parent.mkdir(parents=True)
        path.write_bytes(original)
        if app == "Java":
            run("java", "-jar", jar, "-m", "change", "-w", src, "--fields", fields)
        else:
            dst = root / "output"
            run(exe, "-m", "change", "-w", src, "-o", dst, "--fields", fields)
            assert path.read_bytes() == original
            path = dst / REGION
        record, = records(path)
        doc = parse(record[2])
        body = doc.get("Level", doc)
        sections = {int(s["Y"]): s for s in body.get("Sections", body.get("sections"))}
        if version != 1343:
            sections = {y: palette_values(s) for y, s in sections.items()}
        counts, kept = Counter(), Counter()
        for pos, name, _, meta in layout(version):
            if name not in rules:
                continue
            x, y, z = pos
            section = sections[y // 16]
            i = (y % 16) * 256 + z * 16 + x
            if version == 1343:
                # For both pillar targets layout's axis bits match their
                # stored metadata, even when the source is quartz.
                block = int(section["Blocks"][i]) & 255
                bits = (int(section["Data"][i // 2]) >> (4 * (i % 2))) & 15
                # The Java 2.9 numeric table skips pressed buttons and
                # signal levels above one, and caps with no or all faces.
                skipped = app == "Java" and ((name == "stone_button" and meta >= 8)
                                             or (name == "light_weighted_pressure_plate" and meta > 1)
                                             or (name == "brown_mushroom_block" and meta in (0, 14)))
                if skipped:
                    assert (block, bits) == (IDS[name], meta)
                else:
                    assert block == IDS[rules[name]], (app, name, meta, block)
                matches = not skipped and bits == (meta | MATERIAL_BITS.get(rules[name], 0))
            else:
                state = json.loads(section[i])
                assert state["Name"] == "minecraft:" + rules[name], (app, version, pos, state)
                wanted = before[pos][1]
                if name == "redstone_wall_torch":
                    wanted = dict(facing=wanted["facing"])
                matches = state.get("Properties") == wanted
            counts[name] += 1
            kept[name] += int(matches)
        assert counts["oak_door"] == 64
        assert counts["quartz_pillar"] == counts["hay_block"] == 3
        assert counts["water"] == 16
        assert counts["carved_pumpkin"] == 4
        assert counts["piston"] == 12
        assert counts["redstone_wall_torch"] == (0 if version == 1343 else 4)
        assert counts["wheat"] == counts["pumpkin_stem"] == 8 and counts["oak_sapling"] == 2
        assert counts["attached_pumpkin_stem"] == (0 if version == 1343 else 4)
        assert counts["brown_mushroom_block"] == (11 if version == 1343 else 64)
        assert sum(counts.values()) == (173 if version == 1343 else 686)
        print(f"{app} {version} retained properties: " +
              ", ".join(f"{name} {kept[name]}/{count}" for name, count in counts.items()))
        if app == "Rust":
            assert counts == kept, (counts, kept)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--jar", type=Path, help="Compare the same material changes with MCA Selector 2.9")
    parser.add_argument("--fastanvil", type=Path, help="Pinned FastAnvil 1.19.4 region")
    parser.add_argument("--rust-anvil", type=Path, help="Pinned rust-anvil assets directory")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        for version in RAIL_VERSIONS:
            verify_rails(args.exe.resolve(), Path(tmp) / f"rails-{version}", version)
        for version in VERSIONS:
            verify(args.exe.resolve(), Path(tmp) / str(version), version)
        if args.jar:
            for version in (1343, 3465):
                compare_materials(args.exe.resolve(), Path(tmp) / f"paired-{version}", args.jar.resolve(), version)
        if args.fastanvil:
            public_region(args.exe.resolve(), Path(tmp) / "fastanvil", args.fastanvil, SHA256, REGION)
        if args.rust_anvil:
            from validate_rust_anvil import SAMPLES
            for rx, rz, _, _, digest in SAMPLES:
                name = f"r.{rx}.{rz}.mca"
                public_region(args.exe.resolve(), Path(tmp) / name, args.rust_anvil / name,
                              digest, Path("region") / name)
