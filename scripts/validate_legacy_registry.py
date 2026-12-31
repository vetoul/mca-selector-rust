"""Check every registered numeric block state on disposable 1.12 regions.

Use the pinned PrismarineJS data/pc/common/legacy.json in the test guide.
Only the optional client cross-check needs a local Minecraft jar and JDK.
"""
import argparse
import hashlib
import io
import json
import os
from itertools import permutations
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

import nbtlib as nbt

from validate_anvil import REGION, parse, records
from validate_legacy_states import LEGACY_NAMES, checked, make_region, registry_name
from validate_materials import DOORS, STAIRS
from validate_scripts import canonical, rows, run
from validate_versions import fixture


COLORS = ("white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray",
          "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black")


def registry(path):
    data = checked(path, "ec4c09040d3554643962e57b851ba6dc19d9aca2")
    external = json.loads(data)["blocks"]
    by_state = {}
    for key in external:
        block, meta = map(int, key.split(":"))
        if not (0 <= block < 256 and 0 <= meta < 16):
            continue
        state = block * 16 + meta
        name = registry_name(external, state)
        assert name and state not in by_state
        by_state[state] = name
    assert len(by_state) == 1682
    return by_state


def check_filters(root, cmd, names, states, registry):
    # Exercise short membership queries separately from the full-palette
    # paths below. Keep adjacent metadata variants together in registry order.
    # Unnamed metadata in the historical-name test remains a negative control.
    present = list(dict.fromkeys(registry[state] for state in states if registry[state] is not None))
    for start in range(0, len(present), 4):
        group = present[start:start + 4]
        expected = {i for i, state in enumerate(states) if registry[state] in group}
        out = root / f"short-{start}.csv"
        query = 'Palette intersects "' + ",".join(group) + '"'
        run(*cmd, "-m", "select", "-q", query, "-o", out)
        actual = rows(out)
        assert actual == expected, (group, sorted(actual ^ expected)[:20])

    # Give each name a unique bit pattern. Checking both halves of every
    # split catches extra matches as well as missed ones, without launching
    # a new process for each name. Modded controls must never match.
    for bit in range((len(names) - 1).bit_length()):
        for side in range(2):
            group = {name for i, name in enumerate(names) if (i >> bit) & 1 == side}
            wanted = ",".join(sorted(group))
            expected = {i for i, state in enumerate(states) if registry[state] in group}
            csv = root / f"mask-{bit}-{side}.csv"
            run(*cmd, "-m", "select", "-q", f'Palette intersects "{wanted}"', "-o", csv)
            actual = rows(csv)
            if actual != expected:
                raise AssertionError([(divmod(states[i % len(states)], 16), i >= len(states),
                                       registry[states[i % len(states)]], i in expected)
                                      for i in sorted(actual ^ expected)[:20]])
            total = subprocess.check_output([*cmd, "-m", "sum", "--overlay-type", "#Blocks",
                                             "--overlay-data", wanted], timeout=90)
            assert int(total) == len(expected) * 4096, (bit, side, total, len(expected))


def check_changes(root, cmd, source, names, states, registry):
    # Encode every source name as a sequence of wool colors. Always edit
    # a fresh copy. Exclude air because replacing it fills missing sections.
    index = {name: i for i, name in enumerate(names) if name != "air"}
    for shift in range(0, (len(names) - 1).bit_length(), 4):
        color = {name: (i >> shift) & 15 for name, i in index.items()}
        rules = ",".join(f"{name}={COLORS[c]}_wool" for name, c in color.items())
        dest = root / f"colors-{shift}"
        run(*cmd, "-m", "change", "--fields", f'ReplaceBlocks="{rules}"', "-o", dest)
        count = 0
        for old, new in zip(records(source), records(dest / REGION), strict=True):
            count += 1
            slot = old[0]
            assert old[:2] == new[:2]
            if slot >= len(states) or registry[states[slot]] in (None, "air"):
                assert old == new, slot
                continue
            name = registry[states[slot]]
            section, = parse(new[2])["Level"]["Sections"]
            assert bytes(section["Blocks"]) == bytes([35]) * 4096, (name, states[slot])
            assert bytes(section["Data"]) == bytes([color[name] * 17]) * 2048, (name, states[slot])
        assert count == len(states) * 2


def client_registry(jar, classpath):
    """Query the game's block registry and getMetaFromState(getDefaultState())."""
    if hashlib.sha1(jar.read_bytes()).hexdigest() != "0f275bc1547d01fa5f56ba34bdc87d981ee12daf":
        raise ValueError("Expected the official 1.12.2 client")
    helper = Path(__file__).resolve().with_name("BlockDefaults112.java")
    cp = os.pathsep.join([str(jar.resolve()), classpath])
    with TemporaryDirectory() as tmp:
        config = Path(tmp) / "log4j2.xml"
        config.write_text('<Configuration><Loggers><Root level="off"/></Loggers></Configuration>',
                          encoding="utf8")
        text = subprocess.check_output(
            ["java", "-Djava.awt.headless=true", f"-Dlog4j2.configurationFile={config.as_uri()}",
             "-cp", cp, helper], cwd=tmp, timeout=60, encoding="utf8")
    names, defaults, opacity, stored = {}, {}, {}, set()
    banners, comparators, skulls = {}, {}, set()
    placements = {}
    beds = set()
    states = 0
    for line in text.splitlines():
        if line.startswith("PLACEMENT "):
            block, meta, decoded = map(int, line.split()[1:])
            assert (block, meta) not in placements
            placements[block, meta] = decoded
        elif line.startswith("BED "):
            _, code, state = line.split()
            name, raw = state.removesuffix("]").split("[")
            props = dict(pair.split("=") for pair in raw.split(","))
            assert name == "minecraft:bed" and set(props) == {"part", "facing", "occupied"}
            head = ("foot", "head").index(props["part"])
            occupied = ("false", "true").index(props["occupied"])
            direction = ("south", "west", "north", "east").index(props["facing"])
            assert int(code) == direction + 8 * head + 4 * head * occupied, state
            beds.add((direction, head, occupied))
        elif line.startswith("BANNER "):
            _, code, state = line.split()
            name, prop = state.removeprefix("minecraft:").removesuffix("]").split("[")
            key, value = prop.split("=")
            assert int(code) not in banners
            banners[int(code)] = f"{{Name:{name},Properties:{{{key}:'{value}'}}}}"
        elif line.startswith("SKULL "):
            _, code, state = line.split()
            name, raw = state.removesuffix("]").split("[")
            props = dict(pair.split("=") for pair in raw.split(","))
            number, meta = divmod(int(code), 16)
            assert number == 144 and name == "minecraft:skull" and meta not in skulls
            assert props == {"nodrop": str(bool(meta & 8)).lower(),
                             "facing": ("down", "up", "north", "south", "west", "east")[meta & 7]}, state
            skulls.add(meta)
        elif line.startswith("COMPARATOR "):
            _, code, state = line.split()
            _, raw = state.removesuffix("]").split("[")
            props = dict(pair.split("=") for pair in raw.split(","))
            number, meta = divmod(int(code), 16)
            assert number in (149, 150) and int(code) not in comparators
            assert props == {"powered": str(bool(meta & 8)).lower(),
                             "mode": "subtract" if meta & 4 else "compare",
                             "facing": ("south", "west", "north", "east")[meta & 3]}, state
            comparators[int(code)] = props
        elif line.startswith("BLOCK "):
            _, number, key, meta, light, count, mask = line.split()
            assert key.startswith("minecraft:") and int(number) not in names
            names[int(number)] = key.removeprefix("minecraft:")
            defaults[int(number)] = int(meta)
            opacity[int(number)] = int(light)
            stored.update(int(number) * 16 + n for n in range(16) if int(mask) & (1 << n))
            states += int(count)
    # The height scan rejects the two unassigned slots even without an Add array.
    assert set(names) == set(range(253)) | {255}
    assert len(set(names.values())) == 254
    assert states == 5485
    assert len(stored) == 1674
    assert len(beds) == 16
    print("Matched all 16 bed states and head-only occupancy to the client registry")
    assert len(banners) == 20
    assert len(skulls) == 12
    print("Matched all 12 skull directions and no-drop flags to the client registry")
    assert len(comparators) == 32
    print("Matched all 32 comparator metadata values to the client registry")
    assert len(placements) == 24 * 16
    assert all(16 * block + meta in stored for (block, _), meta in placements.items())
    return names, defaults, opacity, stored, banners, placements


def check_material_swaps(exe, placements):
    """Compare every pair of materials, including noncanonical source metadata."""
    total = normalized = 0
    for group in (STAIRS, DOORS, {"chest": 54, "trapped_chest": 146}):
        names = list(group)
        # The old chest filters cover two vertical and four horizontal
        # codes. All sixteen codes match the stair and door names.
        count = 6 if "chest" in group else 16
        entries = [(name, meta) for name in names for meta in range(count)]
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            world = root / "source"
            source = world / REGION
            source.parent.mkdir(parents=True)
            original = make_region([16 * group[name] + meta for name, meta in entries])
            source.write_bytes(original)
            for shift in range(len(names)):
                targets = dict(zip(names, names[shift:] + names[:shift], strict=True))
                rules = ",".join(f"{a}={b}" for a, b in targets.items())
                dest = root / f"change-{shift}"
                run(exe, "-m", "change", "-w", world, "--fields", f'ReplaceBlocks="{rules}"', "-o", dest)
                for old, new in zip(records(source), records(dest / REGION), strict=True):
                    slot = old[0]
                    if not shift or slot >= len(entries):
                        assert old == new, (shift, slot)
                        continue
                    name, meta = entries[slot]
                    block = group[targets[name]]
                    expected = placements[group[name], meta]
                    assert placements[block, expected] == expected
                    assert old[:2] == new[:2]
                    section, = parse(new[2])["Level"]["Sections"]
                    assert bytes(section["Blocks"]) == bytes([block]) * 4096, (name, meta, block)
                    assert bytes(section["Data"]) == bytes([17 * expected]) * 2048, (name, meta, block)
                    normalized += meta != expected
                    total += 1
                assert source.read_bytes() == original
    assert (total, normalized) == (3596, 1628)
    print(f"Matched {total} material swaps to the client, including {normalized} reserved values")


def check_light_heights(exe, defaults, opacity):
    """One column per block ID above a stone floor. Corrupt every old height."""
    blocks, data = bytearray(4096), bytearray(2048)
    blocks[256:512] = bytes([1]) * 256
    heights = [82] * 256
    for number, meta in defaults.items():
        i = 5 * 256 + number
        blocks[i] = number
        data[i // 2] |= meta << (4 * (i % 2))
        if opacity[number]:
            heights[number] = 86
    section = nbt.Compound(Y=nbt.Byte(5), Blocks=nbt.ByteArray(memoryview(blocks).cast("b")),
                           Data=nbt.ByteArray(memoryview(data).cast("b")))
    level = nbt.Compound(xPos=nbt.Int(0), zPos=nbt.Int(0), Sections=nbt.List([section]),
                         HeightMap=nbt.IntArray([3] * 256))
    chunk = nbt.File({"Level": level, "DataVersion": nbt.Int(1343)})
    encoded = io.BytesIO()
    chunk.write(encoded)
    with TemporaryDirectory() as tmp:
        world, fixed, again = [Path(tmp) / label for label in ("world", "fixed", "again")]
        (world / REGION).parent.mkdir(parents=True)
        raw = fixture(encoded.getvalue(), 0, 0)
        (world / REGION).write_bytes(raw)
        for src, dst in ((world, fixed), (fixed, again)):
            run(exe, "-m", "change", "-w", src, "-o", dst, "--fields", "FixHeightmaps=true")
        original, = records(world / REGION)
        result, = records(fixed / REGION)
        assert original[:2] == result[:2]
        expected, actual = parse(original[2]), parse(result[2])
        expected["Level"]["HeightMap"] = nbt.IntArray(heights)
        found = actual["Level"]["HeightMap"]
        assert list(found) == heights, [i for i in range(256) if found[i] != heights[i]]
        assert canonical(actual) == canonical(expected)
        assert list(records(again / REGION)) == [result]
        assert (world / REGION).read_bytes() == raw
    print(f"Matched Minecraft light heights for {len(defaults)} default states and preserved every other tag")


def check_targets(exe, targets, defaults):
    with TemporaryDirectory() as tmp:
        world = Path(tmp) / "input"
        source = world / REGION
        source.parent.mkdir(parents=True)
        original = make_region([16])  # plain stone and a modded control
        source.write_bytes(original)
        stone, control = records(source)
        for number, name in targets:
            out = Path(tmp) / name
            run(exe, "-w", world, "-m", "change", "-o", out,
                "--fields", f"ReplaceBlocks=stone=minecraft:{name}")
            first, second = records(out / REGION)
            assert first[:2] == stone[:2] and second == control, name
            section, = parse(first[2])["Level"]["Sections"]
            assert bytes(section["Blocks"]) == bytes([number]) * 4096, name
            expected = defaults.get(number, 0)
            assert bytes(section["Data"]) == bytes([expected * 17]) * 2048, name
        assert source.read_bytes() == original


def check_placements(exe, targets):
    """Write each table default from wool, with a modded copy directly behind it."""
    wool = [35 * 16 + color for color in range(16)]
    # FlowerPot item and damage for the sixteen old block 140 metadata values.
    pots = [("air", 0), ("red_flower", 0), ("yellow_flower", 0),
            ("sapling", 0), ("sapling", 1), ("sapling", 2), ("sapling", 3),
            ("red_mushroom", 0), ("brown_mushroom", 0), ("cactus", 0),
            ("deadbush", 0), ("tallgrass", 2), ("sapling", 4), ("sapling", 5),
            ("red_flower", 1), ("red_flower", 2)]

    def section(states):
        ids, data = bytearray(4096), bytearray(2048)
        for i, state in enumerate(states + wool):
            ids[i] = state >> 4
            data[i // 2] |= (state & 15) << (4 * (i % 2))
        ids[256:288] = bytes([1]) * 32  # solid roof over unknown extended IDs
        add = bytearray(2048)
        add[8:16] = bytes([17]) * 8

        def array(buf):
            return nbt.ByteArray(memoryview(buf).cast("b"))

        return nbt.Compound(Y=nbt.Byte(3), Blocks=array(ids), Data=array(data), Add=array(add))

    level = nbt.Compound(xPos=nbt.Int(0), zPos=nbt.Int(0), Sections=nbt.List([section(wool)]))
    buf = io.BytesIO()
    nbt.File({"DataVersion": nbt.Int(1343), "Level": level}).write(buf)
    original = fixture(buf.getvalue(), 0, 0)
    with TemporaryDirectory() as tmp:
        world = Path(tmp) / "input"
        src = world / REGION
        src.parent.mkdir(parents=True)
        src.write_bytes(original)
        for offset in range(0, len(targets), 16):
            batch = targets[offset:offset + 16]
            rules = ",".join(f"{color}_wool={name}" for color, (name, _) in zip(COLORS, batch))
            dest = Path(tmp) / str(offset)
            run(exe, "-w", world, "-m", "change", "-o", dest,
                "--fields", f'ReplaceBlocks="{rules}"')
            [(slot, stamp, raw)] = records(dest / REGION)
            assert slot == 0 and int.from_bytes(stamp, "big") == 1700000000
            result = parse(raw)["Level"]
            expected = wool.copy()
            tiles = {}
            for x, (_, state) in enumerate(batch):
                block = state >> 4
                # A 1.12 pot stores its contents in a block entity. A generic
                # skull placed on the floor needs the standing direction bit.
                if block == 140:
                    item, damage = pots[state & 15]
                    tiles[x] = {"id": "minecraft:flower_pot", "Item": f"minecraft:{item}", "Data": damage}
                    state = 140 * 16
                elif block == 144:
                    state = 144 * 16 + 1
                    tiles[x] = {"id": "minecraft:skull", "SkullType": 0, "Rot": 0}
                elif block in (176, 177):
                    tiles[x] = {"id": "minecraft:banner", "Base": 15}
                expected[x] = state
            actual, = result["Sections"]
            for key, value in section(expected).items():
                assert canonical(actual[key]) == canonical(value), (batch, key)
            records_here = result.get("TileEntities", [])
            assert len(records_here) == len(tiles)
            assert {t["x"]: dict(t) for t in records_here} == {
                x: dict(tags, x=x, y=48, z=0) for x, tags in tiles.items()
            }, batch
        assert src.read_bytes() == original
    print(f"Read back {len(targets)} numeric replacements and verified extended-ID controls")


def check_aliases(exe, mapping, table):
    # Ignore reserved metadata when identifying aliases. Include it in
    # the actual chunks so a rename cannot normalize an unknown state.
    groups = {}
    for file in (table, table.with_name("legacy_aliases.txt")):
        for row in file.read_text(encoding="utf8").splitlines():
            if row.startswith("B "):
                _, name, *values = row.split()
                key = frozenset(v for v in map(int, values) if v in mapping)
                assert key, name
                groups.setdefault(key, []).append(name)
    aliases = [(min(states) // 16, list(permutations(names, 2)))
               for states, names in groups.items() if len(names) > 1]
    assert len(aliases) == len({block for block, _ in aliases}) == 41
    count = 0
    for step in range(max(len(pairs) for _, pairs in aliases)):
        cases = [(block, pairs[step]) for block, pairs in aliases if step < len(pairs)]
        for offset in range(0, len(cases), 32):
            batch = cases[offset:offset + 32]
            states = [block * 16 + meta for block, _ in batch for meta in range(16)]
            rules = ",".join(f"{a}={b}" for _, (a, b) in batch)
            with TemporaryDirectory() as tmp:
                world = Path(tmp) / "input"
                src = world / REGION
                src.parent.mkdir(parents=True)
                original = make_region(states)
                src.write_bytes(original)
                out = world.parent / "output"
                run(exe, "-w", world, "-m", "change", "--fields", f'ReplaceBlocks="{rules}"',
                    "-o", out)
                assert src.read_bytes() == original
                assert (out / REGION).read_bytes() == original, rules
                count += len(batch)
    assert count == 86
    print(f"Verified {count} alias directions on {count * 16} numeric states and as many Add controls")


def check_redstone_devices(exe, names):
    """Reverse ID changes on disk and compare every stored tag and update."""
    opposite = {93: 94, 94: 93, 149: 150, 150: 149}
    devices = {**opposite, 151: 178}
    diodes = ",".join(f"{names[a]}={names[b]}" for a, b in opposite.items())

    def number(value):
        return value if value < 128 else value - 256

    def chunk(swapped):
        blocks, data, high = [0] * 4096, [0] * 2048, [0] * 2048
        tiles, ticks = [], []
        for row, original in enumerate(list(devices) * 2):
            # Repeat each row with the upper ID nibble set as a modded control.
            extended = row >= len(devices)
            block = devices[original] if swapped and not extended else original
            for x in range(16):
                slot = row * 16 + x
                blocks[slot] = number(block)
                data[slot // 2] |= x << (4 * (x % 2))
                if extended:
                    high[slot // 2] = 17
                    # Known opaque roof so height repair never needs a mod's opacity.
                    blocks[slot + 256] = 1
                pos = dict(x=nbt.Int(x), y=nbt.Int(48), z=nbt.Int(row))
                if original in (149, 150):
                    tiles.append(nbt.Compound(**pos, id=nbt.String("minecraft:comparator"),
                                              OutputSignal=nbt.Int(x), extra=nbt.Long(2**40 + slot)))
                if original == 151:
                    tiles.append(nbt.Compound(**pos, id=nbt.String("minecraft:daylight_detector"),
                                              extra=nbt.Long(2**45 + slot)))
                tick = nbt.Int(block) if x % 2 else nbt.String("minecraft:" + names[block])
                ticks.append(nbt.Compound(**pos, i=tick, t=nbt.Int(slot + 1), p=nbt.Int(-2)))
        section = nbt.Compound(Y=nbt.Byte(3), Blocks=nbt.ByteArray(blocks),
                               Data=nbt.ByteArray(list(map(number, data))), Add=nbt.ByteArray(high))
        return nbt.Compound(xPos=nbt.Int(0), zPos=nbt.Int(0), Sections=nbt.List([section]),
                            TileEntities=nbt.List(tiles), TileTicks=nbt.List(ticks))

    with TemporaryDirectory() as tmp:
        world = Path(tmp) / "input"
        src = world / REGION
        src.parent.mkdir(parents=True)
        buf = io.BytesIO()
        nbt.File({"DataVersion": nbt.Int(1343), "Level": chunk(False)}).write(buf)
        original = fixture(buf.getvalue(), 0, 0)
        src.write_bytes(original)
        # The plain detector filter matches both numeric IDs. Test the
        # reverse separately, then do both edits with an explicit property.
        for folder, swapped, detector in (
            ("changed", True, f"{names[151]}={names[178]}"),
            ("restored", False, f"{names[178]}={names[151]}"),
            ("invert", True, "daylight_detector={Name:daylight_detector,Properties:{inverted:'true'}}"),
            ("normal", False, "daylight_detector={Name:daylight_detector,Properties:{inverted:'false'}}"),
        ):
            rules = f"{diodes},{detector}"
            dst = Path(tmp) / folder
            run(exe, "-m", "change", "-w", world, "--fields", f'ReplaceBlocks="{rules}"', "-o", dst)
            [(slot, time, raw)] = records(dst / REGION)
            assert slot == 0 and int.from_bytes(time, "big") == 1700000000
            result = parse(raw)
            assert result["DataVersion"] == 1343
            expected = chunk(swapped)
            for key, value in expected.items():
                assert canonical(result["Level"][key]) == canonical(value), (folder, key)
            assert src.read_bytes() == original
            world = dst
    print("Twice swapped and restored 80 redstone states with 80 Add controls, 96 records and 160 ticks")


def property_targets(path):
    """Build expected metadata from PrismarineJS independently of the Rust encoder."""
    data = json.loads(checked(path, "ec4c09040d3554643962e57b851ba6dc19d9aca2"))["blocks"]
    # Keep only stored properties. The flattened table includes neighbor-derived
    # placeholders such as stair shape, redstone connections and leaf distance.
    fields = {}

    def allow(ids, keys):
        for block in ids:
            assert block not in fields
            fields[block] = keys.split()

    allow([6], "stage")
    allow([8, 9, 10, 11, 118], "level")
    allow([17, 90, 155, 162, 170, 202, 216], "axis")
    allow([18, 161], "persistent")
    allow([23, 158], "facing triggered")
    allow([27, 28, 157], "shape powered")
    allow([29, 33], "facing extended")
    allow([34], "facing type")
    allow([43, 44, 125, 126, 181, 182, 204, 205], "type")
    allow([46], "unstable")
    allow([50, 54, 65, 68, 86, 91, 130, 145, 146, 177, 198, *range(219, 251)], "facing")
    allow([51, 59, 81, 83, 104, 105, 115, 141, 142, 200, 207, 212], "age")
    allow([53, 67, 108, 109, 114, 128, 134, 135, 136, 156, 163, 164, 180, 203], "facing half")
    allow([55, 147, 148], "power")
    allow([60], "moisture")
    allow([61, 62, 75, 76], "facing lit")
    allow([63, 176], "rotation")
    allow([66], "shape")
    allow([69, 77, 143], "face facing powered")
    allow([70, 72], "powered")
    allow([73, 74, 123, 124], "lit")
    allow([78], "layers")
    allow([84], "has_record")
    allow([92], "bites")
    allow([93, 94], "facing delay powered")
    allow([96, 167], "facing half open")
    allow([99, 100], "down up north south west east")
    allow([106], "north east south west")
    allow([107, *range(183, 188)], "facing open powered")
    allow([117], "has_bottle_0 has_bottle_1 has_bottle_2")
    allow([120], "facing eye")
    allow([127], "age facing")
    allow([131], "facing attached powered")
    allow([132], "attached powered disarmed")
    allow([137, 210, 211], "conditional facing")
    allow([149, 150], "facing mode powered")
    allow([151, 178], "power inverted")
    allow([154], "facing enabled")
    allow([218], "facing powered")

    # Decay checks and seamless doubles can flatten to a single value.
    # Write the canonical lowest metadata here.
    targets = {}
    for pair, state in data.items():
        block, meta = map(int, pair.split(":"))
        if block not in fields or "[" not in state:
            continue
        if block == 155 and meta > 4:
            # Neither 6 nor 10 has an axis in the 1.12.2 client.
            continue
        name, raw = state[:-1].split("[")
        name = LEGACY_NAMES.get(block, name.removeprefix("minecraft:"))
        props = dict(item.split("=") for item in raw.split(","))
        # The pinned table infers comparator power from its ID. The 1.12.2
        # registry and Minecraft upgrade read bit 3. For an explicit target
        # require the encodings to agree and check divergent sources separately.
        if block in (149, 150) and bool(meta & 8) != (block == 150):
            continue
        # A button on a horizontal surface has no stored direction. The
        # flattened table fills in a facing that can even vary with power.
        if block in (77, 143) and props["face"] != "wall":
            del props["facing"]
        values = [f"{key}:'{props[key]}'" for key in fields[block] if key in props]
        if not values:
            continue
        rule = "{Name:" + name + ",Properties:{" + ",".join(values) + "}}"
        code = block * 16 + meta
        targets[rule] = min(code, targets.get(rule, code))
    assert len(targets) == 1241 and len({state // 16 for state in targets.values()}) == 151
    return sorted(targets.items())


def check_structure_modes(exe, path):
    """Compare each mode with the registry and preserve neighboring extended IDs."""
    blocks = json.loads(checked(path, "ec4c09040d3554643962e57b851ba6dc19d9aca2"))["blocks"]
    prefix = "minecraft:structure_block[mode="
    modes = {int(key.split(":")[1]): value[len(prefix):-1]
             for key, value in blocks.items() if key.startswith("255:") and value.startswith(prefix)}
    assert set(modes) == set(range(4)) and set(modes.values()) == {"save", "load", "corner", "data"}

    def chunk(target=None):
        # Four vanilla blocks followed by four extended blocks with the same low byte.
        states = [target if target is not None else i for i in range(4)] + list(range(4))
        data = [a | b << 4 for a, b in zip(states[::2], states[1::2], strict=True)]
        section = nbt.Compound(Y=nbt.Byte(3), Blocks=nbt.ByteArray([-1] * 8 + [0] * 4088),
                               Data=nbt.ByteArray(data + [0] * 2044),
                               Add=nbt.ByteArray([0, 0, 17, 17] + [0] * 2044))
        tiles = nbt.List([nbt.Compound(id=nbt.String("minecraft:structure_block"),
                                       x=nbt.Int(i), y=nbt.Int(48), z=nbt.Int(0),
                                       mode=nbt.String(modes[states[i]].upper()),
                                       name=nbt.String(f"example:keep_{i}"), seed=nbt.Long(128 + i))
                          for i in (2, 1, 3, 0)])
        level = nbt.Compound(xPos=nbt.Int(0), zPos=nbt.Int(0), LightPopulated=nbt.Byte(1),
                             Sections=nbt.List([section]), TileEntities=tiles)
        return nbt.File({"DataVersion": nbt.Int(1343), "Level": level})

    with TemporaryDirectory() as tmp:
        world = Path(tmp) / "source"
        source = world / REGION
        source.parent.mkdir(parents=True)
        buf = io.BytesIO()
        chunk().write(buf)
        original = fixture(buf.getvalue(), 0, 0)
        source.write_bytes(original)
        for target, mode in modes.items():
            dest = Path(tmp) / mode
            rule = f'ReplaceBlocks="structure_block={{Name:structure_block,Properties:{{mode:{mode}}}}}"'
            run(exe, "-w", world, "-m", "change", "-o", dest, "--fields", rule)
            (slot, stamp, raw), = records(dest / REGION)
            assert (slot, int.from_bytes(stamp, "big")) == (0, 1700000000)
            assert canonical(parse(raw)) == canonical(chunk(target)), mode
            assert source.read_bytes() == original
    print("Verified all 16 structure block mode combinations and their block entities")


def check_overrides(exe, mapping):
    """Change a single field, including cases that switch ID but keep the tile."""
    # Each rule sets selected bits in the original nibble. Choose different
    # source IDs for every rule so they all run on the same region at once.
    rules, cases = [], {}

    def override(source, target, prop, ids, mask, bits, dest=None):
        rules.append(f"{source}={{Name:{target},Properties:{{{prop}}}}}")
        for block in ids:
            states = [block * 16 + n for n in range(16) if block * 16 + n in mapping]
            assert states
            for old in states:
                new = (dest or block) * 16 + (old & 15 & ~mask) + bits
                assert new in mapping and old not in cases
                cases[old] = new

    override("furnace", "furnace", "lit:'false'", [61, 62], 0, 0, 61)
    override("dispenser", "dropper", "triggered:'false'", [23], 8, 0, 158)
    override("piston", "sticky_piston", "facing:up", [33], 7, 1, 29)
    override("sticky_piston", "piston", "extended:'false'", [29], 8, 0, 33)
    override("piston_head", "piston_head", "type:sticky", [34], 8, 8)
    override("hopper", "hopper", "enabled:'false'", [154], 8, 8)
    override("jukebox", "jukebox", "has_record:'true'", [84], 1, 1)
    override("brewing_stand", "brewing_stand", "has_bottle_1:'false'", [117], 2, 0)
    override("powered_rail", "activator_rail", "shape:ascending_north", [27], 7, 4, 157)
    override("detector_rail", "detector_rail", "powered:'true'", [28], 8, 8)
    override("oak_stairs", "brick_stairs", "half:top", [53], 4, 4, 108)
    override("repeater", "repeater", "delay:'4'", [93, 94], 12, 12)
    override("comparator", "comparator", "mode:subtract", [149, 150], 4, 4)
    override("leaves", "leaves", "persistent:'false'", [18], 4, 0)
    override("wooden_slab", "wooden_slab", "type:bottom", [126], 8, 0)
    override("vine", "vine", "west:'true'", [106], 2, 2)
    override("oak_fence_gate", "oak_fence_gate", "open:'true'", [107], 4, 4)
    override("oak_trapdoor", "oak_trapdoor", "facing:north", [96], 3, 0)
    override("command_block", "command_block", "conditional:'true'", [137], 8, 8)
    override("observer", "observer", "facing:down", [218], 7, 0)
    override("lever", "lever", "powered:'true'", [69], 8, 8)
    override("stone_button", "oak_button", "powered:'false'", [77], 8, 0, 143)
    override("oak_button", "stone_button", "face:floor", [143], 7, 5, 77)
    override("tripwire_hook", "tripwire_hook", "attached:'true'", [131], 4, 4)
    override("tripwire", "tripwire", "disarmed:'false'", [132], 8, 0)
    override("daylight_detector", "daylight_detector", "inverted:'true'", [151, 178], 0, 0, 178)
    states = sorted(cases)
    assert len(states) <= 512
    with TemporaryDirectory() as tmp:
        world, dest = Path(tmp) / "input", Path(tmp) / "edited"
        source = world / REGION
        source.parent.mkdir(parents=True)
        original = make_region(states)
        source.write_bytes(original)
        run(exe, "-w", world, "-m", "change", "-o", dest,
            "--fields", 'ReplaceBlocks="' + ",".join(rules) + '"')
        before, after = list(records(source)), list(records(dest / REGION))
        assert len(before) == len(after) == 2 * len(states)
        for old, new in zip(before, after, strict=True):
            slot = old[0]
            assert old[:2] == new[:2]
            if slot >= len(states) or states[slot] == cases[states[slot]]:
                assert old == new, slot
                continue
            state = states[slot]
            block, meta = divmod(cases[state], 16)
            section, = parse(new[2])["Level"]["Sections"]
            assert bytes(section["Blocks"]) == bytes([block]) * 4096, state
            assert bytes(section["Data"]) == bytes([meta * 17]) * 2048, state
            assert "Add" not in section
        assert source.read_bytes() == original
    print(f"Checked partial overrides on {len(states)} states and {len(states)} Add controls")


def check_original(exe, mapping, blocks, client, classpath, explicit):
    original = json.loads(checked(blocks, "4ff204c27ac0d8486ad126615ac19a1609e2df41"))
    table = Path(__file__).resolve().parents[1] / "rust/data/legacy.txt"
    entries = (line.split() for line in table.read_text().splitlines() if line.startswith("B "))
    current = {name: set(map(int, values)) for _, name, *values in entries}
    names = {b["id"]: b["name"] for b in original}
    names.update({227: "silver_shulker_box", 243: "silver_glazed_terracotta"})
    if client:
        game, defaults, opacity, stored, banners, placements = client_registry(client, classpath)
        for meta in range(16):
            decoded = placements[155, meta]
            assert decoded == (meta if meta <= 4 else 0), (meta, decoded)
            expected = mapping[155 * 16 + decoded]
            assert 155 * 16 + meta in current[expected], (meta, expected)
        print("Matched all 16 raw quartz values to the 1.12.2 client")
        check_material_swaps(exe, placements)
        assert banners == {code: rule for rule, code in explicit if code >> 4 in (176, 177)}
        print("Matched 16 standing rotations and four wall directions to the client registry")
        assert game == names, game.items() ^ names.items()
        assert all(state in stored for _, state in explicit)
        print("Matched 254 block names and checked explicit targets against 1,674 stored states")
        check_light_heights(exe, defaults, opacity)
    else:
        defaults = {18: 8, 36: 2, 64: 3, 67: 3, 75: 5, 91: 2, 93: 2, 94: 2,
                    107: 2, 143: 4, 149: 2, 150: 2, 161: 8, 227: 1, 243: 2}
    check_redstone_devices(exe, names)
    aliases = {number: name for number, name in names.items() if name not in current}
    assert len(aliases) == 58
    # Check all four-bit patterns. Reserved values are negative controls.
    cases = {state: aliases[block] if state in mapping else None
             for block in aliases for state in range(block * 16, block * 16 + 16)}
    check_states(exe, cases)
    # Reserved metadata zero remains readable, but must not be written.
    more = [(54, "chest"), (130, "ender_chest"), (146, "trapped_chest"),
            (177, "wall_banner"), (90, "portal"), (90, "nether_portal")]
    if not client:
        defaults.update({54: 2, 130: 2, 146: 2, 177: 2, 90: 1})
    check_targets(exe, [*aliases.items(), *more], defaults)
    targets = []
    for data in (table, table.with_name("legacy_aliases.txt")):
        for row in data.read_text(encoding="utf8").splitlines():
            if row.startswith("B "):
                _, name, first, *_ = row.split()
                assert ":" not in name, ("namespaced numeric alias", name)
                assert int(first) in mapping, (name, "reserved target", first)
                targets.append((name, int(first)))
    assert len(targets) == len(dict(targets)) == 544
    check_placements(exe, targets)
    with TemporaryDirectory() as tmp:
        world = Path(tmp) / "input"
        source = world / REGION
        source.parent.mkdir(parents=True)
        before = make_region([5 * 16, 5 * 16 + 1])
        source.write_bytes(before)
        out = Path(tmp) / "conflict"
        result = subprocess.run([exe, "-w", world, "-m", "change", "-o", out,
                                 "--fields", 'ReplaceBlocks="planks=sand,oak_planks=stone"'],
                                timeout=60, capture_output=True)
        assert result.returncode and b"overlapping numeric" in result.stderr and not out.exists()
        assert source.read_bytes() == before
    print(f"Checked {len(aliases) + len(more)} written defaults and overlapping rules")
    check_aliases(exe, mapping, table)


def check_states(exe, mapping):
    ordered = sorted(mapping)
    names = sorted(set(mapping.values()) - {None})
    for offset in range(0, len(ordered), 512):
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            world = root / "input"
            source = world / REGION
            source.parent.mkdir(parents=True)
            states = ordered[offset:offset + 512]
            original = make_region(states, pair_plants=True)
            source.write_bytes(original)
            cmd = [exe, "-w", world]
            check_filters(root, cmd, names, states, mapping)
            check_changes(root, cmd, source, names, states, mapping)
            assert source.read_bytes() == original
            print(f"Verified {len(states)} states and {len(states)} Add controls")
    print(f"Verified {len(ordered)} metadata combinations and {len(names)} names")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("mapping", type=Path)
    parser.add_argument("--original", type=Path, help="also verify the 1.12 blocks.json names")
    parser.add_argument("--client-1122", type=Path, help="query the official 1.12.2 client registry")
    parser.add_argument("--client-classpath", help="trusted absolute classpath for client dependencies")
    args = parser.parse_args()
    if args.client_1122 or args.client_classpath:
        if not (args.original and args.client_1122 and args.client_classpath):
            parser.error("client check requires --original, --client-1122 and --client-classpath")
    mapping = registry(args.mapping)
    check_states(args.exe.resolve(), mapping)
    explicit = property_targets(args.mapping)
    check_placements(args.exe.resolve(), explicit)
    check_structure_modes(args.exe.resolve(), args.mapping)
    check_overrides(args.exe.resolve(), mapping)
    if args.original:
        check_original(args.exe.resolve(), mapping, args.original, args.client_1122,
                       args.client_classpath, explicit)


if __name__ == "__main__":
    main()
