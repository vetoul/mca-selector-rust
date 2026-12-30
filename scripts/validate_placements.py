"""Check placement edits against the installed Minecraft Java block registry."""

from collections import defaultdict

import nbtlib as n

from palette_fixture import write_region
from validate_anvil import REGION, parse, records
from validate_colors import parse_state
from validate_inventories import palette_values
from validate_machines import check_rejected_edit
from validate_materials import make_section, material_chunk, material_region
from validate_scripts import run


def cases(heights, version):
    names = set("""
        moving_piston chiseled_bookshelf creaking_heart jukebox light turtle_egg
        dried_ghast sea_pickle grindstone lectern bell sculk_sensor calibrated_sculk_sensor
        sculk_shrieker decorated_pot crafter trial_spawner vault sulfur_spike amethyst_cluster
        large_amethyst_bud medium_amethyst_bud small_amethyst_bud mangrove_propagule
        shelf_mushroom pitcher_crop cave_vines pink_petals wildflowers leaf_litter big_dripleaf
        big_dripleaf_stem small_dripleaf pale_moss_carpet straw_bed
    """.split())
    if version >= 5136:
        names.update(("icicle", "ice_crystal"))
    values = defaultdict(lambda: defaultdict(set))
    states = {}
    for line in (heights / "expected.tsv").read_text(encoding="utf-8").splitlines():
        name, props = parse_state(line.split("\t")[1])
        # Structure mode also changes block entity data. It needs the
        # separate structure-block fixture rather than a bare palette.
        if len(props) == 1 and name != "structure_block":
            names.add(name)
        if name not in names and not name.endswith(("_coral_wall_fan", "_head", "_skull")):
            continue
        if name == "piston_head":
            continue
        states[name] = props
        for field, value in props.items():
            values[name][field].add(value)
    assert names <= set(states) and len(states) == len(names) + 24

    # Use a different starting value even when the target is the default.
    # Other properties keep the last state supplied by the game.
    tests = defaultdict(list)
    for name, fields in values.items():
        for key, choices in fields.items():
            ordered = sorted(choices)
            assert len(ordered) > 1
            for i, target in enumerate(ordered):
                initial = states[name] | {key: ordered[i - 1]}
                tests[name].append((key, target, initial))
    return tests


def mixed_versions(root, exe):
    # A rule may be valid in the first chunk and fail in a later chunk.
    # The destination must not be published in either case.
    case = root / "mixed"
    src = case / "input" / REGION
    src.parent.mkdir(parents=True)
    inputs = []
    versions = (5141, 5023, 4189)
    for slot, version in enumerate(versions):
        jukebox = {"has_record": "false"}
        if version == 5141:
            jukebox["playlist_mode"] = "false"
        heart = {"axis": "y", "natural": "true"}
        if version == 4189:
            heart["active"] = "true"
        else:
            heart["creaking_heart_state"] = "awake"
        chunk = material_chunk(version, [
            ((1, 2, 1), "jukebox", jukebox, 0),
            ((2, 2, 1), "creaking_heart", heart, 0),
        ])
        inputs.append((slot, (1700000000 + slot).to_bytes(4, "big"), chunk))
    write_region(src, 0, 0, inputs)
    original = src.read_bytes()
    check_rejected_edit(exe, case, original,
                        "jukebox={Name:jukebox,Properties:{playlist_mode:'true'}}", "playlist_mode")
    check_rejected_edit(exe, case, original,
                        "creaking_heart={Name:creaking_heart,Properties:{creaking_heart_state:dormant}}",
                        "creaking heart stores active")
    run(exe, "-m", "change", "-w", case / "input", "-o", case / "edited",
        "--fields", 'ReplaceBlocks="creaking_heart={Name:creaking_heart,Properties:{axis:x}}"')
    for old, record in zip(inputs, records(case / "edited" / REGION), strict=True):
        assert old[:2] == record[:2]
        initial, edited = old[2], parse(record[2])
        assert initial["DataVersion"] == edited["DataVersion"]
        for entry in initial["sections"][0]["block_states"]["palette"]:
            if entry.get("id", entry.get("Name")) == "minecraft:creaking_heart":
                entry.get("properties", entry.get("Properties"))["axis"] = n.String("x")
        assert (palette_values(initial["sections"][0]) == palette_values(edited["sections"][0])).all()
    assert src.read_bytes() == original
    print("Preserved heart settings in all three chunks on the axis edit and rejected incompatible changes atomically")


def cauldron_versions(root, exe):
    # 1.16.5 stores level on cauldron. 20w45a has separate water
    # and lava IDs. Powder snow followed one snapshot later.
    case = root / "cauldrons"
    src = case / "input" / REGION
    src.parent.mkdir(parents=True)
    inputs = []
    versions = (2586, 2681, 2682, 5141)
    positions = [(x, 2, 1) for x in range(1, 4)]
    for slot, version in enumerate(versions):
        old = {"level": "0", "custom": "retain"} if slot == 0 else {}
        entries = [(positions[0], "cauldron", old, 0)]
        if version >= 2681:
            entries.append((positions[1], "water_cauldron", {"level": "1"}, 0))
        if version >= 2682:
            entries.append((positions[2], "powder_snow_cauldron", {"level": "2"}, 0))
        inputs.append((slot, (1700000000 + slot).to_bytes(4, "big"), material_chunk(version, entries)))
    write_region(src, 0, 0, inputs)
    original = src.read_bytes()

    fill = "cauldron={Name:cauldron,Properties:{level:'3'}}"
    for rule, reason in [
        (fill, "cauldron has no level"),
        ("cauldron=water_cauldron", "2586"),
        ("cauldron=lava_cauldron", "2586"),
        ("water_cauldron=powder_snow_cauldron", "2681"),
        ("cauldron={Name:lava_cauldron,Properties:{level:'1'}}", "lava_cauldron"),
        ("minecraft:.*cauldron={Name:water_cauldron,Properties:{level:'0'}}", "level"),
    ]:
        check_rejected_edit(exe, case, original, rule, reason)

    # A selection that excludes incompatible chunks must still work.
    for label, query, rule in [
        ("old", "DataVersion < 2681", fill),
        ("new", "DataVersion >= 2681", "water_cauldron={Name:water_cauldron,Properties:{level:'3'}}"),
        ("snow", "DataVersion >= 2682", "water_cauldron=powder_snow_cauldron"),
    ]:
        run(exe, "-m", "change", "-w", case / "input", "-o", case / label,
            "--query", query, "--fields", f'ReplaceBlocks="{rule}"')
        for before, record in zip(records(src), records(case / label / REGION), strict=True):
            slot = before[0]
            if not {"old": slot == 0, "new": slot >= 1, "snow": slot >= 2}[label]:
                assert before == record
                continue
            assert before[:2] == record[:2]
            edited = parse(record[2])
            version = versions[slot]
            assert edited["DataVersion"] == version
            if label == "old":
                expected = [(positions[0], "cauldron", {"level": "3", "custom": "retain"}, 0)]
            else:
                expected = [(positions[0], "cauldron", {}, 0)]
                if label == "snow":
                    expected.append((positions[1], "powder_snow_cauldron", {"level": "1"}, 0))
                else:
                    expected.append((positions[1], "water_cauldron", {"level": "3"}, 0))
                if slot >= 2:
                    expected.append((positions[2], "powder_snow_cauldron", {"level": "2"}, 0))
            section = edited["Level"]["Sections"][0] if version < 2800 else edited["sections"][0]
            want = palette_values(make_section(version, 0, {}, expected))
            assert (palette_values(section) == want).all(), (slot, label)
        assert src.read_bytes() == original
    print("Verified cauldron edits at four data versions and rejected six conflicts with and without force")


def generate_placements(root, exe, version, write_states):
    mixed_versions(root, exe)
    cauldron_versions(root, exe)
    tests = cases(root / "heights", version)
    batches = total = 0
    names = sorted(tests, key=lambda name: len(tests[name]), reverse=True)
    # Each replacement acts on a distinct source ID. Up to 15 IDs plus air
    # fit the four-bit packing used by material_region.
    while any(tests.values()):
        group = [name for name in names if tests[name]][:15]
        case = root / "placements" / str(batches)
        entries, expected, rules = [], [], []
        before, after = {}, {}
        for x, name in enumerate(group):
            field, value, initial = tests[name].pop()
            target = initial | {field: value}
            pos = (x, 2, 1)
            entries.append((pos, name, initial, 0))
            expected.append((pos, name, target, 0))
            before[pos] = ("minecraft:" + name, initial)
            after[pos] = ("minecraft:" + name, target)
            rules.append(f"{name}={{Name:{name},Properties:{{{field}:'{value}'}}}}")
        data = material_region(version, entries)
        source = case / "input" / REGION
        source.parent.mkdir(parents=True)
        source.write_bytes(data)
        write_states(case, before, after)
        run(exe, "-m", "change", "-w", case / "input", "-o", case / "edited",
            "--fields", 'ReplaceBlocks="' + ",".join(rules) + '"')
        record, = records(case / "edited" / REGION)
        got = palette_values(parse(record[2])["sections"][0])
        want = palette_values(make_section(version, 0, {}, expected))
        assert (got == want).all(), (batches, rules)
        assert source.read_bytes() == data
        batches += 1
        total += len(entries)

    case = root / "placements" / "0"
    original = (case / "input" / REGION).read_bytes()
    invalid = [
        ("sea_pickle", "pickles", "5"),
        ("crafter", "orientation", "up_up"),
        ("player_head", "rotation", "16"),
        ("cave_vines", "age", "26"),
        ("lectern", "powerd", "true"),
        ("chiseled_bookshelf", "slot_6_occupied", "true"),
        ("infested_deepslate", "axis", "n"),
        ("sunflower", "half", "top"),
        ("beetroots", "age", "4"),
        ("water", "level", "16"),
        ("snow", "layers", "0"),
        ("nether_portal", "axis", "y"),
        ("red_wall_banner", "rotation", "5"),
        ("oak_sapling", "stage", "2"),
        ("jigsaw", "orientation", "up_down"),
    ]
    for name, key, value in invalid:
        rule = f"{name}={{Name:{name},Properties:{{{key}:'{value}'}}}}"
        check_rejected_edit(exe, case, original, rule, key)
    print(f"Verified {total} placement values across {len(names)} block types and rejected {len(invalid)} invalid edits with and without force")
    return batches, total
