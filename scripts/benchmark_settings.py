"""Compare a honey edit in occupied nests with saved heightmaps and lighting.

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
FIELDS = """ReplaceBlocks="bee_nest={Name:'minecraft:bee_nest',Properties:{honey_level:'0'}}" """.strip()
MAPS = ("WORLD_SURFACE", "OCEAN_FLOOR", "MOTION_BLOCKING", "MOTION_BLOCKING_NO_LEAVES")


def template(honey):
    def state(name):
        return n.Compound(Name=n.String("minecraft:" + name))

    sections = n.List[n.Compound]()
    for y in range(-4, 20):
        entry = state("stone" if y < 4 else "air")
        section = n.Compound(Y=n.Byte(y), block_states=n.Compound(palette=n.List([entry])))
        sections.append(section)
    # One nest on top of the stone floor at local (1, 64, 0).
    top = sections[8]
    nest = state("bee_nest")
    nest["Properties"] = n.Compound(honey_level=n.String(honey), facing=n.String("east"))
    top["block_states"]["palette"].append(nest)
    top["block_states"]["data"] = n.LongArray([16] + [0] * 255)
    top["SkyLight"] = n.ByteArray([15] + [-1] * 2047)
    top["BlockLight"] = n.ByteArray([0] * 2048)
    words = [0] * 37
    for i in range(256):
        words[i // 7] |= (129 if i == 1 else 128) << (9 * (i % 7))
    maps = n.Compound({key: n.LongArray(words) for key in MAPS})
    tile = entity(3465, (1, 64, 0), "bee_nest")
    return n.File(dict(DataVersion=n.Int(3465), Status=n.String("minecraft:full"),
                       yPos=n.Int(-4), sections=sections, isLightOn=n.Byte(1),
                       Heightmaps=maps, block_entities=n.List([tile])))


def place(chunk, slot):
    x, z = slot % 32, slot // 32
    chunk.update(xPos=n.Int(x), zPos=n.Int(z))
    tile = chunk["block_entities"][0]
    tile.update(x=n.Int(x * 16 + 1), z=n.Int(z * 16))
    tile["Bees"][0]["TicksInHive"] = n.Int(slot)


def fixture(path):
    chunk = template("5")
    data = bytearray(8192)
    for slot in range(1024):
        place(chunk, slot)
        append(data, slot, chunk)
    path.parent.mkdir(parents=True)
    path.write_bytes(data)


def check(path, strict):
    expected = template("0")
    sample = expected["sections"][8]
    count = entrances = bees = lighting = heights = 0
    for slot, _, raw in records(path):
        assert slot == count
        count += 1
        place(expected, slot)
        chunk = parse(raw)
        assert (chunk["xPos"], chunk["zPos"]) == (slot % 32, slot // 32)
        section, = (s for s in chunk["sections"] if s["Y"] == 4)
        blocks = section["block_states"]
        nest = blocks["palette"][(int(blocks["data"][0]) >> 4) & 15]
        assert nest["Name"] == "minecraft:bee_nest" and nest["Properties"]["honey_level"] == "0"
        entrances += nest["Properties"].get("facing") == "east"
        bees += canonical(chunk.get("block_entities")) == canonical(expected["block_entities"])
        heights += canonical(chunk.get("Heightmaps")) == canonical(expected["Heightmaps"])
        lighting += chunk.get("isLightOn") == 1 and all(
            canonical(section.get(k)) == canonical(sample[k]) for k in ("SkyLight", "BlockLight"))
        if strict:
            assert canonical(chunk) == canonical(expected), slot
    assert count == 1024
    return count, entrances, bees, lighting, heights


def trial(root, source, command, label, revision):
    with TemporaryDirectory(dir=root) as folder:
        work = Path(folder)
        world = work / "input"
        (world / REGION).parent.mkdir(parents=True)
        shutil.copyfile(source, world / REGION)
        cmd = [*command, "-m", "change", "-w", world, "--process-threads", "1",
               "--write-threads", "1", "--fields", FIELDS]
        dest = world if label == "java" else work / "output"
        if dest != world:
            cmd.extend(["-o", dest])
        ms, peak = timed(cmd, work, timeout=240)
        if dest != world:
            assert digest(world / REGION) == revision
        counts = check(dest / REGION, label == "rust")
        assert digest(source) == revision
        return round(ms, 3), round(peak, 3) if peak is not None else None, *counts


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("previous", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("csv", type=Path)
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
        fixture(source)
        revision = digest(source)
        with args.csv.open("x", encoding="utf8", newline="") as stream:
            out = csv.writer(stream)
            out.writerow(["round", "order", "engine", "ms", "peak_MiB", "resets",
                          "facing", "occupants", "lighting", "heightmaps"])
            for turn, order in enumerate([tuple(commands), *permutations(commands)]):
                for i, name in enumerate(order):
                    result = trial(root, source, commands[name], name, revision)
                    out.writerow([turn, i, name, *result])
                    stream.flush()
                    print(turn, name, *result, flush=True)
                    if turn:
                        times[name].append(result[0])
    for name, values in times.items():
        print(name, f"{median(values):.2f} ms")


if __name__ == "__main__":
    main()
