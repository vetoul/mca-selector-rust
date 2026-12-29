"""Compare nest, button or leaf edits with saved heightmaps and lighting.

All inputs are temporary generated copies. Requires Python 3.10+, NumPy,
nbtlib and the original MCA Selector 2.9 JAR. Verification is outside timing.
"""
import argparse
import csv
from itertools import permutations
from pathlib import Path
import shutil
from statistics import median
from tempfile import TemporaryDirectory

import nbtlib as n

from benchmark_import import digest, java_runtime
from benchmark_layer_edits import timed
from benchmark_materials import JAVA_SHA256
from benchmark_sites import append
from validate_anvil import parse, records
from validate_scripts import canonical
from validate_storage import entity

REGION = Path("region/r.0.0.mca")
HONEY = """ReplaceBlocks="bee_nest={Name:'minecraft:bee_nest',Properties:{honey_level:'0'}}" """.strip()
BUTTONS = """ReplaceBlocks="stone_button={Name:'minecraft:oak_button',Properties:{facing:west}}" """.strip()
LEAVES = """ReplaceBlocks="oak_leaves={Name:'minecraft:oak_leaves',Properties:{persistent:'false'}}" """.strip()
FIELDS = {"nest": HONEY, "button": BUTTONS, "leaf": LEAVES}
CHECKS = {"nest": ["resets", "facing", "occupants"],
          "button": ["turns", "mounted_and_pressed", "releases"],
          "leaf": ["resets", "distance_and_water", "leaf_updates", "water_updates"]}
MAPS = ("WORLD_SURFACE", "OCEAN_FLOOR", "MOTION_BLOCKING", "MOTION_BLOCKING_NO_LEAVES")


def template(edited, case):
    def state(name):
        return n.Compound(Name=n.String("minecraft:" + name))

    sections = n.List[n.Compound]()
    for y in range(-4, 20):
        entry = state("stone" if y < 4 else "air")
        section = n.Compound(Y=n.Byte(y), block_states=n.Compound(palette=n.List([entry])))
        sections.append(section)
    # One block at (1, 64, 0) on a stone floor.
    top = sections[8]
    if case == "leaf":
        block = state("oak_leaves")
        block["Properties"] = n.Compound(distance=n.String("4"), waterlogged=n.String("true"),
                                         persistent=n.String("false" if edited else "true"))
    elif case == "button":
        block = state("oak_button" if edited else "stone_button")
        block["Properties"] = n.Compound(face=n.String("floor"), powered=n.String("true"),
                                         facing=n.String("west" if edited else "east"))
    else:
        block = state("bee_nest")
        block["Properties"] = n.Compound(honey_level=n.String("0" if edited else "5"),
                                         facing=n.String("east"))
    top["block_states"]["palette"].append(block)
    top["block_states"]["data"] = n.LongArray([16] + [0] * 255)
    light = {"leaf": -17, "button": -1, "nest": 15}
    top["SkyLight"] = n.ByteArray([light[case]] + [-1] * 2047)
    top["BlockLight"] = n.ByteArray([0] * 2048)
    words = [0] * 37
    for i in range(256):
        words[i // 7] |= (129 if i == 1 else 128) << (9 * (i % 7))
    maps = n.Compound()
    for key in MAPS:
        # In 1.20.1 buttons affect only the surface. Wet leaves contribute
        # to every height except the map that excludes foliage.
        column = words.copy()
        if ((case == "button" and key != "WORLD_SURFACE")
                or (case == "leaf" and key == "MOTION_BLOCKING_NO_LEAVES")):
            column[0] -= 1 << 9
        maps[key] = n.LongArray(column)
    chunk = n.File(dict(DataVersion=n.Int(3465), Status=n.String("minecraft:full"),
                        yPos=n.Int(-4), sections=sections, isLightOn=n.Byte(1), Heightmaps=maps))
    if case != "nest":
        tick = n.Compound(i=block["Name"], y=n.Int(64), t=n.Int(1 if case == "leaf" else 13), p=n.Int(-1))
        chunk["block_ticks"] = n.List([tick])
        if case == "leaf":
            flow = n.Compound(i=n.String("minecraft:water"), y=n.Int(64), t=n.Int(5), p=n.Int(0))
            chunk["fluid_ticks"] = n.List([flow])
    else:
        chunk["block_entities"] = n.List([entity(3465, (1, 64, 0), "bee_nest")])
    return chunk


def place(chunk, slot):
    x, z = slot % 32, slot // 32
    chunk.update(xPos=n.Int(x), zPos=n.Int(z))
    if "block_ticks" in chunk:
        for key in ("block_ticks", "fluid_ticks"):
            for tick in chunk.get(key, ()):
                tick.update(x=n.Int(x * 16 + 1), z=n.Int(z * 16))
        return
    tile = chunk["block_entities"][0]
    tile.update(x=n.Int(x * 16 + 1), z=n.Int(z * 16))
    tile["Bees"][0]["TicksInHive"] = n.Int(slot)


def fixture(path, case):
    chunk = template(False, case)
    data = bytearray(8192)
    for slot in range(1024):
        place(chunk, slot)
        append(data, slot, chunk)
    path.parent.mkdir(parents=True)
    path.write_bytes(data)


def check(path, strict, case):
    expected = template(True, case)
    sample = expected["sections"][8]
    record = "block_entities" if case == "nest" else "block_ticks"
    count = kept = matching = flows = lighting = heights = 0
    for slot, stamp, raw in records(path):
        assert slot == count
        count += 1
        place(expected, slot)
        chunk = parse(raw)
        assert (chunk["xPos"], chunk["zPos"]) == (slot % 32, slot // 32)
        section, = (s for s in chunk["sections"] if s["Y"] == 4)
        blocks = section["block_states"]
        block = blocks["palette"][(int(blocks["data"][0]) >> 4) & 15]
        if case == "leaf":
            assert block["Name"] == "minecraft:oak_leaves" and block["Properties"]["persistent"] == "false"
            kept += block["Properties"].get("distance") == "4" and block["Properties"].get("waterlogged") == "true"
            flows += canonical(chunk.get("fluid_ticks")) == canonical(expected["fluid_ticks"])
        elif case == "button":
            assert block["Name"] == "minecraft:oak_button" and block["Properties"]["facing"] == "west"
            kept += block["Properties"].get("face") == "floor" and block["Properties"].get("powered") == "true"
        else:
            assert block["Name"] == "minecraft:bee_nest" and block["Properties"]["honey_level"] == "0"
            kept += block["Properties"].get("facing") == "east"
        matching += canonical(chunk.get(record)) == canonical(expected[record])
        heights += canonical(chunk.get("Heightmaps")) == canonical(expected["Heightmaps"])
        lighting += chunk.get("isLightOn") == 1 and all(
            canonical(section.get(k)) == canonical(sample[k]) for k in ("SkyLight", "BlockLight"))
        if strict:
            assert int.from_bytes(stamp, "big") == 1700000000
            assert canonical(chunk) == canonical(expected), slot
    assert count == 1024
    if case == "leaf":
        return count, kept, matching, flows, lighting, heights
    return count, kept, matching, lighting, heights


def trial(root, source, command, label, revision, case):
    with TemporaryDirectory(dir=root) as folder:
        work = Path(folder)
        world = work / "input"
        (world / REGION).parent.mkdir(parents=True)
        shutil.copyfile(source, world / REGION)
        cmd = [*command, "-m", "change", "-w", world, "--process-threads", "1",
               "--write-threads", "1", "--fields", FIELDS[case]]
        dest = world if label == "java" else work / "output"
        if dest != world:
            cmd.extend(["-o", dest])
        ms, peak = timed(cmd, work, timeout=240)
        if dest != world:
            assert digest(world / REGION) == revision
        counts = check(dest / REGION, label == "rust", case)
        assert digest(source) == revision
        return round(ms, 3), round(peak, 3) if peak is not None else None, *counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("previous", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("csv", type=Path)
    kind = parser.add_mutually_exclusive_group()
    kind.add_argument("--buttons", dest="case", action="store_const", const="button",
                      help="Rotate pressed floor buttons and change material")
    kind.add_argument("--leaves", dest="case", action="store_const", const="leaf",
                      help="Clear persistence on wet oak leaves with pending block and fluid updates")
    parser.set_defaults(case="nest")
    args = parser.parse_args()
    if not __debug__ or digest(args.jar).hex() != JAVA_SHA256:
        parser.error("Enable assertions and supply the original MCA Selector 2.9 JAR")
    commands = {"previous": [args.previous.resolve(strict=True)],
                "rust": [args.cli.resolve(strict=True)],
                "java": [java_runtime(), "-Djava.awt.headless=true", "-Xmx1g", "-jar", args.jar.resolve()]}
    times = {k: [] for k in commands}
    with TemporaryDirectory(prefix="storage-settings-") as folder:
        root = Path(folder)
        source = root / "original" / REGION
        fixture(source, args.case)
        revision = digest(source)
        with args.csv.open("x", encoding="utf8", newline="") as stream:
            out = csv.writer(stream)
            checks = CHECKS[args.case]
            out.writerow(["round", "order", "engine", "ms", "peak_MiB", *checks, "lighting", "heightmaps"])
            for turn, order in enumerate([tuple(commands), *permutations(commands)]):
                for i, name in enumerate(order):
                    result = trial(root, source, commands[name], name, revision, args.case)
                    out.writerow([turn, i, name, *result])
                    stream.flush()
                    print(turn, name, *result, flush=True)
                    if turn:
                        times[name].append(result[0])
    for name, values in times.items():
        print(name, f"{median(values):.2f} ms")


if __name__ == "__main__":
    main()
