"""Test scheduled updates, chest edits, imports and terrain blending in temporary Minecraft 26.4.1 test worlds.

Requires the same installed client, JDK 25 and Python libraries as validate_vanilla.
The game test server and editor use only disposable copies. No player saves or credentials are needed.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile

import nbtlib as n

import validate_biome_grids as grids
from validate_anvil import REGION, parse, records
from validate_scripts import canonical, run
from validate_transfers import put
from validate_vanilla import DATA_VERSIONS, classpath, run_client

WORLD = Path("simulations/run")
DIMENSION = WORLD / "dimensions/minecraft/overworld"
SITE_CHUNKS = (-1, 0, 32)
EDITS = {
    "explicit": ("stone_button={Name:oak_button,Properties:{face:wall,facing:east,powered:'true'}},"
                 "oak_button={Name:stone_button,Properties:{face:wall,facing:west,powered:'true'}},"
                 "oak_leaves={Name:birch_leaves,Properties:{persistent:'false',distance:'4',waterlogged:'true'}},"
                 "oak_fence={Name:spruce_fence,Properties:{waterlogged:'true',"
                 "north:'false',south:'false',east:'false',west:'false'}}"),
    "partial": ("stone_button={Name:oak_button,Properties:{facing:east}},"
                "oak_button={Name:stone_button,Properties:{facing:west}},"
                "oak_leaves={Name:birch_leaves,Properties:{persistent:'false'}},"
                "oak_fence={Name:spruce_fence,Properties:{north:'false'}}"),
}


def check_completion(output, mode, delays):
    # A clean server exit alone doesn't prove that its callback ran.
    completed = []
    for line in output.splitlines():
        if "CONTROL_FAILED " in line:
            raise AssertionError(line)
        if "CONTROL_OK " in line:
            completed.append(line.split("CONTROL_OK ", 1)[1])
    assert len(completed) == 1, (mode, completed)
    actual, tick = completed[0].split()
    assert actual == mode, (mode, actual)
    if mode == "blending":
        assert int(tick) == 0
    elif mode in ("populate", "intact", "trapped", "shifted"):
        assert 12 <= int(tick) <= 100, (mode, tick)
    else:
        expected = max(delays) + 6 if delays else 12
        assert int(tick) == expected, (mode, tick, expected)


def install_test_pack(folder):
    # The default game test can finish and stop the server while our tick
    # callback is still waiting. Give it a setup period longer than our
    # checks. The callback reports completion before the server stops.
    pack = folder / WORLD / "datapacks/mca"
    tests = pack / "data/mca/test_instance"
    tests.mkdir(parents=True)
    meta = {"description": "MCA Selector control simulation", "min_format": 129, "max_format": 129}
    (pack / "pack.mcmeta").write_text(json.dumps({"pack": meta}), encoding="utf-8")
    test = {"type": "minecraft:function", "function": "minecraft:always_pass",
            "structure": "minecraft:empty", "environment": "minecraft:default",
            "setup_ticks": 200, "max_ticks": 1}
    (tests / "controls.json").write_text(json.dumps(test), encoding="utf-8")
    return pack


def simulate(command, folder, mode, fixture=None, delays=()):
    folder.mkdir()
    if fixture is not None and fixture.is_dir():
        shutil.copytree(fixture, folder / WORLD)
    elif fixture is not None:
        shutil.copyfile(fixture, folder / "fixture.mca")
    if fixture is None or not fixture.is_dir():
        install_test_pack(folder)
    output = run_client(folder, [*command, mode, *map(str, delays)])
    check_completion(output, mode, delays)
    return folder / DIMENSION / REGION


def pending_updates(path):
    slot, _, raw = next(records(path))
    assert slot == 0
    chunk = parse(raw)
    ticks = chunk["block_ticks"]
    result = {(int(t["x"]), int(t["y"]), int(t["z"])): t for t in ticks}
    assert len(result) == len(ticks) == 4, (path, list(result))
    ordered = [result[x, 80, 3] for x in (3, 8, 13)] + [result[3, 80, 11]]
    return ordered, chunk["fluid_ticks"]


def check(exe, command, root):
    capture = simulate(command, root / "capture", "capture")
    original = capture.read_bytes()
    ticks, water = pending_updates(capture)
    assert sorted((t["i"], t["x"], t["y"], t["z"], t["t"]) for t in water) == [
        ("minecraft:water", x, 80, 11, 5) for x in (3, 8)]
    assert [t["i"] for t in ticks] == ["minecraft:stone_button", "minecraft:oak_button",
                                      "minecraft:polished_blackstone_button", "minecraft:oak_leaves"]
    assert ticks[3]["t"] == 1
    delays = [int(t["t"]) for t in ticks[:3]]
    assert delays == [13, 23, 13], delays
    simulate(command, root / "original", "original", capture, delays)

    src = root / "source"
    (src / REGION).parent.mkdir(parents=True)
    shutil.copyfile(capture, src / REGION)
    # Only the swapped button IDs and the new leaf ID should change in the saved queue.
    ticks[3]["i"] = n.String("minecraft:birch_leaves")
    ticks[0]["i"], ticks[1]["i"] = ticks[1]["i"], ticks[0]["i"]
    for label, edits in EDITS.items():
        dst = root / label
        run(exe, "-m", "change", "-w", src, "-o", dst, "--fields", f'ReplaceBlocks="{edits}"')
        assert (src / REGION).read_bytes() == capture.read_bytes() == original
        updated, fluids = pending_updates(dst / REGION)
        assert canonical(updated) == canonical(ticks)
        assert canonical(fluids) == canonical(water)
        assert list(records(dst / REGION))[1:] == list(records(capture))[1:]
        simulate(command, root / f"replay-{label}", "edited", dst / REGION, delays)
    print(f"Minecraft 26.4.1 released all three buttons at {delays} ticks before and after editing, "
          "with lamps switching off four ticks later. Leaf distance changed from 4 to 1 before "
          "the water updates on tick 5. Only the fence let water through in all three copies.")


def world_records(world):
    result = {}
    for region in (world / "dimensions/minecraft").glob("*/*/r.*.*.mca"):
        _, rx, rz, _ = region.name.split(".")
        for i, timestamp, raw in records(region):
            key = (region.parent.parent.name, region.parent.name, int(rx) * 32 + i % 32, int(rz) * 32 + i // 32)
            assert key not in result
            result[key] = timestamp, raw
    return result


def check_site_edit(before, after, dimension):
    changed = {(dimension, layer, c, c) for layer in ("region", "poi") for c in SITE_CHUNKS}
    assert before.keys() == after.keys()
    actual = {key for key in before if before[key] != after[key]}
    assert actual == changed, (dimension, actual ^ changed)
    for key in changed:
        stamp, raw = before[key]
        new_stamp, updated = after[key]
        assert stamp == new_stamp, key
        expected = parse(raw)
        if key[1] == "poi":
            # Minecraft must recheck the section. Preserve every bell record.
            section = expected["Sections"]["4"]
            assert section["Valid"] == 1
            section["Valid"] = n.Byte(0)
        else:
            # All chests in this fixture use the default block state.
            expected.pop("isLightOn")
            for section in expected["sections"]:
                section.pop("SkyLight", None)
                section.pop("BlockLight", None)
                if section["Y"] == 4:
                    palette = section["block_states"]["palette"]
                    palette[palette.index("minecraft:chest")] = n.String("minecraft:trapped_chest")
            chest, = (t for t in expected["block_entities"] if t["id"] == "minecraft:chest")
            chest["id"] = n.String("minecraft:trapped_chest")
        assert canonical(parse(updated)) == canonical(expected), key
    print(f"{dimension} verified {len(changed)} changed records and {len(before) - len(changed)} unchanged")


def check_site_import(source, before, after, dimension):
    """Only the three new terrain, entity and POI records per site may differ."""
    destinations = {(dimension, layer, c + 33, c - 35)
                    for layer in ("region", "entities", "poi") for c in SITE_CHUNKS}
    assert after.keys() == before.keys() | destinations
    assert all(after[key] == before[key] for key in before.keys() - destinations)
    for key in destinations:
        _, layer, x, z = key
        stamp, raw = source[dimension, layer, x - 33, z + 35]
        new_stamp, updated = after[key]
        assert new_stamp == stamp, key
        old, new = parse(raw), parse(updated)
        if layer == "region":
            old.update(xPos=n.Int(x), zPos=n.Int(z))
            for name in ("block_entities", "block_ticks", "fluid_ticks"):
                for entry in old.get(name, ()):
                    entry["x"] = n.Int(entry["x"] + 33 * 16)
                    entry["z"] = n.Int(entry["z"] - 35 * 16)
        elif layer == "entities":
            old["Position"] = n.IntArray([x, z])
            original, = old["Entities"]
            copied, = new["Entities"]
            assert original["id"] == "minecraft:armor_stand"
            assert list(original["UUID"]) != list(copied["UUID"])
            original["UUID"] = copied["UUID"]
            original["Pos"][0] = n.Double(original["Pos"][0] + 33 * 16)
            original["Pos"][2] = n.Double(original["Pos"][2] - 35 * 16)
        else:
            bell, = old["Sections"]["4"]["Records"]
            px, py, pz = map(int, bell["pos"])
            bell["pos"] = n.IntArray([px + 33 * 16, py, pz - 35 * 16])
        assert canonical(new) == canonical(old), key
    print(f"{dimension} verified all nine imported records and unchanged surroundings")


def check_dimensions(exe, command, root):
    def hashes(folder):
        return {p.relative_to(folder): hashlib.sha256(p.read_bytes()).digest()
                for p in folder.rglob("*") if p.is_file()}

    simulate(command, root / "populate", "populate")
    source = root / "populate" / WORLD
    initial = hashes(source)
    simulate(command, root / "intact", "intact", source)
    selection = root / "sites.csv"
    selection.write_text("".join(f"{c // 32};{c // 32};{c};{c}\n" for c in SITE_CHUNKS), encoding="ascii")
    previous = root / "scratch"
    shutil.copytree(source, previous)
    before = world_records(previous)
    for dimension in ("overworld", "the_nether", "the_end"):
        target = root / dimension
        saved = hashes(previous)
        run(exe, "-m", "change", "-w", previous, "--dimension", dimension, "-s", selection,
            "-o", target, "--fields", 'ReplaceBlocks="chest=trapped_chest"')
        assert hashes(previous) == saved
        after = world_records(target)
        check_site_edit(before, after, dimension)
        before, previous = after, target
    simulate(command, root / "trapped", "trapped", previous)
    assert hashes(source) == initial
    print("Minecraft verified all nine chests, inventories, bell meeting points and armor stands after reopening.")

    # Keep the trapped chests and import a second set of ordinary chests.
    # Minecraft must load original and copied armor stands at the same time.
    original = world_records(source)
    for dimension in ("overworld", "the_nether", "the_end"):
        target = root / ("shift-" + dimension)
        saved = hashes(previous)
        run(exe, "-m", "import", "-w", previous, "--dimension", dimension, "--source-world", source,
            "--source-dimension", dimension, "--source-selection", selection, "--x-offset", "33",
            "--z-offset", "-35", "-o", target)
        assert hashes(previous) == saved and hashes(source) == initial
        after = world_records(target)
        check_site_import(original, before, after, dimension)
        before, previous = after, target
    # Check uniqueness across dimensions as well as within each loaded level.
    stands = [tuple(mob["UUID"]) for (_, layer, _, _), (_, raw) in before.items()
              if layer == "entities" for mob in parse(raw)["Entities"]
              if mob["id"] == "minecraft:armor_stand"]
    assert len(stands) == len(set(stands)) == 18
    simulate(command, root / "shifted", "shifted", previous)
    assert hashes(source) == initial
    print("Minecraft reopened the original and copied sites in all three dimensions.")


def check_section_borders(exe, command, root, src, selection):
    original = (src / REGION).read_bytes()
    before = list(records(src / REGION))

    def edited(folder):
        after = list(records(folder / REGION))
        assert after[0][:2] == before[0][:2] and after[1:] == before[1:]
        assert (src / REGION).read_bytes() == original
        return parse(after[0][2])

    # Clearing only light must leave even the compressed chunk untouched.
    for end, scope in [("low", ":-5"), ("high", "20:")]:
        dst = root / end
        run(exe, "-m", "change", "-w", src, "-s", selection, "-o", dst,
            "--fields", f"DeleteSections={scope}")
        assert list(records(dst / REGION)) == before

    cleared = root / "cleared"
    run(exe, "-m", "change", "-w", src, "-s", selection, "-o", cleared,
        "--fields", "DeleteSections=:,ForceBlend=1")
    empty = edited(cleared)
    assert empty["blending_data"] == n.Compound(min_section=n.Int(-4), max_section=n.Int(20))
    rows = {int(s["Y"]): s for s in empty["sections"]}
    assert set(rows) == set(range(-5, 21))
    for y in (-5, 20):
        assert set(rows[y]) == {"Y"}
    for y in range(-4, 20):
        assert list(rows[y]["biomes"]["palette"]) == ["minecraft:desert"]
        assert rows[y]["block_states"] == n.Compound(palette=n.List([n.Compound({"": n.String("minecraft:air")})]))
    simulate(command, root / "reload-cleared", "cleared", cleared / REGION)

    def paste(base, dst, scope, shift):
        return [exe, "-m", "import", "-w", base, "--source-world", src,
                "--source-selection", selection, "--sections=" + scope, "--y-offset", str(shift),
                "--overwrite", "-o", dst]

    # Preserve the original edge when moving the last section back into the world.
    top, both = root / "top", root / "both"
    run(*paste(src, top, "19:", -1))
    top_bytes = (top / REGION).read_bytes()
    run(*paste(top, both, ":-4", 1))
    assert (top / REGION).read_bytes() == top_bytes
    copied = edited(both)
    sections = {int(s["Y"]): s for s in copied["sections"]}
    for row in parse(before[0][2])["sections"]:
        y = int(row["Y"])
        if y in (-4, 19):
            for pos in (y, y + (1 if y < 0 else -1)):
                for key in ("block_states", "biomes"):
                    assert canonical(sections[pos][key]) == canonical(row[key])
    simulate(command, root / "reload-copied", "pasted", both / REGION)

    for i, (scope, shift) in enumerate([("19", 1), ("-4", -1), ("20", -1), ("-5", 1), (":", 1)]):
        dst = root / f"invalid-{i}"
        result = subprocess.run(paste(src, dst, scope, shift), capture_output=True, timeout=90)
        assert result.returncode and b"saved build range" in result.stderr, result.stderr[-400:]
        assert not dst.exists()
        assert (src / REGION).read_bytes() == original
    print(f"Minecraft verified cleared and copied borders. Five unsafe pastes rejected, "
          f"all {len(before) - 1} neighboring records and the source preserved.")


def check_lighting_borders(exe, command, root, *, sections_only=False):
    capture = simulate(command, root / "capture", "borders")
    original = capture.read_bytes()
    src, dst = root / "source", root / "edited"
    (src / REGION).parent.mkdir(parents=True)
    shutil.copyfile(capture, src / REGION)
    selection = root / "center.csv"
    selection.write_text("0;0;0;0\n", encoding="ascii")
    if sections_only:
        return check_section_borders(exe, command, root, src, selection)
    in_place = exe.suffix.lower() == ".jar"
    if in_place:
        shutil.copytree(src, dst)
        run(command[0], "-Djava.awt.headless=true", "-jar", exe, "-m", "change", "-w", dst,
            "-s", selection, "--force", "--fields", "Biome=forest,ForceBlend=true")
    else:
        run(exe, "-m", "change", "-w", src, "-o", dst, "-s", selection,
            "--force", "--fields", "Biome=forest,ForceBlend=1")
    assert (src / REGION).read_bytes() == capture.read_bytes() == original

    # Only the central chunk is edited. Check every tag before the game
    # recalculates lighting and heightmaps when it opens the copy.
    before, after = list(records(capture)), list(records(dst / REGION))
    assert before[0][0] == after[0][0] == 0
    if not in_place:
        assert before[0][1] == after[0][1]
    assert before[1:] == after[1:]
    expected = parse(before[0][2])
    expected.pop("Heightmaps")
    expected.pop("isLightOn")
    expected["blending_data"] = n.Compound(min_section=n.Int(-4), max_section=n.Int(20))
    sections = {int(row["Y"]): row for row in expected["sections"]}
    assert set(sections) == set(range(-5, 21))
    for y in (-5, 20):
        assert "BlockLight" in sections[y] and "biomes" not in sections[y]
    for y in range(-4, 20):
        grid = sections[y]["biomes"]
        grid.pop("data", None)
        assert list(grid["palette"]) == ["minecraft:desert"]
        grid["palette"] = n.List([n.String("minecraft:forest")])
    actual = parse(after[0][2])
    assert actual.get("blending_data") == expected["blending_data"], actual.get("blending_data")
    assert canonical(expected) == canonical(actual)
    simulate(command, root / "reopen", "relit", dst / REGION)
    print("Minecraft reopened the forest chunk with glowstone at full brightness on both boundaries. "
          f"Both lighting rows and all {len(before) - 1} neighboring chunks were preserved.")


def add_plateau(root, exe, java, dimensions, name, settings, end_section, height):
    # Omit empty sections. The last saved section is solid all the way to its top.
    sections = n.List[n.Compound]()
    for y in range(-4, end_section):
        section = grids.section(16, ["plains"])
        section["Y"] = n.Byte(y)
        section["block_states"]["palette"][0] = n.String("minecraft:stone")
        sections.append(section)
    plateau = n.File(dict(DataVersion=n.Int(DATA_VERSIONS["26.4.1"]), status=n.String("minecraft:full"),
                          xPos=n.Int(0), zPos=n.Int(0), yPos=n.Int(-4), sections=sections,
                          PostProcessing=n.List([n.List() for _ in range(height // 16)])))
    src, dst = root / (name + "_control"), root / (name + "_blended")
    file, original = put(src, "region", plateau, (0, 0))
    in_place = exe.suffix.lower() == ".jar"
    if in_place:
        # Java edits in place and may update the timestamp.
        shutil.copytree(src, dst)
        run(java, "-Djava.awt.headless=true", "-jar", exe,
            "-m", "change", "-w", dst, "--fields", "ForceBlend=true")
    else:
        run(exe, "-m", "change", "-w", src, "-o", dst, "--fields", "ForceBlend=1")
    assert file.read_bytes() == original
    (slot, stamp, raw), = records(dst / REGION)
    assert slot == 0
    if not in_place:
        assert stamp == next(records(file))[1]
    result = parse(raw)
    result.pop("blending_data")
    assert canonical(plateau) == canonical(result)

    # Each level starts with exactly one saved chunk. Generate every neighbor in game.
    for path in (src, dst):
        dimensions["mca:" + path.name] = {
            "type": settings, "generator": {
                "type": "minecraft:noise", "settings": settings,
                "biome_source": {"type": "minecraft:fixed", "biome": "minecraft:plains"}}}
        target = root / "server" / WORLD / "dimensions/mca" / path.name / REGION
        target.parent.mkdir(parents=True)
        shutil.copyfile(path / REGION, target)


def check_blending(exe, command, root, client):
    folder = root / "server"
    pack = install_test_pack(folder)
    # The game test server selects its own flat preset. Extend it with two pairs
    # of noise dimensions, keeping all game assets in the temporary directory.
    preset = "data/minecraft/worldgen/world_preset/flat_all_dimensions.json"
    tall_height = 480
    with zipfile.ZipFile(client) as jar:
        world = json.loads(jar.read(preset))
        # Ore veins and vegetation can cross chunk boundaries during decoration.
        # Keep the normal noise generator and isolate the terrain it produces.
        plains = "data/minecraft/worldgen/biome/plains.json"
        biome = json.loads(jar.read(plains))
        biome["features"] = []
        (pack / plains).parent.mkdir(parents=True)
        (pack / plains).write_text(json.dumps(biome), encoding="utf-8")
        for kind in ("dimension_type", "worldgen/noise_settings"):
            settings = json.loads(jar.read(f"data/minecraft/{kind}/overworld.json"))
            if kind == "dimension_type":
                settings.update(height=tall_height, logical_height=tall_height)
            else:
                settings["noise"]["height"] = tall_height
            target = pack / "data/mca" / kind / "tall.json"
            target.parent.mkdir(parents=True)
            target.write_text(json.dumps(settings), encoding="utf-8")
    add_plateau(root, exe, command[0], world["dimensions"], "normal", "minecraft:overworld", 8, 384)
    add_plateau(root, exe, command[0], world["dimensions"], "tall", "mca:tall", 25, tall_height)
    (pack / preset).parent.mkdir(parents=True)
    (pack / preset).write_text(json.dumps(world), encoding="utf-8")
    output = run_client(folder, [*command, "blending"])
    check_completion(output, "blending", ())


def main():
    if not __debug__:
        raise RuntimeError("Run without Python optimization to enable verification")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path, help="Rust CLI or, for --blending or --light-borders, a Java MCA Selector JAR")
    parser.add_argument("minecraft", type=Path)
    parser.add_argument("--java", default="java")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--dimensions", action="store_true",
                       help="Also test chest edits and shifted imports across three dimensions in a disposable save")
    group.add_argument("--section-borders", action="store_true",
                       help="Test vertical pastes and section clears at both build limits")
    group.add_argument("--light-borders", action="store_true",
                       help="Only test forced biome changes with glowstone at both build limits")
    group.add_argument("--blending", action="store_true",
                       help="Only test terrain generation next to ForceBlend edits at two different heights")
    args = parser.parse_args()
    if args.exe.suffix.lower() == ".jar" and not (args.blending or args.light_borders):
        parser.error("Testing a Java editor JAR requires --blending or --light-borders")
    command = [args.java, "-Xmx2g", "-Djava.awt.headless=true", "-cp",
               classpath(args.minecraft, "26.4.1"), Path(__file__).resolve().with_name("ControlTickCheck.java")]
    with tempfile.TemporaryDirectory(prefix="mca-control-ticks-") as directory:
        if args.light_borders or args.section_borders:
            return check_lighting_borders(args.exe.resolve(), command, Path(directory),
                                          sections_only=args.section_borders)
        if args.blending:
            client = args.minecraft / "versions/26.4.1/26.4.1.jar"
            return check_blending(args.exe.resolve(), command, Path(directory), client)
        check(args.exe.resolve(), command, Path(directory))
        if args.dimensions:
            check_dimensions(args.exe.resolve(), command, Path(directory))


if __name__ == "__main__":
    main()
