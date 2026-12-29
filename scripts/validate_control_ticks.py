"""Test scheduled updates, chest edits and imports in temporary Minecraft 26.4.1 test worlds.

Requires the same installed client, JDK 25 and Python libraries as validate_vanilla.
The game test server and editor use only disposable copies. No player saves or credentials are needed.
"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import tempfile

import nbtlib as n

from validate_anvil import REGION, parse, records
from validate_scripts import canonical, run
from validate_vanilla import classpath, run_client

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
    if mode in ("populate", "intact", "trapped", "shifted"):
        assert 12 <= int(tick) <= 100, (mode, tick)
    else:
        expected = max(delays) + 6 if delays else 12
        assert int(tick) == expected, (mode, tick, expected)


def simulate(command, folder, mode, fixture=None, delays=()):
    folder.mkdir()
    if fixture is not None and fixture.is_dir():
        shutil.copytree(fixture, folder / WORLD)
    elif fixture is not None:
        shutil.copyfile(fixture, folder / "fixture.mca")
    # The default game test can finish and stop the server while our tick
    # callback is still waiting. Give it a setup period longer than our
    # checks. The callback reports completion before the server stops.
    if fixture is None or not fixture.is_dir():
        pack = folder / WORLD / "datapacks/mca"
        tests = pack / "data/mca/test_instance"
        tests.mkdir(parents=True)
        meta = {"description": "MCA Selector control simulation", "min_format": 129, "max_format": 129}
        (pack / "pack.mcmeta").write_text(json.dumps({"pack": meta}), encoding="utf-8")
        test = {"type": "minecraft:function", "function": "minecraft:always_pass",
                "structure": "minecraft:empty", "environment": "minecraft:default",
                "setup_ticks": 200, "max_ticks": 1}
        (tests / "controls.json").write_text(json.dumps(test), encoding="utf-8")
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


def main():
    if not __debug__:
        raise RuntimeError("Run without Python optimization to enable verification")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("minecraft", type=Path)
    parser.add_argument("--java", default="java")
    parser.add_argument("--dimensions", action="store_true",
                        help="Also test chest edits and shifted imports across three dimensions in a disposable save")
    args = parser.parse_args()
    command = [args.java, "-Xmx2g", "-Djava.awt.headless=true", "-cp",
               classpath(args.minecraft, "26.4.1"), Path(__file__).resolve().with_name("ControlTickCheck.java")]
    with tempfile.TemporaryDirectory(prefix="mca-control-ticks-") as directory:
        check(args.exe.resolve(), command, Path(directory))
        if args.dimensions:
            check_dimensions(args.exe.resolve(), command, Path(directory))


if __name__ == "__main__":
    main()
