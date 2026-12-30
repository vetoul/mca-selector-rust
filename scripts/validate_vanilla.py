"""Check disposable Rust outputs through a local Minecraft Java installation.

Requires a JDK 25, NumPy, Pillow and nbtlib. Only the installed client and its
libraries are used. No credentials, launcher profiles or saves are read.
"""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile

import nbtlib as nbt

import validate_air
import validate_colors
import validate_biome_grids as grids
from validate_anvil import REGION, parse, records
from validate_inventories import DEVICE_VERSIONS, chests, devices
from validate_materials import (RAIL_VERSIONS, VERSIONS as MATERIAL_VERSIONS,
                                attachments, buildings, check_partial_states, doors, materials, mechanisms, rails)
from validate_storage import VERSIONS as STORAGE_VERSIONS, storage
from validate_machines import (check_bee_sites, check_campfire_conflicts, check_machines, check_rejected_edit,
                               check_sign_conflicts, chestturn, chestwater, furnishings,
                               hanging, machines, signs)
from validate_layer_filters import coordinates, create
import validate_mounts as mounts
import validate_shulkers as boxes
import validate_command_modes as modes
import validate_diodes as circuits
from validate_notes import check_numeric_notes, notes
from validate_scripts import canonical, run
from validate_transfers import START, put, terrain
from validate_versions import fixture as chunk_fixture

DATA_VERSIONS = {"26.3": 5023, "26.4": 5136, "26.4.1": 5141}
CLIENT_SHA256 = {
    "26.3": "4508d006323f24fa02876310c192d739af56516eb259000ac50f0909a68c9a2d",
    "26.4": "14299f656b8cd21c26192296a43617c345479f7223e7e58b5383c90e3c459bb3",
    "26.4.1": "32a48281531d930e37901a7dda4bfa945f4ad92cbd3bd00308bfcc63a52809a1",
}


def classpath(home, release="26.3"):
    version = home / "versions" / release
    client = version / f"{release}.jar"
    if hashlib.sha256(client.read_bytes()).hexdigest() != CLIENT_SHA256[release]:
        raise ValueError(f"Expected the unmodified Minecraft Java Edition {release} client")
    manifest = json.loads((version / f"{release}.json").read_text(encoding="utf-8"))
    jars = [client]
    for library in manifest["libraries"]:
        artifact = library["downloads"]["artifact"]
        path = artifact["path"]
        if any(token in path for token in ("natives-", "-linux-", "-osx-", "-macos-")):
            continue
        file = home / "libraries" / path
        # Platform-dependent and optional dependencies can be absent.
        # The verifier uses only the installed class path and never downloads JARs.
        if not file.is_file():
            continue
        if hashlib.sha1(file.read_bytes()).hexdigest() != artifact["sha1"]:
            raise ValueError(f"Library does not match the installed manifest: {path}")
        jars.append(file)
    return os.pathsep.join(str(file.resolve()) for file in jars)


def shulkers(version):
    names = boxes.DYED if version == 1343 else boxes.DYED + ["shulker_box"]
    rules = dict(zip(names, names[1:] + names[:1], strict=True))

    # Check the game upgrade against a control with no edits as well.
    def upgraded(name):
        if version == 1343 and name == "purple_shulker_box":
            return "minecraft:shulker_box"
        return "minecraft:" + name

    before, after = {}, {}
    for i, name in enumerate(names):
        for x, direction in enumerate(boxes.FACINGS):
            pos = (x, (i % 16) * 16, i // 16)
            before[pos] = (upgraded(name), {"facing": direction})
            after[pos] = (upgraded(rules[name]), {"facing": direction})
    return boxes.source(version, names), rules, before, after


def numeric_mounts(version):
    """Check mount, orientation and dye conversion together across a game upgrade."""
    # Before flattening, banner dye damage ran in reverse color order.
    colors = boxes.COLORS[::-1]
    sides = ("north", "south", "west", "east")

    def banner(color, wall):
        return colors[color] + ("_wall_banner" if wall else "_banner")

    def properties(wall, meta):
        return {"facing": sides[meta - 2]} if wall else {"rotation": str(meta)}

    def array(data):
        return nbt.ByteArray(memoryview(data).cast("b"))

    before, after, rules = {}, {}, {}
    sections, tiles = [], []
    for y in range(16):
        blocks, data = bytearray(4096), bytearray(2048)
        for i in range(32):
            x, z = i % 16, i // 16
            wall = z == 1
            old = 2 + (x + y) % 4 if wall else (x + y) % 16
            blocks[i] = 177 if wall else 176
            data[i // 2] |= old << (4 * (i % 2))

            # Each color has both mounts. Turn every standing banner into
            # a wall banner and vice versa while cycling to the next dye.
            source = banner(x, wall)
            target = banner((x + 1) % 16, not wall)
            props = properties(not wall, x if wall else 2 + x % 4)
            pos = (x, y * 16, z)
            before[pos] = ("minecraft:" + source, properties(wall, old))
            after[pos] = ("minecraft:" + target, props)
            key, value = next(iter(props.items()))
            rules[source] = f"{{Name:{target},Properties:{{{key}:'{value}'}}}}"
            pattern = nbt.Compound(Pattern=nbt.String("br"), Color=nbt.Int(15 - y))
            tiles.append(nbt.Compound(id=nbt.String("minecraft:banner"), Base=nbt.Int(x),
                                      x=nbt.Int(x), y=nbt.Int(y * 16), z=nbt.Int(z),
                                      CustomName=nbt.String(f"Tile {y}/{i}"), Patterns=nbt.List([pattern])))
        # Skull direction moves between the metadata nibble and the Rot
        # field. Check both directions through Minecraft's own data fixer.
        for i in range(32, 64):
            x, z = i % 16, i // 16
            wall = z == 3
            old = 2 + x % 4 if wall else 1
            blocks[i] = 144
            data[i // 2] |= (old | (y & 8)) << (4 * (i % 2))
            source = "player_wall_head" if wall else "player_head"
            target = "player_head" if wall else "player_wall_head"
            pos = (x, y * 16, z)
            before[pos] = ("minecraft:" + source, properties(wall, old if wall else x))
            after[pos] = ("minecraft:" + target, properties(not wall, 7 if wall else 4))
            tiles.append(nbt.Compound(id=nbt.String("minecraft:skull"), SkullType=nbt.Byte(3),
                                      x=nbt.Int(x), y=nbt.Int(y * 16), z=nbt.Int(z), Rot=nbt.Byte(x),
                                      Owner=nbt.Compound(Name=nbt.String("Player"))))
        # Sixteen complete beds per section, with both occupancy values
        # for every color and direction. A numeric foot has no occupied bit.
        for dye, color in enumerate(boxes.COLORS):
            facing = (dye + y) % 4
            side, dx, dz = (("south", 0, 1), ("west", -1, 0), ("north", 0, -1), ("east", 1, 0))[facing]
            occupied, requested = bool(y & 4), bool(dye & 1)
            source = color + "_bed"
            target = boxes.COLORS[15 - dye] + "_bed"
            rules[source] = f"{{Name:{target},Properties:{{occupied:'{str(requested).lower()}'}}}}"
            for head, part in enumerate(("foot", "head")):
                x, z = 1 + 4 * (dye % 4) + dx * head, 5 + 3 * (dye // 4) + dz * head
                i = x + 16 * z
                assert 0 <= x < 16 and 4 <= z < 16 and not blocks[i]
                blocks[i] = 26
                meta = facing + 8 * head + 4 * head * occupied
                data[i // 2] |= meta << (4 * (i % 2))
                pos = (x, y * 16, z)
                props = dict(facing=side, part=part, occupied=str(bool(head and occupied)).lower())
                before[pos] = ("minecraft:" + source, props)
                after[pos] = ("minecraft:" + target, dict(props, occupied=str(bool(head and requested)).lower()))
                tiles.append(nbt.Compound(id=nbt.String("minecraft:bed"), color=nbt.Int(dye),
                                          x=nbt.Int(x), y=nbt.Int(y * 16), z=nbt.Int(z)))
        sections.append(nbt.Compound(Y=nbt.Byte(y), Blocks=array(blocks), Data=array(data)))

    rules["player_head"] = "{Name:player_wall_head,Properties:{facing:west}}"
    rules["player_wall_head"] = "{Name:player_head,Properties:{rotation:'7'}}"
    body = nbt.Compound(xPos=nbt.Int(0), zPos=nbt.Int(0), TerrainPopulated=nbt.Byte(1),
                        LightPopulated=nbt.Byte(1), HeightMap=nbt.IntArray([0] * 256),
                        Biomes=array(bytearray([1] * 256)), Entities=nbt.List([]),
                        Sections=nbt.List(sections), TileEntities=nbt.List(tiles))
    buf = io.BytesIO()
    nbt.File({"DataVersion": nbt.Int(version), "Level": body}).write(buf)
    return chunk_fixture(buf.getvalue(), 0, 0), rules, before, after


def mounted(version):
    if version == 1343:
        return numeric_mounts(version)
    source, _, _, rules = mounts.source(version)
    # Leave 2730 as a plain recolor control. A sleeping flag can change
    # without releasing the villager's independently stored home claim.
    clear_occupied = version in (2230, 3465)
    if clear_occupied:
        rules["red_bed"] = "{Name:blue_bed,Properties:{occupied:'false'}}"
    before, after = {}, {}
    aliases = {"sign": "oak_sign", "wall_sign": "oak_wall_sign"}
    for y in range(16):
        for x, (old, new, _, (initial, target)) in enumerate(mounts.pairs(version, y)):
            before[x, y * 16, 0] = ("minecraft:" + aliases.get(old, old), initial)
            if clear_occupied and old == "red_bed":
                target = dict(target, occupied="false")
            after[x, y * 16, 0] = ("minecraft:" + aliases.get(new, new), target)
    return source, rules, before, after


def bed_sites(version, blocks):
    sections = nbt.Compound()
    for pos, (_, props) in blocks.items():
        if props.get("part") == "head":
            tickets = int(props["occupied"] == "false")
            home = nbt.Compound({"type": nbt.String("minecraft:home"),
                                 "pos": nbt.IntArray(pos), "free_tickets": nbt.Int(tickets)})
            section = nbt.Compound({"Valid": nbt.Byte(1), "Records": nbt.List([home])})
            sections[str(pos[1] // 16)] = section
    assert len(sections) == 16
    return nbt.File({"DataVersion": nbt.Int(version), "Sections": sections})


def generate(root, exe, factory, version):
    sample = f"{factory.__name__}-{version}"
    case = root / sample
    source, rules, before, after = factory(version)
    folder = case / "input"
    (folder / REGION).parent.mkdir(parents=True)
    (folder / REGION).write_bytes(source)
    sites = None
    if factory is mounted and version >= 2230:
        sites = put(folder, "poi", bed_sites(version, before), (0, 0))
    fields = ",".join(f"{old}={new}" for old, new in rules.items())
    run(exe, "-m", "change", "-w", folder, "-o", case / "edited", "--fields", f'ReplaceBlocks="{fields}"')
    assert (folder / REGION).read_bytes() == source
    if factory in (mechanisms, attachments):
        # The game can normalize legacy tick IDs or reorder updates while upgrading.
        # Check exactly what the editor wrote before passing it to the game.
        def pending(chunk):
            record, = records(chunk / REGION)
            tag = parse(record[2])
            body = tag.get("Level", tag)
            return (body["TileTicks" if version < 2800 else "block_ticks"],
                    body.get("LiquidTicks" if version < 2800 else "fluid_ticks"))

        original, water = pending(folder)
        edited, edited_water = pending(case / "edited")
        count = 48
        if factory is attachments:
            count = 16 * (2 + (version > 1343) + 2 * (version >= 2230) + (version >= 2730))
            if water is not None:
                assert len(water) == sum(props.get("waterlogged") == "true" for _, props in before.values())
        assert len(original) == count and canonical(original) == canonical(edited), sample
        assert canonical(water) == canonical(edited_water), sample
    if factory in (machines, chestwater, chestturn, furnishings, signs, hanging):
        check_machines(case, version, after)
    if factory is signs and version == 1631:
        # Keep checking the actual 1.13 names above. The game upgrades
        # both sign block IDs when reading these saves.
        aliases = {"minecraft:sign": "minecraft:oak_sign", "minecraft:wall_sign": "minecraft:oak_wall_sign"}
        before = {pos: (aliases[name], props) for pos, (name, props) in before.items()}
        after = {pos: (aliases[name], props) for pos, (name, props) in after.items()}
    if factory is buildings and version >= 2730:
        # Each dye has both dry lit and submerged unlit clusters.
        for field in ("lit", "waterlogged"):
            rule = f"candle={{Name:red_candle,Properties:{{{field}:'true'}}}}"
            check_rejected_edit(exe, case, source, rule, "waterlogged candle")
        print(f"Rejected lit submerged candles in {sample} with and without force")
    if factory is hanging:
        check_sign_conflicts(exe, case, source)
    if factory is furnishings:
        check_campfire_conflicts(exe, case, source)
        if version >= 2230:
            check_bee_sites(exe, case, version, source, before)
    if sites:
        assert sites[0].read_bytes() == sites[1]
    # RegionFile can repair malformed headers on open. Give it its own copy.
    (case / "control").mkdir()
    (case / "control" / REGION.name).write_bytes(source)
    write_states(case, before, after)
    return sample


def write_states(case, before, after):
    for label, states in (("before", before), ("after", after)):
        with (case / f"{label}.tsv").open("w", encoding="utf-8") as out:
            for pos, (name, properties) in states.items():
                print(*pos, name, *(f"{k}={v}" for k, v in properties.items()), sep="\t", file=out)


def generate_materials(root, exe, release):
    versions = [v for v in MATERIAL_VERSIONS if v <= DATA_VERSIONS[release]]
    samples = [generate(root, exe, factory, v) for factory in (materials, doors, buildings, mechanisms, attachments)
               for v in versions]
    samples.extend(generate(root, exe, rails, v) for v in RAIL_VERSIONS if v <= DATA_VERSIONS[release])
    for version in (512, 703, 704, 922, *versions):
        sample = generate(root, exe, notes, version)
        if version <= 1343:
            check_numeric_notes(root / sample, version)
        samples.append(sample)
    return samples


def generate_player(root):
    path = root / "old/playerdata/00000000-0000-0002-0000-000000000003.dat"
    path.parent.mkdir(parents=True)
    player = nbt.File({
        "DataVersion": nbt.Int(1343), "Dimension": nbt.Int(-1),
        "Pos": nbt.List[nbt.Double]([31.5, 65.0, 0.0]),
        "SpawnX": nbt.Int(160), "SpawnY": nbt.Int(64), "SpawnZ": nbt.Int(0),
        "UUIDMost": nbt.Long(2), "UUIDLeast": nbt.Long(3),
    })
    player.save(path, gzipped=True)
    return path, path.read_bytes()


def check_player(root, exe, original):
    path, raw = original
    modern = root / "upgraded/players/data" / path.name
    upgraded = nbt.load(modern)
    assert upgraded["Dimension"] == "minecraft:the_nether"
    assert upgraded["respawn"]["dimension"] == "minecraft:overworld"
    assert list(upgraded["respawn"]["pos"]) == [160, 64, 0]
    updated = modern.read_bytes()
    for layout, overworld, nether in (
        ("old", "", "DIM-1"),
        ("upgraded", "dimensions/minecraft/overworld", "dimensions/minecraft/the_nether"),
    ):
        world = root / layout
        for dim, folder, expected in (("overworld", overworld, (10, 0)), ("the_nether", nether, (1, 0))):
            create(world / folder)
            output = root / f"{layout}-{dim}.csv"
            query = 'PlayerLocation contains "@world" OR PlayerSpawn contains "@world"'
            run(exe, "-m", "select", "-w", world, "--dimension", dim, "-q", query, "-o", output)
            assert coordinates(output) == {expected}, (layout, dim, output.read_text())
    assert path.read_bytes() == raw and modern.read_bytes() == updated
    print("Player position and spawn matched in both dimensions before and after the game upgrade")


def import_records(root, exe, source, offset=(2, -3)):
    """Run a horizontal import between two newly generated inputs."""
    src, dst, out = root / "src", root / "dst", root / "out"
    files = [put(src, name, record, START) for name, record in source.items()]
    files.append(put(dst, "region", terrain(1, 1), (1, 1)))
    dx, dz = offset
    run(exe, "-m", "import", "-w", dst, "--source-world", src, "--x-offset", str(dx),
        "--z-offset", str(dz), "-o", out)
    for file, data in files:
        assert file.read_bytes() == data

    def read(layer):
        target = START[0] + dx + (START[1] + dz) * 32
        chunks = {slot: data for slot, _, data in records(out / layer / "r.0.0.mca")}
        assert chunks.keys() == ({target, 33} if layer == "region" else {target})
        record = chunks[target]
        return parse(record)

    # The output also contains the destination's original terrain chunk.
    return {layer: read(layer) for layer in source}


def move_entities(root, exe, entities, points):
    level = terrain(*START)
    level["DataVersion"] = entities["DataVersion"]
    moved = import_records(root, exe, {"region": level, "entities": entities, "poi": points})
    return moved["entities"], moved["poi"]


def generate_compasses(root, exe, release):
    """Read every result through Minecraft's item upgrade path or vault codecs."""
    def compass(version, dimension, pos):
        target = nbt.Compound(dimension=nbt.String("minecraft:" + dimension), pos=nbt.IntArray(pos))
        if version == 3819:
            target["tracked"] = nbt.Byte(0)
            parts = {"minecraft:lodestone_target": target}
        else:
            parts = {"minecraft:lodestone_tracker": nbt.Compound(target=target, tracked=nbt.Byte(0))}
        item = nbt.Compound(id=nbt.String("minecraft:compass"), count=nbt.Int(1), components=nbt.Compound(parts))
        if version != 3953:
            return item
        food = nbt.Compound(nutrition=nbt.Int(1), saturation=nbt.Float(0.5), using_converts_to=item)
        return nbt.Compound(id=nbt.String("minecraft:apple"), count=nbt.Int(1),
                            components=nbt.Compound({"minecraft:food": food}))

    current = DATA_VERSIONS[release]

    def tile(version, pos):
        x, y, z = map(nbt.Int, pos)
        local = compass(version, "overworld", pos)
        remote = compass(version, "the_end", original)
        if version == current:
            return nbt.Compound(id=nbt.String("minecraft:vault"), x=x, y=y, z=z,
                                config=nbt.Compound(key_item=local),
                                shared_data=nbt.Compound(display_item=local),
                                server_data=nbt.Compound(items_to_eject=nbt.List([local, remote]),
                                                         total_ejections_needed=nbt.Int(2)))
        local["Slot"], remote["Slot"] = nbt.Byte(0), nbt.Byte(1)
        return nbt.Compound(id=nbt.String("minecraft:chest"), x=x, y=y, z=z,
                            Items=nbt.List([local, remote]))

    def carried_nest(version, pos):
        x, y, z = pos
        nest = nbt.Compound(id=nbt.String("minecraft:bee_nest"), Slot=nbt.Byte(0))
        hive = nbt.Compound(id=nbt.String("minecraft:beehive"))
        bee = nbt.Compound(id=nbt.String("minecraft:bee"))
        if version == 3700:
            def location(dx):
                return nbt.Compound(X=nbt.Int(x + dx), Y=nbt.Int(y), Z=nbt.Int(z))

            bee.update(HivePos=location(0), FlowerPos=location(-1))
            occupant = nbt.Compound(EntityData=bee, TicksInHive=nbt.Int(20), MinOccupationTicks=nbt.Int(60))
            hive.update(FlowerPos=location(-2), Bees=nbt.List([occupant]))
            nest.update(Count=nbt.Byte(1), tag=nbt.Compound(BlockEntityTag=hive))
        else:
            bee.update(hive_pos=nbt.IntArray(pos), flower_pos=nbt.IntArray([x - 1, y, z]))
            occupant = nbt.Compound(entity_data=bee, ticks_in_hive=nbt.Int(20), min_ticks_in_hive=nbt.Int(60))
            hive["flower_pos"] = nbt.IntArray([x - 2, y, z])
            nest.update(count=nbt.Int(1), components=nbt.Compound({
                "minecraft:bees": nbt.List([occupant]), "minecraft:block_entity_data": hive}))
        return nbt.Compound(id=nbt.String("minecraft:chest"), x=nbt.Int(x), y=nbt.Int(y), z=nbt.Int(z),
                            Items=nbt.List([nest]))

    original = (61, 93, 122)
    cases = [(str(v), v, tile) for v in (3819, 3821, 3953)] + [
        ("vault", current, tile), ("legacy-nest", 3700, carried_nest), ("nest", current, carried_nest)]
    for name, delta, dest in [("copy", (0, 0), original), ("shift", (2, -3), (93, 93, 74))]:
        for folder, version, make_tile in cases:
            level = terrain(*START)
            level["DataVersion"] = nbt.Int(version)
            level["block_entities"] = nbt.List([make_tile(version, original)])
            case = root / name / folder
            moved = import_records(case, exe, {"region": level}, delta)["region"]
            actual, = moved["block_entities"]
            assert canonical(actual) == canonical(make_tile(version, dest)), (name, version, actual)
            nbt.File(actual).save(case / "tile.dat", gzipped=True)


def trader(pos):
    def offer(prefix):
        def stack(name, component, data):
            return nbt.Compound(id=nbt.String("minecraft:" + name), count=nbt.Int(1),
                                components=nbt.Compound({prefix + component: data}))

        def compass(dimension):
            target = nbt.Compound(dimension=nbt.String(prefix + dimension), pos=nbt.IntArray([61, 93, 122]))
            return stack("compass", "lodestone_tracker", nbt.Compound(target=target))

        arrow = stack("arrow", "use_remainder", compass("overworld"))
        crossbow = stack("crossbow", "charged_projectiles", nbt.List([arrow]))
        bundle = stack("bundle", "bundle_contents", nbt.List([crossbow]))
        return nbt.Compound(buy=compass("overworld"), buyB=compass("the_end"), sell=bundle)

    recipes = nbt.List([offer(prefix) for prefix in ("minecraft:", "", ":")])
    return nbt.Compound(id=nbt.String("minecraft:wandering_trader"), Pos=pos, Offers=nbt.Compound(Recipes=recipes))


def saved_memories(pos, actor, outside):
    def mob(name, memories):
        saved = nbt.Compound({key: nbt.Compound(value=value, ttl=nbt.Long(55)) for key, value in memories.items()})
        return nbt.Compound(id=nbt.String("minecraft:" + name), Pos=pos, Brain=nbt.Compound(memories=saved))

    def location(dimension):
        return nbt.Compound(dimension=nbt.String(dimension), pos=nbt.IntArray([61, 93, 122]))

    sites = nbt.List([location("minecraft:overworld"), location("minecraft:the_end")])
    return [
        mob("piglin", {"minecraft:angry_at": actor}),
        mob("allay", {"minecraft:liked_player": outside}),
        mob("copper_golem", {"visited_block_positions": sites, "minecraft:unreachable_transport_block_positions": sites}),
        mob("breeze", {"minecraft:breeze_jump_target": nbt.IntArray([61, 93, 122])}),
        mob("villager", {"home": location("minecraft:overworld"), "meeting_point": location("overworld"),
                         "minecraft:job_site": location(":overworld"), ":potential_job_site": location("the_end")}),
        mob("piglin", {"angry_at": actor}),
    ]


def generate_targets(root, exe, version):
    """Keep the two sides of a creaking link and a conduit target in separate layers."""
    creaking = nbt.IntArray([0, 1, 0, 2])
    drowned = nbt.IntArray([0, 3, 0, 4])
    player = nbt.IntArray([0, 5, 0, 6])
    actor = nbt.Compound(id=nbt.String("minecraft:creaking"), UUID=creaking,
                         Pos=nbt.List[nbt.Double]([62.5, 93., 122.5]),
                         home_pos=nbt.IntArray([61, 93, 122]), last_hurt_by_mob=drowned,
                         ticks_since_last_hurt_by_mob=nbt.Int(17), last_hurt_by_player=player)
    target = nbt.Compound(id=nbt.String("minecraft:drowned"), UUID=drowned,
                          Pos=nbt.List[nbt.Double]([62.5, 60., 122.5]), last_hurt_by_mob=creaking)
    heart = nbt.Compound(id=nbt.String("minecraft:creaking_heart"), creaking=creaking,
                         x=nbt.Int(61), y=nbt.Int(93), z=nbt.Int(122))
    conduit = nbt.Compound(id=nbt.String("minecraft:conduit"), Target=drowned,
                           x=nbt.Int(61), y=nbt.Int(60), z=nbt.Int(122))
    level = terrain(*START)
    level["DataVersion"] = nbt.Int(DATA_VERSIONS[version])
    level["block_entities"] = nbt.List([heart, conduit])
    mobs = nbt.File({"DataVersion": level["DataVersion"], "Position": nbt.IntArray(START),
                     "Entities": nbt.List([actor, target])})

    # Before 1.16, the same ID used two different pairs of long tags.
    old_target = nbt.Compound(id=target["id"], Pos=target["Pos"], UUIDMost=nbt.Long(-1), UUIDLeast=nbt.Long(2))
    old_site = nbt.Compound({k: v for k, v in conduit.items() if k != "Target"})
    old_site["target_uuid"] = nbt.Compound(M=old_target["UUIDMost"], L=old_target["UUIDLeast"])
    old = nbt.File({"DataVersion": nbt.Int(2230), "Level": nbt.Compound(
        xPos=nbt.Int(START[0]), zPos=nbt.Int(START[1]), Entities=nbt.List([old_target]),
        TileEntities=nbt.List([old_site]))})

    for name, offset in [("stationary", (0, 0)), ("shifted", (2, -3))]:
        case = root / "targets" / name
        result = import_records(case, exe, {"region": level, "entities": mobs}, offset)
        for layer, record in result.items():
            record.save(case / f"{layer}.dat", gzipped=True)
        legacy = import_records(case / "legacy", exe, {"region": old}, offset)
        legacy["region"].save(case / "legacy.dat", gzipped=True)


def generate_listeners(root, exe):
    """Link saved memories and block entities to an actor in the entity layer."""
    actor = nbt.IntArray([0, 1, 0, 2])
    outside = nbt.IntArray([0, 3, 0, 4])
    pos = nbt.List[nbt.Double]([61.5, 93.25, 122.75])

    def event(source, owner):
        return nbt.Compound({"game_event": nbt.String("minecraft:step"), "distance": nbt.Float(3),
                             "pos": pos, "source": source, "projectile_owner": owner})

    candidate = nbt.Compound({"event": event(outside, actor), "tick": nbt.Long(14)})
    listener = nbt.Compound({"event": event(actor, outside), "selector": candidate, "event_delay": nbt.Int(2)})
    stand = nbt.Compound({"id": nbt.String("minecraft:armor_stand"), "UUID": actor,
                          "Pos": pos, "current_explosion_impact_pos": pos})
    suspects = nbt.List([nbt.Compound({"uuid": value, "anger": nbt.Int(score)})
                         for value, score in [(actor, 75), (outside, 50)]])
    warden = nbt.Compound({"id": nbt.String("minecraft:warden"), "Pos": pos, "listener": listener,
                           "anger": nbt.Compound({"suspects": suspects})})
    spawn = nbt.Compound({"entity": nbt.Compound({"id": nbt.String("minecraft:breeze"), "Pos": pos})})
    config = nbt.Compound({"spawn_potentials": nbt.List([nbt.Compound({"weight": nbt.Int(1), "data": spawn})])})
    sensor = nbt.Compound({"id": nbt.String("minecraft:sculk_sensor"), "listener": listener,
                           "x": nbt.Int(60), "y": nbt.Int(93), "z": nbt.Int(122)})
    trial = nbt.Compound({"id": nbt.String("minecraft:trial_spawner"), "current_mobs": nbt.List([actor]),
                          "spawn_data": spawn, "normal_config": config,
                          "x": nbt.Int(61), "y": nbt.Int(93), "z": nbt.Int(122)})
    level = terrain(*START)
    level["DataVersion"] = nbt.Int(5023)
    level["block_entities"] = nbt.List([sensor, trial])
    mobs = nbt.File({"DataVersion": level["DataVersion"], "Position": nbt.IntArray(START),
                     "Entities": nbt.List([stand, warden, trader(pos), *saved_memories(pos, actor, outside)])})
    for name, offset in [("copy", (0, 0)), ("shift", (2, -3))]:
        case = root / name
        result = import_records(case, exe, {"region": level, "entities": mobs}, offset)
        for layer, record in result.items():
            record.save(case / f"{layer}.dat", gzipped=True)


def generate_spawners(root, exe):
    """A pre-1.9 spawner keeps each entity type outside its template."""
    def position():
        return nbt.List[nbt.Double]([55.5, 72., 121.75])

    def template():
        return nbt.Compound(Pos=position(), TileX=nbt.Int(61), TileY=nbt.Int(93), TileZ=nbt.Int(122),
                            Direction=nbt.Byte(2), Motive=nbt.String("Kebab"))

    def spawner(name):
        potentials = nbt.List([nbt.Compound(Type=nbt.String(kind), Weight=nbt.Int(weight), Properties=template())
                               for kind, weight in [("Painting", 3), ("Pig", 5)]])
        return nbt.Compound(id=nbt.String(name), EntityId=nbt.String("Painting"),
                            SpawnData=template(), SpawnPotentials=potentials)

    tile, cart = spawner("MobSpawner"), spawner("MinecartSpawner")
    tile.update(x=nbt.Int(61), y=nbt.Int(93), z=nbt.Int(122))
    cart["Pos"] = position()
    blocks = nbt.ByteArray([0] * 4096)
    blocks[(13 << 8) | (10 << 4) | 13] = 52
    section = nbt.Compound(Y=nbt.Byte(5), Blocks=blocks, Data=nbt.ByteArray([0] * 2048))
    level = nbt.Compound(xPos=nbt.Int(START[0]), zPos=nbt.Int(START[1]), LastUpdate=nbt.Long(125),
                         TerrainPopulated=nbt.Byte(1), Biomes=nbt.ByteArray([1] * 256),
                         Entities=nbt.List([cart]), TileEntities=nbt.List([tile]), Sections=nbt.List([section]))
    old = nbt.File({"DataVersion": nbt.Int(99), "Level": level})
    moved = import_records(root / "old-spawners", exe, {"region": old})["region"]
    for name, chunk in [("stationary", old), ("moved", moved)]:
        chunk.save(root / "old" / f"{name}-spawners.dat", gzipped=True)


def check_spawners(root, exe):
    before = nbt.load(root / "upgraded/stationary-spawners.dat")
    after = nbt.load(root / "upgraded/moved-spawners.dat")
    moved = import_records(root / "new-spawners", exe, {"region": before})["region"]
    for key in ("block_entities", "entities"):
        assert canonical(moved[key]) == canonical(after[key]), key
        holder, = moved[key]
        painted, pig = holder["SpawnPotentials"]
        assert (painted["weight"], pig["weight"]) == (3, 5)
        # The game converts Direction 2 to a north-facing painting one block north.
        for entity in (holder["SpawnData"]["entity"], painted["data"]["entity"]):
            assert entity["id"] == "minecraft:painting"
            assert list(entity["block_pos"]) == [93, 93, 73]
            assert list(entity["Pos"]) == [87.5, 72., 73.75]
        other = pig["data"]["entity"]
        assert other["id"] == "minecraft:pig"
        assert list(other["Pos"]) == [87.5, 72., 73.75]
        assert [other["Tile" + axis] for axis in "XYZ"] == [61, 93, 122]
    print("Spawner block and minecart templates matched before and after the game upgrade")


def generate_entities(root, exe):
    def mob(name, **fields):
        return nbt.Compound({"id": nbt.String("minecraft:" + name),
                             "Pos": nbt.List[nbt.Double]([55.5, 72., 121.75]), **fields})

    def triple(prefix):
        return {prefix + key: nbt.Int(v) for key, v in zip("XYZ", [61, 93, 122], strict=True)}

    home = nbt.Compound({"dimension": nbt.String("minecraft:overworld"),
                         "pos": nbt.IntArray([61, 93, 122])})
    memories = nbt.Compound({"minecraft:home": nbt.Compound({"value": home})})
    mobs = [
        mob("phantom", **triple("A")),
        mob("villager", Brain=nbt.Compound({"memories": memories}), **triple("Sleeping")),
        mob("painting", **triple("Tile")),
        mob("vex", **triple("Bound")),
        mob("turtle", **triple("HomePos")),
        mob("bee", HivePos=nbt.Compound(triple("")), FlowerPos=nbt.Compound(triple(""))),
        mob("end_crystal", BeamTarget=nbt.Compound(triple(""))),
        mob("wandering_trader", WanderTarget=nbt.Compound(triple(""))),
    ]
    for name in ("item_frame", "glow_item_frame", "leash_knot"):
        mobs.append(mob(name, **triple("Tile")))
    for name in ("pillager", "evoker", "illusioner", "ravager", "vindicator", "witch"):
        mobs.append(mob(name, PatrolTarget=nbt.Compound(triple(""))))

    # Matching field names on an unrelated mob are custom data. Only
    # its body and the shared sleeping position should follow the move.
    extras = {key: nbt.Compound(triple("")) for key in
              ("WanderTarget", "BeamTarget", "HivePos", "FlowerPos", "PatrolTarget")}
    for prefix in ("Tile", "A", "AP", "Bound", "HomePos", "TravelPos", "TreasurePos"):
        extras.update(triple(prefix))
    mobs.append(mob("pig", **triple("Sleeping"), **extras))
    old = nbt.File({"DataVersion": nbt.Int(3465), "Position": nbt.IntArray(START),
                    "Entities": nbt.List(mobs)})
    beds = nbt.List([
        nbt.Compound({"type": nbt.String("minecraft:home"), "pos": nbt.IntArray([x, 93, 122]),
                      "free_tickets": nbt.Int(tickets)})
        for x, tickets in [(61, 0), (60, 1)]
    ])
    section = nbt.Compound({"Valid": nbt.Byte(1), "Records": beds})
    points = nbt.File({"DataVersion": old["DataVersion"], "Sections": nbt.Compound({"5": section})})
    moved, moved_points = move_entities(root / "legacy", exe, old, points)
    for key, value in extras.items():
        assert canonical(moved["Entities"][-1][key]) == canonical(value), key
    for name, entities, poi in [("stationary", old, points), ("moved", moved, moved_points)]:
        entities.save(root / "old" / f"{name}.dat", gzipped=True)
        poi.save(root / "old" / f"{name}-poi.dat", gzipped=True)


def check_entities(root, exe):
    # Minecraft upgrades both records. The move must commute with that upgrade.
    start = nbt.load(root / "upgraded/stationary.dat")
    want = nbt.load(root / "upgraded/moved.dat")
    points = nbt.load(root / "upgraded/stationary-poi.dat")
    want_points = nbt.load(root / "upgraded/moved-poi.dat")
    moved, moved_points = move_entities(root / "modern", exe, start, points)
    fields = ["anchor_pos", "sleeping_pos", "block_pos", "bound_pos", "home_pos", "hive_pos",
              "beam_target", "wander_target"] + ["block_pos"] * 3 + ["patrol_target"] * 6 + ["sleeping_pos"]
    for key, old, new, actual in zip(fields, start["Entities"], want["Entities"], moved["Entities"], strict=True):
        assert list(old[key]) == [61, 93, 122], key
        assert list(new[key]) == [93, 93, 74], key
        assert canonical(actual) == canonical(new), (key, actual, new)
    assert canonical(moved) == canonical(want)
    assert canonical(moved_points) == canonical(want_points)
    assert list(moved["Entities"][5]["flower_pos"]) == [93, 93, 74]
    before, after = start["Entities"][-1], moved["Entities"][-1]
    assert list(after["Pos"]) == [87.5, 72., 73.75]
    for key in before.keys() - {"Pos", "sleeping_pos"}:
        assert canonical(before[key]) == canonical(after[key]), key
    villager = moved["Entities"][1]
    home = villager["Brain"]["memories"]["minecraft:home"]["value"]
    assert home["dimension"] == "minecraft:overworld"
    claimed, free = moved_points["Sections"]["5"]["Records"]
    assert (claimed["free_tickets"], free["free_tickets"]) == (0, 1)
    assert list(home["pos"]) == list(villager["sleeping_pos"]) == list(claimed["pos"])
    print(f"{len(fields)} entities, custom tags, a villager's home and both bed claims matched across the upgrade")


def generate_biome_upgrades(root, exe, release, folder):
    """Apply the same ID to a modern palette and each numeric era that registered it."""
    from validate_biomes import NUMERIC, add_chunk, checked, grid

    cases = {}
    for tag, version, length, digest in NUMERIC:
        for biome in json.loads(checked(folder / f"{tag}-biomes.json", digest)):
            cases.setdefault(biome["id"], []).append((version, length))
    assert len(cases) == 81 and sum(map(len, cases.values())) == 524
    current = DATA_VERSIONS[release]
    lines = []
    for number, versions in sorted(cases.items()):
        initial = 2 if number == 1 else 1
        data = bytearray(8192)
        section = grids.section(16 if current >= 5116 else 4, ["desert" if initial == 2 else "plains"])
        modern = nbt.File(dict(DataVersion=nbt.Int(current), xPos=nbt.Int(0), zPos=nbt.Int(0),
                               yPos=nbt.Int(-4), sections=nbt.List([section])))
        modern["status" if current >= 5116 else "Status"] = nbt.String("minecraft:full")
        add_chunk(data, 0, modern)
        for i, (version, length) in enumerate(versions, 1):
            level = nbt.Compound(xPos=nbt.Int(i), zPos=nbt.Int(0), Biomes=grid(version, length, initial),
                                 Sections=nbt.List[nbt.Compound](), TerrainPopulated=nbt.Byte(1),
                                 LightPopulated=nbt.Byte(1))
            if version >= 1631:
                level["Status"] = nbt.String("fullchunk" if version == 1631 else "full")
            add_chunk(data, i, nbt.File(dict(DataVersion=nbt.Int(version), Level=level)))
        src, dst = root / f"original-{number}", root / str(number)
        (src / REGION).parent.mkdir(parents=True)
        (src / REGION).write_bytes(data)
        run(exe, "-m", "change", "-w", src, "-o", dst, "--fields", f"Biome={number}")
        assert (src / REGION).read_bytes() == data
        for before, after in zip(records(src / REGION), records(dst / REGION), strict=True):
            slot = before[0]
            assert before[:2] == after[:2] and before != after
            if slot:
                version, length = versions[slot - 1]
                expected = parse(before[2])
                expected["Level"]["Biomes"] = grid(version, length, number)
                assert canonical(parse(after[2])) == canonical(expected), (number, version)
        lines.append("\t".join([str(number), *(str(v) for v, _ in versions)]))
    (root / "upgrades.tsv").write_text("\n".join(lines), encoding="ascii")
    return cases


def check_upgraded_biomes(root, exe, cases):
    """The game resaved the original modern chunk as a nonmatching control at x=0."""
    selected = 0
    for number, versions in cases.items():
        world = root / f"upgraded-{number}"
        source = (world / REGION).read_bytes()
        csv = root / f"{number}.csv"
        run(exe, "-m", "select", "-w", world, "-o", csv, "-q", f"Biome contains {number}")
        expected = [f"0;0;{i};0" for i in range(1, len(versions) + 1)]
        assert sorted(csv.read_text().splitlines()) == expected, (number, csv.read_text())
        assert (world / REGION).read_bytes() == source
        selected += len(expected)
    print(f"Selected all {selected} upgraded chunks and excluded {len(cases)} controls")


def generate_biome_names(root, exe, release, client):
    """Test all default biomes in the pinned client with one real edit each."""
    version = DATA_VERSIONS[release]
    with zipfile.ZipFile(client) as archive:
        prefix = "data/minecraft/worldgen/biome/"
        names = sorted(p[len(prefix):-5] for p in archive.namelist() if p.startswith(prefix) and p.endswith(".json"))
    assert names and "swamp" in names
    original = {}
    for initial in ("jungle", "desert"):
        src = grids.sample(root, version, 16 if version >= 5116 else 4, [initial], initial)
        original[src] = (src / REGION).read_bytes()
    for i, name in enumerate(names):
        src = root / ("desert" if name == "jungle" else "jungle")
        dst = root / str(i)
        run(exe, "-m", "change", "-w", src, "-o", dst, "--fields", f"Biome={name}")
        (_, _, raw), = records(dst / REGION)
        assert parse(raw)["sections"][0]["biomes"]["palette"] == ["minecraft:" + name], name
    for bad in ["swmap", "swamp_hills", "minecraft:mountains", "extreme_hills", "ice_caves"]:
        if bad in names:
            continue
        dst = root / "blocked"
        result = subprocess.run([exe, "-m", "change", "-w", root / "jungle", "-o", dst,
                                 "--force", "--fields", f"Biome={bad}"], capture_output=True, timeout=90)
        assert result.returncode and not dst.exists() and b"biome" in result.stderr.lower(), bad
    assert all((src / REGION).read_bytes() == data for src, data in original.items())
    (root / "names.txt").write_text("".join(f"minecraft:{name}\n" for name in names), encoding="ascii")


def generate_blending(root, exe, release):
    """The saved build range can be wider or narrower than the stored sections."""
    version = DATA_VERSIONS[release]
    ranges = []
    for name, bottom, end in [("normal", -4, 20), ("light", -4, 20), ("short", 0, 16),
                              ("tall", -8, 32), ("raised", 4, 20), ("sparse", -8, 32),
                              ("no-rows", -8, 32)]:
        sections = nbt.List[nbt.Compound]()
        for y in ([0] if name == "sparse" else range(bottom, end)):
            section = grids.section(16 if version >= 5116 else 4, ["plains"])
            section["Y"] = nbt.Byte(y)
            sections.append(section)
        if name == "light":
            for y in (bottom - 1, end):
                sections.append(nbt.Compound(Y=nbt.Byte(y), SkyLight=nbt.ByteArray([15] * 2048)))
        data = nbt.File(dict(DataVersion=nbt.Int(version), xPos=nbt.Int(0), zPos=nbt.Int(0),
                             yPos=nbt.Int(bottom), sections=sections, isLightOn=nbt.Byte(1),
                             Heightmaps=nbt.Compound(WORLD_SURFACE=nbt.LongArray([0] * 37))))
        data["status" if version >= 5116 else "Status"] = nbt.String("minecraft:full")
        if name != "no-rows":
            data["PostProcessing"] = nbt.List([nbt.List() for _ in range(end - bottom)])
        src = root / (name + "-input")
        dst = root / name
        file, original = put(src, "region", data, (0, 0))
        run(exe, "-m", "change", "-w", src, "-o", dst, "--fields", "ForceBlend=1")
        assert file.read_bytes() == original
        (_, _, raw), = records(dst / REGION)
        after = parse(raw)
        del data["isLightOn"], data["Heightmaps"]
        bounds = after.pop("blending_data")
        assert canonical(data) == canonical(after), name
        print(name, "blending bounds", int(bounds["min_section"]), int(bounds["max_section"]))
        ranges.append(f"{name} {bottom} {end}\n")
    (root / "ranges.txt").write_text("".join(ranges), encoding="ascii")


def generate_statuses(root, exe, release):
    """Give the game every output the editor accepts, including the empty stage."""
    version = DATA_VERSIONS[release]
    src = grids.sample(root, version, 16 if version >= 5116 else 4, ["jungle"], "input")
    original = (src / REGION).read_bytes()
    stages = (
        "full empty noise_biomes biomes structure_starts structure_references terrain features "
        "initialize_light light spawn noise surface carvers liquid_carvers heightmaps base carved "
        "decorated finalized fullchunk lighted liquid_carved mobs_spawned postprocessed"
    ).split()
    accepted = []
    for stage in stages + ["ful", "FULL", "minecrft:full"]:
        dst = root / f"status-{len(accepted)}"
        result = subprocess.run([exe, "-m", "change", "-w", src, "-o", dst, "--fields", f"Status={stage}"],
                                capture_output=True, timeout=90)
        if result.returncode:
            assert not dst.exists() and b"status" in result.stderr.lower(), (stage, result.stderr)
        else:
            (_, _, raw), = records(dst / REGION)
            expected = "minecraft:" + stage
            assert parse(raw)["status" if version >= 5116 else "Status"] == expected
            accepted.append(expected)
        assert (src / REGION).read_bytes() == original
    (root / "accepted.txt").write_text("".join(name + "\n" for name in accepted), encoding="ascii")


def generate_grids(root, exe, release):
    version = DATA_VERSIONS[release]
    side = 4 if version == 5023 else 16
    for size in (2, 3, 5):
        folder = root / f"grid-{size}"
        src = grids.sample(folder, version, side, grids.BIOMES[:size], "input")
        original = (src / REGION).read_bytes()
        selected = folder / "selected.csv"
        run(exe, "-m", "select", "-w", src, "-q", "Status=full AND Border=8", "-o", selected)
        assert selected.read_text().splitlines() == ["0;0;0;0"]
        # The client falls back to plains if a mixed-case resource ID reaches disk.
        name = {2: "swamp", 3: "SwAmP", 5: "MINECRAFT:Swamp"}[size]
        run(exe, "-m", "change", "-w", src, "-o", folder / "edited", "--fields", f"Biome={name}")
        run(exe, "-m", "change", "-w", src, "-o", folder / "cleared", "--fields", "DeleteSections=0")
        assert (src / REGION).read_bytes() == original

    if version >= 5116:
        generate_retrogen(root / "retrogen", exe, version)
        generate_grid_imports(root / "retrogen", exe, version)
        generate_pending_air(root / "retrogen", exe, version)


def generate_grid_imports(root, exe, version):
    # Both source and destination use the same DataVersion. Only one
    # chunk has completed the transition from noise_biomes to biomes.
    coarse = grids.sample(root, version, 4, grids.BIOMES, "coarse", pending=True)
    fine = grids.sample(root, version, 16, grids.BIOMES, "fine")
    expanded, reduced, rejected = (root / name for name in ("expanded", "reduced", "rejected"))

    def paste(src, dst, output, invalid=False):
        originals = {folder: (folder / REGION).read_bytes() for folder in (src, dst)}
        cmd = [exe, "-m", "import", "-w", dst, "--source-world", src, "--overwrite",
               "--sections", "0", "-o", output]
        if invalid:
            result = subprocess.run(cmd, capture_output=True, timeout=90)
            assert result.returncode and b"biome detail would be lost" in result.stderr, result
            assert not output.exists()
        else:
            run(*cmd)
        for folder, contents in originals.items():
            assert (folder / REGION).read_bytes() == contents

    paste(coarse, fine, expanded)
    paste(expanded, coarse, reduced)
    paste(fine, coarse, rejected, invalid=True)

    source_bytes = (coarse / REGION).read_bytes()
    completed = root / "completed"
    run(exe, "-m", "change", "-w", coarse, "-o", completed, "--fields", "Status=minecraft:full")
    run(exe, "-m", "change", "-w", completed, "-o", root / "rewound",
        "--fields", "Status=minecraft:noise_biomes")
    run(exe, "-m", "change", "-w", coarse, "-o", root / "unchanged",
        "--fields", "PreventRetrogen=true")
    assert (coarse / REGION).read_bytes() == (root / "unchanged" / REGION).read_bytes() == source_bytes

    source_bytes = (fine / REGION).read_bytes()
    output = root / "lossy-status"
    result = subprocess.run([exe, "-m", "change", "-w", fine, "-o", output,
                             "--fields", "Status=minecraft:noise_biomes"], capture_output=True, timeout=90)
    assert result.returncode and b"biome detail would be lost" in result.stderr, result
    assert not output.exists() and (fine / REGION).read_bytes() == source_bytes


def check_grid_imports(root):
    for name, side in [("expanded", 16), ("reduced", 4), ("completed", 16), ("rewound", 4)]:
        status, field = ("full", "biomes") if side == 16 else ("noise_biomes", "noise_biomes")
        for suffix in ("", "-resaved"):
            record, = records(root / (name + suffix) / REGION)
            chunk = parse(record[2])
            assert chunk["status"] == "minecraft:" + status
            if name == "reduced":
                assert chunk["retrogen"]["statuses_to_rerun"] == ["minecraft:biomes"]
            else:
                assert "retrogen" not in chunk
            section, = (s for s in chunk["sections"] if s["Y"] == 0)
            grid = section[field]
            assert sorted(grid["palette"]) == sorted("minecraft:" + b for b in grids.BIOMES)
            assert len(grid["data"]) == (side ** 3 + 20) // 21
            block = side // 4
            for i in range(side ** 3):
                x, z, y = i % side, i // side % side, i // side ** 2
                expected = grids.BIOMES[(x // block + 3 * (z // block) + y // block) % 5]
                index = int(grid["data"][i // 21]) >> (3 * (i % 21)) & 7
                assert grid["palette"][index] == "minecraft:" + expected, (name, suffix, x, y, z)
    print("Verified 4,096 expanded and 64 reduced cells for imports and status edits before and after saving")


def generate_pending_air(root, exe, version):
    rows = nbt.List([nbt.Compound(Y=nbt.Byte(y), noise_biomes=grids.section(4, ["desert"])["biomes"])
                     for y in (-4, -2)])
    rows.append(nbt.Compound(Y=nbt.Byte(-1), SkyLight=nbt.ByteArray([0] * 2048)))
    job = nbt.Compound(target_status=nbt.String("minecraft:full"),
                       statuses_to_rerun=nbt.List([nbt.String("minecraft:biomes")]))
    tag = nbt.File(dict(DataVersion=nbt.Int(version), xPos=nbt.Int(0), zPos=nbt.Int(0), yPos=nbt.Int(-4),
                        status=nbt.String("minecraft:noise_biomes"), retrogen=job, sections=rows))
    src, out = root / "sparse", root / "filled"
    file, before = put(src, "region", tag, (0, 0))
    run(exe, "-m", "change", "-w", src, "-o", out, "--fields", 'ReplaceBlocks="air=glass"')
    assert file.read_bytes() == before
    record, = records(out / REGION)
    marker, = (s for s in parse(record[2])["sections"] if s["Y"] == -1)
    assert canonical(marker) == canonical(nbt.Compound(Y=nbt.Byte(-1)))


def check_pending_air(root):
    for name in ("filled", "filled-resaved"):
        record, = records(root / name / REGION)
        tag = parse(record[2])
        assert tag["status"] == "minecraft:noise_biomes"
        assert tag["retrogen"]["statuses_to_rerun"] == ["minecraft:biomes"]
        rows = {s["Y"]: s for s in tag["sections"]}
        for y in (-4, -3, -2):
            expected = "minecraft:plains" if y == -3 else "minecraft:desert"
            assert rows[y]["noise_biomes"]["palette"] == [expected], (name, y)
    print("Minecraft preserved both desert grids and the plains grid in the filled gap")


def generate_retrogen(root, exe, version):
    row = grids.section(16, ["plains"])
    row["noise_biomes"] = grids.section(4, ["desert"])["biomes"]
    job = nbt.Compound(target_status=nbt.String("minecraft:full"),
                       statuses_to_rerun=nbt.List([nbt.String("minecraft:biomes"),
                                                  nbt.String("minecraft:terrain")]),
                       has_below_zero_retrogen=nbt.Byte(1),
                       missing_bedrock=nbt.LongArray([42]))
    tag = nbt.File(dict(DataVersion=nbt.Int(version), xPos=nbt.Int(0), zPos=nbt.Int(0), yPos=nbt.Int(-4),
                        status=nbt.String("minecraft:noise_biomes"), retrogen=job, sections=nbt.List([row])))
    src, out = root / "input", root / "edited"
    file, original = put(src, "region", tag, (0, 0))
    run(exe, "-m", "change", "-w", src, "-o", out, "--fields", "PreventRetrogen=true,Biome=swamp")
    assert file.read_bytes() == original
    before, = records(file)
    after, = records(out / REGION)
    expected = parse(before[2])
    expected["retrogen"] = nbt.Compound(target_status=nbt.String("minecraft:full"),
                                         statuses_to_rerun=nbt.List([nbt.String("minecraft:biomes")]))
    expected["sections"][0]["noise_biomes"] = grids.section(4, ["swamp"])["biomes"]
    assert before[:2] == after[:2] and canonical(parse(after[2])) == canonical(expected)


def check_retrogen(root):
    # Compare the records Minecraft decoded and serialized with its own codecs.
    for name, biome in [("input", "desert"), ("edited", "swamp")]:
        src, = records(root / name / REGION)
        resaved, = records(root / (name + "-resaved") / REGION)
        expected, actual = parse(src[2]), parse(resaved[2])
        assert actual["status"] == expected["status"] == "minecraft:noise_biomes"
        assert canonical(actual["retrogen"]) == canonical(expected["retrogen"])
        row, = (s for s in actual["sections"] if s["Y"] == 0)
        assert row["noise_biomes"]["palette"] == ["minecraft:" + biome]
        assert row["biomes"]["palette"] == ["minecraft:plains"]
    print("Minecraft kept the pending biome conversion after below-zero generation was removed")


def check_pending_grid(root, exe):
    # This region was upgraded and written by the game, including its temporary
    # plains sections and the original desert grid used by the next stage.
    src, out = root / "pending", root / "changed"
    shutil.copytree(root / "air-5023/resaved", src / "region")
    original = (src / REGION).read_bytes()
    status = "Status=noise_biomes"
    for name, expression in [("desert", "Biome contains desert"),
                             ("mixed", "Biome contains desert AND Palette contains glass"),
                             ("full", 'Biome contains desert AND Custom = "return true"')]:
        csv = root / f"{name}.csv"
        run(exe, "-m", "select", "-w", src, "-q", f"{status} AND {expression}", "-o", csv)
        assert csv.read_text().splitlines() == ["0;0;0;0"], expression
    run(exe, "-m", "change", "-w", src, "-o", out, "--fields", "Biome=swamp")
    before, = records(src / REGION)
    after, = records(out / REGION)
    assert before[:2] == after[:2]
    expected = parse(before[2])
    assert expected["status"] == "minecraft:noise_biomes"
    assert expected["retrogen"]["statuses_to_rerun"] == ["minecraft:biomes"]
    changed = 0
    for row in expected["sections"]:
        if "noise_biomes" in row:
            row["noise_biomes"] = nbt.Compound(palette=nbt.List([nbt.String("minecraft:swamp")]))
            changed += 1
    assert changed and canonical(parse(after[2])) == canonical(expected)
    assert (src / REGION).read_bytes() == original
    print(f"Verified {changed} pending biome grids and generation metadata in a game-written chunk")


def check_heights(root, exe):
    src, dst = root / "input", root / "edited"
    original = (src / REGION).read_bytes()
    expected = (root / "expected.tsv").read_text(encoding="utf-8").splitlines()
    run(exe, "-m", "change", "-w", src, "-o", dst, "--fields", "FixHeightmaps=true")
    assert (src / REGION).read_bytes() == original
    names = ["WORLD_SURFACE", "OCEAN_FLOOR", "MOTION_BLOCKING", "MOTION_BLOCKING_NO_LEAVES"]
    checked = 0
    for before, after in zip(records(src / REGION), records(dst / REGION), strict=True):
        assert before[:2] == after[:2] and after[0] * 256 == checked
        chunk = parse(after[2])
        maps = chunk.pop("Heightmaps")
        assert canonical(chunk) == canonical(parse(before[2]))
        assert set(maps) == set(names) and all(len(maps[k]) == 37 for k in names)
        for i, line in enumerate(expected[checked:checked + 256]):
            mask, state = line.split("\t")
            for bit, name in enumerate(names):
                # One block at Y=15 above a dimension floor of -64.
                height = int(maps[name][i // 7]) >> (9 * (i % 7)) & 511
                target = 80 if int(mask) & (1 << bit) else 0
                assert height == target, (state, name, height, target)
            checked += 1
    assert checked == len(expected) and checked > 10000
    print(f"All four heightmaps matched Minecraft on {checked:,} block states")


def run_client(root, command):
    """Allow time for client startup and upgrades when the machine is busy."""
    try:
        result = subprocess.run(command, cwd=root, timeout=900, stdout=subprocess.PIPE,
                                stderr=subprocess.STDOUT, text=True, encoding="utf-8", errors="replace")
    except subprocess.TimeoutExpired as exc:
        if exc.stdout:
            print(exc.stdout.decode("utf-8", errors="replace"))
        raise RuntimeError(f"Minecraft verification timed out after {exc.timeout} seconds") from exc
    print(result.stdout)
    result.check_returncode()
    assert all(text not in result.stdout for text in ("/WARN]", "/ERROR]", "Serialization errors"))
    return result.stdout


def verify_saved_biomes(path, slots):
    """Check the palettes that Minecraft itself wrote after the upgrade."""
    seen = set()
    for slot, _, raw in records(path):
        tag = parse(raw)
        # From 26.4, old chunks await conversion. The full-resolution
        # biomes field may still be the temporary plains palette.
        pending = int(tag["DataVersion"]) >= 5116
        field = "noise_biomes" if pending else "biomes"
        if pending:
            assert tag["status"] == "minecraft:noise_biomes", (slot, tag["status"])
            job = tag["retrogen"]
            assert job["target_status"] == "minecraft:full"
            assert "minecraft:biomes" in job["statuses_to_rerun"]
        rows = [s for s in tag["sections"] if -4 <= s["Y"] < 20]
        assert len(rows) == 24 and {int(s["Y"]) for s in rows} == set(range(-4, 20))
        expected = "minecraft:stony_peaks" if slot % 2 else "minecraft:warm_ocean"
        for row in rows:
            grid = row[field]
            assert grid["palette"] == [expected] and "data" not in grid, (slot, row["Y"], grid["palette"])
        seen.add(slot)
    assert seen == set(slots)
    print(f"Verified all {len(seen) * 24} edited biome palettes after Minecraft's second save")


def fastanvil(root, exe, fixture, command):
    """Upgrade only copies. The game opens its region files for writing."""
    import validate_anvil

    payload = fixture.read_bytes()
    if hashlib.sha256(payload).hexdigest() != validate_anvil.SHA256:
        raise ValueError("Expected the pinned FastAnvil 1.19.4 test region")
    source = root / "input" / REGION
    source.parent.mkdir(parents=True)
    source.write_bytes(payload)
    slots = [slot for slot, _, raw in records(source)
             if parse(raw)["Status"] in ("full", "minecraft:full")]
    assert len(slots) == len(set(slots)) == 225
    (root / "full.txt").write_text("".join(f"{i}\n" for i in slots), encoding="ascii")
    change = [exe, "-m", "change", "-w", root / "input"]
    run(*change, "--fields", "FixHeightmaps=1", "-o", root / "repair")
    run(*change, "-q", "Status = full", "--fields", "ReplaceBlocks=stone=gold_block", "-o", root / "gold")
    edited = root / "gold" / REGION
    validate_anvil.verify(source, root / "repair" / REGION, edited)
    before = edited.read_bytes()

    # Use disjoint selections so both numeric identifiers survive the second edit.
    current = root / "gold"
    for parity, number, target in [(0, 47, "ocean"), (1, 182, "edited")]:
        scope = root / f"{number}.csv"
        chosen = [i for i in slots if i % 2 == parity]
        assert chosen
        scope.write_text("".join(f"0;0;{i % 32};{i // 32}\n" for i in chosen), encoding="ascii")
        run(exe, "-m", "change", "-w", current, "-s", scope,
            "--fields", f"Biome={number}", "-o", root / target)
        current = root / target
    saved = (current / REGION).read_bytes()
    log = run_client(root, [*command, "--fastanvil"])
    verify_saved_biomes(root / "resaved" / REGION.name, slots)
    assert (current / REGION).read_bytes() == saved
    assert "FastAnvil verified 225 chunks, 1546603 replacements" in log
    assert source.read_bytes() == fixture.read_bytes() == payload
    assert edited.read_bytes() == before


def rust_anvil(root, exe, assets, command):
    """Compare actual building materials on the complete, modern rust-anvil region."""
    from validate_rust_anvil import SAMPLES, stage_sample

    sample = next(row for row in SAMPLES if row[:2] == (8, -9))
    source = root / "input"
    relative, _ = stage_sample(assets, source, *sample)
    original = (source / relative).read_bytes()
    slots = [i for i, _, raw in records(source / relative) if parse(raw)["Status"] == "minecraft:full"]
    assert slots == list(range(1024))
    (root / "full.txt").write_text("".join(f"{i}\n" for i in slots), encoding="ascii")
    fields = ('ReplaceBlocks="smooth_stone_slab=quartz_slab,prismarine_brick_slab=quartz_slab,'
              'oak_fence=spruce_fence,oak_leaves=dark_oak_leaves,acacia_leaves=dark_oak_leaves,'
              'wheat=carrots,melon_stem=pumpkin_stem,pumpkin_stem=melon_stem,'
              'chipped_anvil=anvil,damaged_anvil=anvil"')
    run(exe, "-m", "change", "-w", source, "--fields", fields, "-o", root / "edited")
    edited = root / "edited" / relative
    before = edited.read_bytes()
    log = run_client(root, [*command, "--rust-anvil"])
    assert "rust-anvil verified 1024 chunks, 69609 replacements" in log
    assert (source / relative).read_bytes() == original == (assets / relative.name).read_bytes()
    assert edited.read_bytes() == before


def verify(args):
    cp = classpath(args.minecraft, args.version)
    java = shutil.which(args.java)
    if java is None:
        raise FileNotFoundError("Set --java to the Java executable in a JDK 25 installation")
    check = Path(__file__).with_name("VanillaCheck.java").resolve()
    command = [str(Path(java).resolve()), "-Xmx2g", "-Djava.awt.headless=true", "-cp", cp, check]
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        client = args.minecraft / "versions" / args.version / (args.version + ".jar")
        if args.placements:
            from validate_placements import generate_placements
            run_client(root, [*command, "--placements"])
            exe = args.exe.resolve()
            version = DATA_VERSIONS[args.version]
            check_partial_states(root / "heights", exe, version)
            batches, count = generate_placements(root, exe, version, write_states)
            log = run_client(root, [*command, "--verify-placements", str(batches)])
            assert f"Minecraft reopened {count} placement edits" in log
            return
        if args.compasses:
            generate_compasses(root, args.exe.resolve(), args.version)
            return run_client(root, [*command, "--compasses"])
        if args.entity_links:
            generate_targets(root, args.exe.resolve(), args.version)
            generate_listeners(root, args.exe.resolve())
            return run_client(root, [*command, "--entity-links"])
        if args.biome_upgrades:
            cases = generate_biome_upgrades(root, args.exe.resolve(), args.version, args.biome_upgrades)
            run_client(root, [*command, "--biome-upgrades"])
            return check_upgraded_biomes(root, args.exe.resolve(), cases)
        if args.biome_names:
            generate_biome_names(root, args.exe.resolve(), args.version, client)
            return run_client(root, [*command, "--biome-names"])
        if args.blending:
            generate_blending(root, args.exe.resolve(), args.version)
            return run_client(root, [*command, "--blending"])
        if args.chunk_status:
            generate_statuses(root, args.exe.resolve(), args.version)
            return run_client(root, [*command, "--chunk-status"])
        if args.biome_grids:
            generate_grids(root, args.exe.resolve(), args.version)
            return run_client(root, [*command, "--biome-grids"])
        if args.fastanvil:
            return fastanvil(root, args.exe.resolve(), args.fastanvil, command)
        if args.rust_anvil:
            return rust_anvil(root, args.exe.resolve(), args.rust_anvil, command)
        if args.materials:
            samples = generate_materials(root, args.exe.resolve(), args.version)
            log = run_client(root, [*command, "--materials", *samples])
            assert all(f"Verified {sample} " in log for sample in samples)
            return
        samples = []
        if args.signs or not (args.command_modes or args.diodes or args.storage):
            for version in (1631, *STORAGE_VERSIONS):
                if version <= DATA_VERSIONS[args.version]:
                    samples.append(generate(root, args.exe.resolve(), signs, version))
                    if version >= 3465:
                        samples.append(generate(root, args.exe.resolve(), hanging, version))
        if args.signs:
            log = run_client(root, [*command, "--signs", *samples])
            assert all(f"Verified {sample} " in log for sample in samples)
            return
        if not args.command_modes and not args.diodes:
            samples.extend(generate(root, args.exe.resolve(), factory, v)
                           for factory in (storage, furnishings)
                           for v in STORAGE_VERSIONS if v <= DATA_VERSIONS[args.version])
            for factory in (machines, chestwater, chestturn):
                samples.extend(generate(root, args.exe.resolve(), factory, v)
                               for v in (1519, 1631, *STORAGE_VERSIONS) if v <= DATA_VERSIONS[args.version])
        if args.storage:
            log = run_client(root, [*command, "--storage", *samples])
            assert all(f"Verified {sample} " in log for sample in samples)
            return
        if not args.command_modes:
            diodes = [generate(root, args.exe.resolve(), circuits.diodes, v)
                      for v in circuits.VERSIONS if v <= DATA_VERSIONS[args.version]]
            for sample in diodes:
                circuits.check_records(root / sample)
            if args.diodes:
                log = run_client(root, [*command, "--diodes", *diodes])
                assert log.count("Verified diodes-") == len(diodes)
                return
            samples += diodes
        commands = [generate(root, args.exe.resolve(), modes.commands, v)
                    for v in modes.VERSIONS if v <= DATA_VERSIONS[args.version]]
        for sample in commands:
            modes.check_records(root / sample)
        if args.command_modes:
            log = run_client(root, [*command, "--command-modes", *commands])
            assert log.count("Verified commands-") == len(commands)
            return
        samples += commands
        generate_biome_names(root / "biome-names", args.exe.resolve(), args.version, client)
        generate_blending(root / "blending", args.exe.resolve(), args.version)
        generate_statuses(root / "statuses", args.exe.resolve(), args.version)
        player = generate_player(root)
        generate_entities(root, args.exe.resolve())
        generate_spawners(root, args.exe.resolve())
        generate_listeners(root, args.exe.resolve())
        generate_compasses(root, args.exe.resolve(), args.version)
        generate_targets(root, args.exe.resolve(), args.version)
        generate_grids(root, args.exe.resolve(), args.version)
        samples += [generate(root, args.exe.resolve(), shulkers, v) for v in (1343, 2230, 2730, 3465)]
        samples += [generate(root, args.exe.resolve(), chests, v) for v in (1343, 1519, 1631, 2230, 2730, 3465, 4189)]
        samples += [generate(root, args.exe.resolve(), devices, v) for v in DEVICE_VERSIONS]
        samples += [generate(root, args.exe.resolve(), mounted, v) for v in (1343, 1631, 2230, 2730, 3465)]
        samples += generate_materials(root, args.exe.resolve(), args.version)
        for version in validate_air.VERSIONS:
            validate_air.generate(root, args.exe.resolve(), version)
            samples.append(f"air-{version}")
        log = run_client(root, [*command, *samples])
        assert log.count("Verified ") == len(samples)
        check_heights(root / "heights", args.exe.resolve())
        check_partial_states(root / "heights", args.exe.resolve(), DATA_VERSIONS[args.version])
        validate_colors.check(root / "heights", args.exe.resolve(), client, args.version)
        validate_colors.check_defaults(root / "heights", args.exe.resolve(), DATA_VERSIONS[args.version])
        validate_colors.check_mixed(root / "mixed", args.exe.resolve())
        check_player(root, args.exe.resolve(), player)
        check_entities(root, args.exe.resolve())
        check_spawners(root, args.exe.resolve())
        if args.version != "26.3":
            check_pending_grid(root, args.exe.resolve())
            check_retrogen(root / "retrogen")
            check_grid_imports(root / "retrogen")
            check_pending_air(root / "retrogen")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("minecraft", type=Path, help="Game folder containing versions and libraries")
    fixture = parser.add_mutually_exclusive_group()
    fixture.add_argument("--placements", action="store_true", help="Edit and reopen placement properties using the installed block registry")
    fixture.add_argument("--materials", action="store_true", help="Load and resave block state replacements")
    fixture.add_argument("--signs", action="store_true", help="Load and resave partial sign edits and water ticks")
    fixture.add_argument("--storage", action="store_true", help="Load and resave storage swaps and partial block entity edits")
    fixture.add_argument("--command-modes", action="store_true", help="Load and resave command block mode changes")
    fixture.add_argument("--diodes", action="store_true", help="Load and resave comparator and repeater edits")
    fixture.add_argument("--compasses", action="store_true", help="Verify compass targets, vault rewards and carried bee nests")
    fixture.add_argument("--entity-links", action="store_true", help="Load and resave copied mob targets in Minecraft")
    fixture.add_argument("--biome-upgrades", type=Path, help="Compare pinned numeric registries with game upgrades")
    fixture.add_argument("--biome-names", action="store_true", help="Load each vanilla biome after an edit")
    fixture.add_argument("--blending", action="store_true", help="Check ForceBlend in standard and custom dimensions")
    fixture.add_argument("--chunk-status", action="store_true", help="Check status edits against the game's registry")
    fixture.add_argument("--biome-grids", action="store_true", help="Check biome grids and section clearing on generated chunks")
    fixture.add_argument("--fastanvil", type=Path, help="Run the pinned 1.19.4 region check instead of generated cases")
    fixture.add_argument("--rust-anvil", type=Path, help="Use the pinned rust-anvil assets to check slabs, fences, leaves and anvils")
    parser.add_argument("--version", choices=CLIENT_SHA256, default="26.3")
    parser.add_argument("--java", default="java", help="Path to java from a JDK 25 installation")
    verify(parser.parse_args())
