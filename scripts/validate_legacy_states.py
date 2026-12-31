"""Compare legacy state additions with an external registry and verify real commands.

Use a Querz/mcaselector 2.9 checkout and PrismarineJS/minecraft-data
data/pc/common/legacy.json. The verifier constructs its own temporary world.
"""
import argparse
import hashlib
import io
import json
from pathlib import Path
import struct
import subprocess
import tempfile

import nbtlib as nbt

from validate_anvil import REGION, parse, records
from validate_scripts import run, rows
from validate_versions import fixture


def checked(path, digest):
    data = path.read_bytes().replace(b"\r\n", b"\n")
    assert hashlib.sha1(f"blob {len(data)}\0".encode() + data).hexdigest() == digest, path
    return data.decode("utf-8")


# These state families have separate, unambiguous modern names. Include all
# valid metadata, so a previously overlapping name cannot silently match a
# similar block, including ordinary stone mistaken for smooth stone.
DISTINCT = {1, 17, 27, 28, 43, 44, 50, 66, 75, 76, 99, 100, 125, 126, 155, 157, 162, 181, 182, 204, 205}

LEGACY_NAMES = {8: "flowing_water", 10: "flowing_lava", 26: "bed", 144: "skull",
                176: "standing_banner", 177: "wall_banner"}


def registry_name(registry, state):
    block, meta = divmod(state, 16)
    if block == 155 and meta > 4:
        # BlockDefaults112 checks the game's decoder for all 16 nibbles.
        return "quartz_block"
    value = registry.get(f"{block}:{meta}")
    if not value:
        return None
    # The original editor distinguishes flowing fluids, wet farmland and
    # upper slabs. Bed colors, skull types and banner designs need a block
    # entity, so these ID-only fixtures use their pre-flattening names.
    if block == 60 and meta == 7:
        return "farmland_moist"
    if block in LEGACY_NAMES:
        return LEGACY_NAMES[block]
    name = value.partition("[")[0].removeprefix("minecraft:")
    return name + "_top" if "type=top" in value else name


def check_distinct(root, args):
    registry = json.loads(args.mapping.read_text(encoding="utf8"))["blocks"]
    # All 16 nibbles per block, including unused states, plus Add controls.
    states = [16 * block + meta for block in sorted(DISTINCT) for meta in range(16)]
    expected = check_names(root, args, registry, states)
    print(f"Verified {len(expected)} distinct names over {len(states)} states and {len(states)} Add controls")


def check_registry(root, args):
    """Cover every registered ID and metadata pair, including Add controls."""
    registry = json.loads(args.mapping.read_text(encoding="utf8"))["blocks"]
    states = []
    for key in registry:
        block, meta = map(int, key.split(":"))
        states.append(16 * block + meta)
    states.sort()
    assert len(set(states)) == len(states) == 1682
    # A region has room for 512 ordinary slots plus their extended-ID twins.
    names = set()
    for start in range(0, len(states), 512):
        group = states[start:start + 512]
        names.update(check_names(root / f"registry-{start}", args, registry, group))
    assert len(names) == 466
    print(f"Verified {len(names)} legacy names over {len(states)} registered states "
          f"and {len(states)} Add controls")


def check_names(root, args, registry, states):
    expected = {}
    for i, state in enumerate(states):
        name = registry_name(registry, state)
        if name:
            expected.setdefault(name, set()).add(i)
    world = root / "distinct"
    (world / REGION).parent.mkdir(parents=True)
    source = make_region(states, pair_plants=True)
    (world / REGION).write_bytes(source)
    cmd = [args.exe, "-w", world]
    for name, matches in expected.items():
        csv = root / f"distinct-{name}.csv"
        run(*cmd, "-m", "select", "-q", "Palette contains " + name, "-o", csv)
        actual = rows(csv)
        assert actual == matches, (name, [divmod(states[i % len(states)], 16)
                                         for i in sorted(actual ^ matches)])
        total = subprocess.check_output([*cmd, "-m", "sum", "--overlay-type", "#Blocks",
                                         "--overlay-data", name], timeout=60)
        assert int(total) == len(matches) * 4096, (name, total)
    # Give each name one of sixteen distinct colors. A shared source state
    # makes the simultaneous replacement invalid even if two colors repeat.
    colors = "white orange magenta light_blue yellow lime pink gray light_gray cyan purple blue brown green red black".split()
    rules, changed = [], {}
    for i, (name, matches) in enumerate(expected.items()):
        # Leave air as a control. Never replace wool with itself.
        if name == "air":
            continue
        color = i % len(colors)
        if name == colors[color] + "_wool":
            color = (color + 1) % len(colors)
        rules.append(name + "=" + colors[color] + "_wool")
        for slot in matches:
            changed[slot] = color
    dst = root / "colored"
    run(*cmd, "-m", "change", "--fields", 'ReplaceBlocks="' + ",".join(rules) + '"', "-o", dst)
    for old, new in zip(records(world / REGION), records(dst / REGION), strict=True):
        assert old[:2] == new[:2]
        if old[0] not in changed:
            assert old == new, old[0]
            continue
        section, = parse(new[2])["Level"]["Sections"]
        assert bytes(section["Blocks"]) == bytes([35]) * 4096
        assert bytes(section["Data"]) == bytes([17 * changed[old[0]]]) * 2048
    assert source == (world / REGION).read_bytes()
    return expected


def additions(checkout, mapping):
    legacy = checkout / "src/main/resources/mapping/java_1_9/block_name_to_id.csv"
    old = checked(legacy, "bdc9a382b72cb0e49a59e623f6bddb812d2c6dfc")
    registry = json.loads(checked(mapping, "ec4c09040d3554643962e57b851ba6dc19d9aca2"))["blocks"]
    baseline = set()
    for row in old.splitlines():
        names, block, variants = row.split(";")
        for name in names.split(","):
            for value in variants.split(",") if variants else range(16):
                baseline.add((name, int(block) * 16 + int(value)))
    # Compare against the registry also for corrections to existing rows.
    # Remove stale variants that could select and replace the wrong block.
    obsolete = {("infested_chiseled:stone_bricks", 97 * 16 + 5),
                ("smooth_sandstone", 24 * 16 + 2),
                ("smooth_red_sandstone", 179 * 16 + 1),
                ("chiseled_red_sandstone", 179 * 16 + 2)}
    for name, state in baseline:
        if name.startswith("potted_") and name != "potted_pruce_sapling":
            actual = registry[f"140:{state % 16}"].split("[")[0]
            if actual != "minecraft:" + name:
                obsolete.add((name, state))
        if state // 16 in DISTINCT and name != "log" and name != registry_name(registry, state):
            obsolete.add((name, state))
        if name in {"player_head", "player_wall_head"} and state // 16 == 144:
            obsolete.add((name, state))
    obsolete.update(("wall_sign", 68 * 16 + meta) for meta in range(16)
                    if f"68:{meta}" not in registry)
    assert len(obsolete) == 135
    assert obsolete <= baseline
    baseline -= obsolete
    aliases = {"bed": "red_bed", "dirt_path": "grass_path", "short_grass": "grass",
               "portal": "nether_portal", "lit_furnace": "furnace", "standing_sign": "sign",
               "oak_sign": "sign", "oak_wall_sign": "wall_sign",
               "smooth_stone_slab": "stone_slab", "water_cauldron": "cauldron"}
    table = Path(__file__).resolve().parents[1] / "rust/data/legacy.txt"
    changes = {}
    for row in table.read_text().splitlines():
        if not row.startswith("B "):
            continue
        _, name, *numbers = row.split()
        for state in map(int, numbers):
            assert (name, state) not in obsolete
            if (name, state) in baseline:
                continue
            block, meta = divmod(state, 16)
            if block == 155 and meta > 4:
                assert name == "quartz_block"
                external = registry["155:0"]
            else:
                external = registry[f"{block}:{meta}"]
            expected = aliases.get(name, name).removesuffix("_top")
            assert external.split("[")[0] == "minecraft:" + expected, (state, name, external)
            if name == "lit_furnace":
                assert "lit=true" in external
            if name.endswith("_top"):
                assert "type=top" in external
            changes.setdefault(name, set()).add(state)
    # Every vanilla double-slab state should now have a name, including
    # the seamless variants that flatten to distinct full blocks.
    known = set.union(*changes.values())
    for key in registry:
        block, meta = map(int, key.split(":"))
        if block in {43, 125, 181, 204}:
            assert block * 16 + meta in known, key
    assert changes["smooth_stone_slab"] == {43 * 16, 44 * 16, 44 * 16 + 8}
    assert changes["water_cauldron"] == {118 * 16 + level for level in (1, 2, 3)}
    assert sum(map(len, changes.values())) == 289
    return changes, baseline


def make_region(states, *, pair_plants=False):
    result = bytearray(8192)
    # Add a second set of chunks with identical low bytes but a nonzero Add
    # nibble. None of those modded IDs should select, count or change.
    for i, state in enumerate(states * 2):
        x, z = i % 32, i // 32
        block, variant = divmod(state, 16)
        section = nbt.Compound(Y=nbt.Byte(3), Blocks=nbt.ByteArray([block if block < 128 else block - 256] * 4096),
                               Data=nbt.ByteArray([variant * 17 if variant < 8 else variant * 17 - 256] * 2048))
        if pair_plants and block == 175 and variant >= 8:
            # Upper halves take their species from the row below.
            section["Data"] = nbt.ByteArray(([(variant - 8) * 17] * 128 +
                                             [variant * 17 - 256] * 128) * 8)
        if i >= len(states):
            section["Add"] = nbt.ByteArray([17] * 2048)
        level = nbt.Compound(xPos=nbt.Int(x), zPos=nbt.Int(z), Sections=nbt.List([section]),
                             TerrainPopulated=nbt.Byte(1), HeightMap=nbt.IntArray([64] * 256))
        data = io.BytesIO()
        nbt.File({"Level": level, "DataVersion": nbt.Int(1343)}).write(data)
        slot = fixture(data.getvalue(), x, z)
        assert len(slot) == 12288
        struct.pack_into(">I", result, 4 * i, ((2 + i) << 8) + 1)
        struct.pack_into(">I", result, 4096 + 4 * i, 1700000000 + i)
        result.extend(slot[8192:])
    return result


def check_slab_materials(root, args):
    registry = json.loads(args.mapping.read_text(encoding="utf8"))["blocks"]
    # The same IDs also encode four smooth blocks and unused metadata.
    # Untargeted halves, smooth blocks and extended IDs are controls.
    states = [block * 16 + meta for block in (43, 44, 125, 126, 181, 182, 204, 205)
              for meta in range(16)]
    by_state, by_material, grouped = {}, {}, {}
    for state in states:
        block, meta = divmod(state, 16)
        value = registry.get(f"{block}:{meta}", "")
        name, _, shape = value.removeprefix("minecraft:").removesuffix("]").partition("[type=")
        if not name.endswith("_slab"):
            continue
        by_material.setdefault(name, {}).setdefault(shape, []).append(state)
        if shape in ("double", "bottom"):
            by_state[state] = name, shape
        # The 1.12 wooden_slab and stone_slab2 groups include both halves.
        if block in (126, 182):
            grouped[state] = name, shape
    assert len(by_material) == 16 and len(by_state) == 37 and len(grouped) == 14
    world = root / "slabs"
    (world / REGION).parent.mkdir(parents=True)
    source = make_region(states)
    (world / REGION).write_bytes(source)

    def verify(target, names, matches, dest):
        rules = ",".join(f"{name}={target}" for name in names)
        run(args.exe, "-w", world, "-m", "change", "--fields", f'ReplaceBlocks="{rules}"', "-o", dest)
        changed = 0
        for old, new in zip(records(world / REGION), records(dest / REGION), strict=True):
            i = old[0]
            assert old[:2] == new[:2]
            if i >= len(states) or states[i] not in matches or matches[states[i]][0] == target:
                assert old == new, (target, i)
                continue
            state = states[i]
            name, shape = matches[state]
            # A seamless double has bit 3 set. Some materials only have
            # one encoding. For others use the matching texture variant.
            choices = by_material[target][shape]
            expected = next((s for s in choices if (s & 8) == (state & 8)), min(choices))
            block, meta = divmod(expected, 16)
            section, = parse(new[2])["Level"]["Sections"]
            assert bytes(section["Blocks"]) == bytes([block]) * 4096, (name, target, state)
            assert bytes(section["Data"]) == bytes([meta * 17]) * 2048, (name, target, state)
            changed += 1
        assert source == (world / REGION).read_bytes()
        return changed

    changes = group_changes = 0
    for target in by_material:
        changes += verify(target, by_material, by_state, root / target)
        group_changes += verify(target, ("wooden_slab", "stone_slab2"), grouped, root / ("group-" + target))
    assert changes == 37 * 15 and group_changes == 14 * 15
    print(f"Verified {changes} individual and {group_changes} grouped slab conversions "
          "across 16 materials and all unchanged records")


def check_rails(root, args):
    registry = json.loads(args.mapping.read_text(encoding="utf8"))["blocks"]
    states = [block * 16 + meta for block in (27, 28, 66, 157) for meta in range(16)]
    valid = {}
    for state in states:
        value = registry.get(f"{state // 16}:{state % 16}")
        if value:
            name, props = value.removeprefix("minecraft:").removesuffix("]").split("[")
            props = dict(pair.split("=") for pair in props.split(","))
            valid[state] = name, props["shape"], props.get("powered", "false")
    targets = {name for name, _, _ in valid.values()}
    codes = {spec: divmod(state, 16) for state, spec in valid.items()}
    assert len(valid) == len(codes) == 46 and len(targets) == 4
    world = root / "rails"
    (world / REGION).parent.mkdir(parents=True)
    source = make_region(states)
    (world / REGION).write_bytes(source)
    changes = 0
    for target in sorted(targets):
        dest = root / ("to-" + target)
        rules = ",".join(f"{name}={target}" for name in sorted(targets - {target}))
        run(args.exe, "-w", world, "-m", "change", "--fields", f'ReplaceBlocks="{rules}"', "-o", dest)
        for old, new in zip(records(world / REGION), records(dest / REGION), strict=True):
            i = old[0]
            assert old[:2] == new[:2]
            spec = valid.get(states[i]) if i < len(states) else None
            if not spec or spec[0] == target:
                assert old == new, (target, i)
                continue
            name, shape, power = spec
            if {name, target} != {"powered_rail", "activator_rail"}:
                power = "false"
            if (target, shape, power) not in codes:
                assert name == "rail" and shape in {"north_west", "north_east", "south_west", "south_east"}
                shape = "north_south"
            block, meta = codes[target, shape, power]
            section, = parse(new[2])["Level"]["Sections"]
            assert bytes(section["Blocks"]) == bytes([block]) * 4096, (target, i)
            assert bytes(section["Data"]) == bytes([17 * meta]) * 2048, (spec, target, meta)
            changes += 1
    assert changes == 138 and source == (world / REGION).read_bytes()
    print(f"Verified {changes} rail conversions, including power, curves and slopes")


def check_quartz(root, args):
    world = root / "quartz"
    source = world / REGION
    source.parent.mkdir(parents=True)
    original = make_region([155 * 16 + meta for meta in range(16)])
    source.write_bytes(original)
    # The client reads 5 through 15 as plain quartz. Keep raw nibbles in
    # identity edits and in sections outside the requested material.
    changes = {
        "quartz_block=quartz_block": {},
        "quartz_pillar=oak_log": {2: (17, 0), 3: (17, 4), 4: (17, 8)},
        "quartz_pillar={Name:quartz_pillar,Properties:{axis:x}}": {2: (155, 3), 4: (155, 3)},
        "quartz_block=stone": {m: (1, 0) for m in [0, *range(5, 16)]},
    }
    for index, (rule, expected) in enumerate(changes.items()):
        dest = root / f"quartz-{index}"
        run(args.exe, "-w", world, "-m", "change", "--fields", f'ReplaceBlocks="{rule}"', "-o", dest)
        seen = set()
        for old, new in zip(records(source), records(dest / REGION), strict=True):
            slot = old[0]
            seen.add(slot)
            if slot not in expected:
                assert old == new, (rule, slot)
                continue
            assert old[:2] == new[:2]
            section, = parse(new[2])["Level"]["Sections"]
            block, meta = expected[slot]
            assert bytes(section["Blocks"]) == bytes([block]) * 4096
            assert bytes(section["Data"]) == bytes([17 * meta]) * 2048
            assert "Add" not in section
        assert seen == set(range(32)) and source.read_bytes() == original
    print("Verified quartz identity, log axes, explicit rotations and plain replacements on 32 chunks")


def check_sandstone(root, args):
    # One chunk per variant plus the same low byte in a modded ID.
    states = [block * 16 + meta for block, meta in
              [(24, 0), (24, 1), (24, 2), (43, 9),
               (179, 0), (179, 1), (179, 2), (181, 8)]]
    registry = json.loads(args.mapping.read_text(encoding="utf8"))["blocks"]
    world = root / "sandstone"
    (world / REGION).parent.mkdir(parents=True)
    source = make_region(states)
    (world / REGION).write_bytes(source)
    java_matches = 0
    for i, code in enumerate(states):
        name = registry[f"{code // 16}:{code % 16}"].removeprefix("minecraft:")
        query = f'Palette contains "{name}"'
        args_for_name = ["-w", world, "-m", "select", "-q", query]
        csv = root / f"sandstone-{i}.csv"
        run(args.exe, *args_for_name, "-o", csv)
        assert rows(csv) == {i}, (name, rows(csv))
        if args.jar:
            output = root / f"java-sandstone-{i}.csv"
            run("java", "-jar", args.jar, *args_for_name, "-o", output)
            java_matches += rows(output) == {i}
    assert source == (world / REGION).read_bytes()
    print("Rust matched all eight sandstone variants and excluded every Add control")
    if args.jar:
        print(f"Java matched {java_matches} of eight queries including Add controls")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("checkout", type=Path)
    parser.add_argument("mapping", type=Path)
    parser.add_argument("--jar", type=Path)
    args = parser.parse_args()
    changes, baseline = additions(args.checkout, args.mapping)
    states = sorted(set.union(*changes.values()))
    assert len(states) == 270
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        check_sandstone(root, args)
        check_quartz(root, args)
        check_distinct(root, args)
        check_registry(root, args)
        check_slab_materials(root, args)
        check_rails(root, args)
        world = root / "generated"
        (world / REGION).parent.mkdir(parents=True)
        source = make_region(states)
        (world / REGION).write_bytes(source)
        cmd = [args.exe, "-w", world]
        for name, matches in changes.items():
            csv = root / (name + ".csv")
            run(*cmd, "-m", "select", "-q", "Palette contains " + name, "-o", csv)
            expect = {i for i, value in enumerate(states) if value in matches or (name, value) in baseline}
            assert rows(csv) == expect, (name, rows(csv) ^ expect)
        print(f"Verified all {len(changes)} names, {len(states)} states and {len(states)} Add controls")
        # The modern slab alias includes both halves plus the ordinary double.
        names = sorted(changes.keys() - {"portal", "standing_sign", "stone_slab"})
        total = subprocess.check_output([*cmd, "-m", "sum", "--overlay-type", "#Blocks",
                                         "--overlay-data", ",".join(names)], timeout=60)
        assert int(total) == len(states) * 4096
        # Historical aliases for a single state still conflict. No partially
        # edited copy should be published.
        dst = root / "edited"
        conflict = 'ReplaceBlocks="portal=gold_block,nether_portal=stone"'
        error = subprocess.run([*cmd, "-m", "change", "--fields", conflict, "-o", dst],
                               timeout=60, capture_output=True)
        assert error.returncode and not dst.exists()
        assert b"overlapping numeric replacement rules for minecraft:nether_portal and minecraft:portal" in error.stderr
        rules = ",".join(name + "=gold_block" for name in names)
        run(*cmd, "-m", "change", "--fields", f'ReplaceBlocks="{rules}"', "-o", dst)
        count = 0
        for old, new in zip(records(world / REGION), records(dst / REGION), strict=True):
            count += 1
            assert old[:2] == new[:2]
            if old[0] >= len(states):
                assert old == new
            else:
                section, = parse(new[2])["Level"]["Sections"]
                assert bytes(section["Blocks"]) == b"\x29" * 4096, old[0]
                assert bytes(section["Data"]) == b"\0" * 2048
        assert count == len(states) * 2
        print(f"Counted and replaced {int(total):,} blocks, all Add controls byte-identical")
        if args.jar:
            output = root / "java.csv"
            run("java", "-jar", args.jar, "-w", world, "-m", "select", "-q",
                "Palette contains observer", "-o", output)
            print("Powered observer matches on this fixture", len(rows(root / "observer.csv")),
                  "in Rust and", len(rows(output)), "in Java")
        assert source == (world / REGION).read_bytes()


if __name__ == "__main__":
    main()
