"""Time offset imports and verify entity positions independently of both editors.

All worlds are generated under a temporary directory. Requires Python 3.10+,
nbtlib, NumPy and an original MCA Selector 2.9 JAR. Peak memory is Windows-only.
"""
import argparse
import csv
import itertools
from pathlib import Path
from statistics import median
import struct
from tempfile import TemporaryDirectory

import nbtlib as nbt

from benchmark_import import digest, java_runtime
from benchmark_layer_edits import timed
from benchmark_materials import JAVA_SHA256
from benchmark_scripts import snapshot
from benchmark_sites import append
from validate_anvil import parse, records
from validate_scripts import canonical
from validate_transfers import terrain


LAYERS = ("region", "entities")
MARKER = Path("region/r.111.111.mca")


def payload(layer, slot, x, z, mixed):
    """Derive moving fields from the destination and fixed fields from the source slot."""
    px, pz = 16 * x + 6, 16 * z + 7
    ox, oz = 16 * (slot % 32) + 6, 16 * (slot // 32) + 7

    def triple(prefix="", a=px, b=pz):
        return {prefix + key: nbt.Int(value) for key, value in zip("XYZ", (a, 71, b), strict=True)}

    def anchor():
        return nbt.Compound(triple())

    def fixed():
        return nbt.Compound(triple("", ox, oz))

    def mob(name, **fields):
        name = name if ":" in name else "minecraft:" + name
        return nbt.Compound(id=nbt.String(name), Pos=nbt.List[nbt.Double]([px + .25, 71., pz + .75]),
                            Leash=anchor(), origin_slot=nbt.Short(slot), **fields)

    if layer == "region":
        doc = terrain(x, z)
        tiles = [nbt.Compound(id=nbt.String("minecraft:end_gateway"), x=nbt.Int(px), y=nbt.Int(71),
                              z=nbt.Int(pz), ExitPortal=anchor())]
        if mixed:
            bees = nbt.List([nbt.Compound(EntityData=nbt.Compound(FlowerPos=anchor())),
                             nbt.Compound(EntityData=nbt.Compound(id=nbt.String("mod:bee"), HivePos=fixed()))])
            tiles.extend([
                nbt.Compound(id=nbt.String("custom:end_gateway"), x=nbt.Int(px + 1), y=nbt.Int(71),
                             z=nbt.Int(pz), ExitPortal=fixed(), exit_portal=nbt.IntArray([ox, 71, oz])),
                nbt.Compound(id=nbt.String("minecraft:beehive"), x=nbt.Int(px + 2), y=nbt.Int(71),
                             z=nbt.Int(pz), Bees=bees),
            ])
        doc["block_entities"] = nbt.List(tiles)
        return doc

    actors = [
        mob("phantom", **triple("A")), mob("painting", **triple("Tile")), mob("vex", **triple("Bound")),
        mob("turtle", **triple("HomePos"), **triple("TravelPos")), mob("wandering_trader", WanderTarget=anchor()),
        mob("pillager", PatrolTarget=anchor()), mob("end_crystal", BeamTarget=anchor()),
        mob("villager", **triple("Sleeping")),
    ]
    if mixed:
        actors.extend([
            mob("demo:phantom", **triple("A", ox, oz), anchor_pos=nbt.IntArray([ox, 71, oz])),
            mob("demo:painting", **triple("Tile", ox, oz), block_pos=nbt.IntArray([ox, 71, oz])),
            mob("bee", FlowerPos=anchor(), HivePos=anchor()), mob("demo:bee", FlowerPos=fixed(), HivePos=fixed()),
            mob("pig", WanderTarget=fixed(), PatrolTarget=fixed(), **triple("A", ox, oz), **triple("Sleeping")),
            mob("custom:turtle", **triple("TravelPos", ox, oz), **triple("HomePos", ox, oz)),
        ])
    return nbt.File(dict(DataVersion=nbt.Int(3465), Position=nbt.IntArray([x, z]), Entities=nbt.List(actors)))


def fixture(src, mixed):
    for layer in LAYERS:
        data = bytearray(8192)
        for slot in range(1024):
            append(data, slot, payload(layer, slot, slot % 32, slot // 32, mixed))
            struct.pack_into(">I", data, 4096 + 4 * slot, 1700000000 + slot)
        (src / layer).mkdir(parents=True)
        (src / layer / "r.0.0.mca").write_bytes(data)
    return snapshot(src)


def verify(src, dst, verified, *, mixed, swap=False):
    name = "r.0.0.mca" if swap else "r.1.-1.mca"
    paths = {p.relative_to(dst) for p in dst.glob("*/*.mca")}
    assert paths - {MARKER} == {Path(layer) / name for layer in LAYERS}
    for layer in LAYERS:
        target = dst / layer / name
        key = layer, mixed, swap, digest(target)
        if key in verified:
            continue  # The complete file, including timestamps, already passed inspection.
        if swap:
            before = list(records(src / layer / name))
        for expected, (slot, stamp, raw) in zip(range(1024), records(target), strict=True):
            assert slot == expected
            old = {0: 1023, 1023: 0}.get(slot, slot) if swap else slot
            assert int.from_bytes(stamp, "big") == 1700000000 + old, (layer, slot)
            if swap and old == slot:
                assert before[slot] == (slot, stamp, raw)
                continue
            x, z = slot % 32, slot // 32
            if not swap:
                x, z = x + 32, z - 32
            assert canonical(parse(raw)) == canonical(payload(layer, old, x, z, mixed)), (layer, slot)
        verified.add(key)


def run(folder, src, scope, program, command, verified, *, mixed):
    with TemporaryDirectory(dir=folder) as tmp:
        base = Path(tmp) / "base"
        for layer in LAYERS:
            (base / layer).mkdir(parents=True)
        (base / MARKER).write_bytes(bytes(8192))
        before = snapshot(base)
        dst = base if program == "Java" else Path(tmp) / "copy"
        args = [*command, "-m", "import", "-w", base, "--source-world", src, "--source-selection", scope,
                "--x-offset", "32", "--z-offset", "-32", "--process-threads", "4", "--write-threads", "1"]
        if dst != base:
            args += ["-o", dst]
        elapsed, peak = timed(args, Path(tmp))
        verify(src, dst, verified, mixed=mixed)
        if dst != base:
            assert snapshot(base) == before
        return elapsed, peak


def check_custom_tags(folder, rust, scope):
    src, swapped = folder / "mixed", folder / "swapped"
    before = fixture(src, True)
    pair = folder / "pair.csv"
    pair.write_text("0;0;0;0\n0;0;31;31\n", encoding="ascii")
    timed([*rust, "-m", "swap", "-w", src, "-s", pair, "-o", swapped], folder)
    verify(src, swapped, set(), mixed=True, swap=True)
    assert snapshot(src) == before
    run(folder, src, scope, "Rust", rust, set(), mixed=True)
    assert snapshot(src) == before
    print("Verified mixed imports and swaps with 14,336 entities and 3,072 block entities")


def main():
    if not __debug__:
        raise RuntimeError("Enable assertions")
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("rust", "jar", "report"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--previous", type=Path)
    parser.add_argument("--runs", type=int, default=6)
    args = parser.parse_args()
    if args.runs < 0 or args.report.exists():
        parser.error("Use a nonnegative run count and a new report path")
    if digest(args.jar).hex() != JAVA_SHA256:
        parser.error("Expected the MCA Selector 2.9 release JAR")
    commands = {"Rust": [args.rust.resolve(strict=True)],
                "Java": [java_runtime(), "-Xmx1g", "-jar", args.jar.resolve()]}
    if args.previous:
        commands["Previous"] = [args.previous.resolve(strict=True)]
    orders = list(itertools.permutations(commands))
    with TemporaryDirectory(prefix="mca-positions-") as tmp:
        folder = Path(tmp)
        scope = folder / "selection.csv"
        scope.write_text("0;0\n", encoding="ascii")
        check_custom_tags(folder, commands["Rust"], scope)
        src = folder / "common"
        before = fixture(src, False)
        verified = set()
        times = {name: [] for name in commands}
        with args.report.open("x", encoding="ascii", newline="") as report:
            writer = csv.writer(report)
            writer.writerow(["Round", "Program", "Milliseconds", "PeakMiB"])
            for turn in range(args.runs + 1):
                for name in orders[(turn - 1) % len(orders)]:
                    elapsed, peak = run(folder, src, scope, name, commands[name], verified, mixed=False)
                    assert snapshot(src) == before
                    writer.writerow([turn, name, elapsed, peak])
                    report.flush()
                    print(turn, name, round(elapsed, 2), "ms", flush=True)
                    if turn:
                        times[name].append(elapsed)
        for name, values in times.items():
            if values:
                print(name, "median", round(median(values), 2), "ms")
        print("Verified every import of 8,192 entities and 1,024 gateways with unchanged sources")


if __name__ == "__main__":
    main()
