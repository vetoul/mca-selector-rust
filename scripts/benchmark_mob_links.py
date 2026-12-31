"""Time zero-offset imports and check all mob identities and links.

Use Python 3.10+, nbtlib 2.0.4, NumPy and a trusted MCA Selector 2.9 JAR.
With --terrain, synthesize one region using the pinned rust-anvil terrain
from validate_rust_anvil. Use --passengers for one region with inventory data.
Otherwise create four small regions from scratch.
All imports use temporary directories. Only the report is retained.
"""
import argparse
import csv
import hashlib
import io
import itertools
from pathlib import Path
from statistics import median
import struct
from tempfile import TemporaryDirectory
import zlib

import nbtlib as nbt

from benchmark_import import java_runtime
from benchmark_layer_edits import timed
from benchmark_materials import JAVA_SHA256
from validate_anvil import records, parse
from validate_rust_anvil import SAMPLES
from validate_scripts import canonical


def uid(kind, x, z):
    return nbt.IntArray([kind, x, -1234, z])


def neighbor(x, width):
    # Pair X=31 and 32, 63 and 64, and so on. Keep both outer edges inside.
    return x if x in (0, width - 1) else x + (1 if x % 2 else -1)


def chunk(layer, x, z, width, passengers=False):
    other = neighbor(x, width)
    px, pz = x * 16 + (15 if other > x else 0), z * 16 + 8
    home = other * 16 + (15 if other < x else 0)
    data = nbt.File({"DataVersion": nbt.Int(5141)})
    if layer == "region":
        heart = nbt.Compound(id=nbt.String("minecraft:creaking_heart"),
                             x=nbt.Int(px), y=nbt.Int(93), z=nbt.Int(pz), creaking=uid(1, other, z))
        conduit = nbt.Compound(id=nbt.String("minecraft:conduit"),
                               x=nbt.Int(px), y=nbt.Int(60), z=nbt.Int(pz), Target=uid(2, other, z))
        data.update(xPos=nbt.Int(x), zPos=nbt.Int(z), yPos=nbt.Int(-4), Status=nbt.String("minecraft:full"),
                    block_entities=nbt.List([heart, conduit]))
    else:
        def mob(kind, name, y):
            return nbt.Compound(id=nbt.String("minecraft:" + name), UUID=uid(kind, x, z),
                                 Pos=nbt.List[nbt.Double]([px + .5, y, pz + .5]),
                                 last_hurt_by_mob=uid(3 - kind, other, z),
                                 ticks_since_last_hurt_by_mob=nbt.Int(11), last_hurt_by_player=uid(3, x, z))
        actor, target = mob(1, "creaking", 93.), mob(2, "drowned", 60.)
        actor["home_pos"] = nbt.IntArray([home, 93, pz])
        if passengers:
            rider = mob(5, "villager", 95.)
            rider["last_hurt_by_mob"] = uid(2, other, z)
            # A nested UUID in an item is not a living entity or an owner.
            custom = nbt.Compound(UUID=uid(1, x, z), note=nbt.String("stock"))
            components = nbt.Compound({"minecraft:custom_data": custom})
            rider["Inventory"] = nbt.List([
                nbt.Compound(id=nbt.String("minecraft:bread"), count=nbt.Int(n), components=components)
                for n in range(1, 9)
            ])
            actor["Passengers"] = nbt.List([rider])
            target["last_hurt_by_mob"] = uid(5, other, z)
        data.update(Position=nbt.IntArray([x, z]), Entities=nbt.List([actor, target]))
    return data


def region_file(world, layer, rx, rz):
    return world / layer / f"r.{rx}.{rz}.mca"


def serialized(doc):
    buffer = io.BytesIO()
    doc.write(buffer)
    return buffer.getvalue()


def fixture(world, terrain, passengers=False):
    side = 1 if terrain or passengers else 2
    if terrain:
        path = terrain / "r.8.-9.mca"
        digest = next(d for x, z, _, _, d in SAMPLES if (x, z) == (8, -9))
        data = path.read_bytes()
        if hashlib.sha256(data).hexdigest() != digest:
            raise ValueError("Expected the pinned rust-anvil region at (8, -9)")
        sample = world.parent / "sample.mca"
        sample.write_bytes(data)
        terrain_rows = {i: row for i, _, row in records(sample)}
    for layer in ("region", "entities"):
        (world / layer).mkdir(parents=True)
        for rx, rz in itertools.product(range(side), repeat=2):
            raw = bytearray(8192)
            for i in range(1024):
                doc = chunk(layer, rx * 32 + i % 32, rz * 32 + i // 32, side * 32, passengers)
                if terrain and layer == "region":
                    base = parse(terrain_rows[i])
                    base.update(doc)
                    doc = base
                payload = b"\x02" + zlib.compress(serialized(doc))
                count = (4 + len(payload) + 4095) // 4096
                assert count < 256
                struct.pack_into(">I", raw, i * 4, (len(raw) // 4096 << 8) | count)
                struct.pack_into(">I", raw, i * 4 + 4096, 1700000000 + i)
                raw.extend((struct.pack(">I", len(payload)) + payload).ljust(count * 4096, b"\0"))
            region_file(world, layer, rx, rz).write_bytes(raw)
    return side


def snapshot(world):
    return {p: (p.stat().st_mtime_ns, hashlib.sha256(p.read_bytes()).digest())
            for p in world.rglob("*") if p.is_file()}


def check(src, out, side, required, passengers=False):
    linked = {1: 2, 2: 5 if passengers else 1, 3: 1, 4: 2, 5: 2}
    actors, targets, seen = {}, {}, set()
    for layer in ("entities", "region"):
        for rx, rz in itertools.product(range(side), repeat=2):
            rows = list(records(region_file(out, layer, rx, rz)))
            assert len(rows) == 1024
            source = records(region_file(src, layer, rx, rz))
            for (i, stamp, raw), (slot, _, original) in zip(rows, source, strict=True):
                assert i == slot
                x, z = rx * 32 + i % 32, rz * 32 + i // 32
                if required:
                    assert int.from_bytes(stamp, "big") == 1700000000 + i
                doc = parse(raw)
                if required:
                    assert serialized(doc) == zlib.decompress(raw[5:]), (layer, x, z)
                if layer == "entities":
                    first, second = doc["Entities"]
                    group = [(1, first), (2, second)]
                    if passengers:
                        rider, = first["Passengers"]
                        group.append((5, rider))
                    for k, mob in group:
                        new = mob["UUID"]
                        assert len(new) == 4 and tuple(new) not in seen
                        seen.add(tuple(new))
                        actors[k, x, z] = new
                        mob["UUID"] = uid(k, x, z)
                        targets[k, x, z] = mob["last_hurt_by_mob"]
                        mob["last_hurt_by_mob"] = uid(linked[k], neighbor(x, side * 32), z)
                else:
                    heart, conduit = doc["block_entities"]
                    for k, site, key in [(1, heart, "creaking"), (2, conduit, "Target")]:
                        targets[k + 2, x, z] = site[key]
                        site[key] = uid(k, neighbor(x, side * 32), z)
                # After restoring only the recognized ID fields, the new
                # writer must preserve even field order and empty list types.
                if required:
                    assert serialized(doc) == zlib.decompress(original[5:]), (layer, x, z)
                else:
                    assert canonical(doc) == canonical(parse(original)), (layer, x, z)
    original = {tuple(uid(k, x, z)) for k, x, z in actors}
    fresh = len(seen - original)
    successful = stale = 0
    for (kind, x, z), value in targets.items():
        target = (linked[kind], neighbor(x, side * 32), z)
        if tuple(value) == tuple(actors[target]):
            successful += 1
        else:
            assert tuple(value) == tuple(uid(*target))
            stale += 1
    assert len(targets) == side ** 2 * 1024 * (5 if passengers else 4)
    if required:
        assert fresh == len(actors) and not stale
    return fresh, successful, stale


def run(folder, src, scope, side, program, command, passengers=False):
    with TemporaryDirectory(dir=folder) as temp:
        path = Path(temp)
        dst = path / "base"
        (dst / "region").mkdir(parents=True)
        (dst / "entities").mkdir()
        region_file(dst, "region", 111, 111).write_bytes(bytes(8192))
        marker = snapshot(dst)
        target = dst if program == "Java" else path / "copy"
        cmd = [*command, "-m", "import", "-w", dst, "--source-world", src, "--source-selection", scope,
               "--process-threads", "1", "--write-threads", "1"]
        if target != dst:
            cmd += ["-o", target]
        elapsed, peak = timed(cmd, path)
        if target != dst:
            assert snapshot(dst) == marker
        return elapsed, peak, *check(src, target, side, program == "Rust", passengers)


def main():
    if not __debug__:
        raise RuntimeError("Enable assertions")
    parser = argparse.ArgumentParser(description=__doc__)
    for param in ("rust", "jar", "report"):
        parser.add_argument(param, type=Path)
    parser.add_argument("--previous", type=Path)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--passengers", action="store_true", help="Include a villager and its inventory per chunk")
    mode.add_argument("--terrain", type=Path, help="pinned rust-anvil assets directory")
    parser.add_argument("--runs", type=int, default=6)
    args = parser.parse_args()
    if args.runs < 0:
        parser.error("runs cannot be negative")
    if hashlib.sha256(args.jar.read_bytes()).hexdigest() != JAVA_SHA256:
        parser.error("Expected the original MCA Selector 2.9 release JAR")
    commands = {"Rust": [args.rust.resolve(strict=True)], "Java": [java_runtime(), "-jar", args.jar.resolve()]}
    if args.previous:
        commands["Previous"] = [args.previous.resolve(strict=True)]
    orders = list(itertools.permutations(commands))
    rows = []
    with TemporaryDirectory(prefix="mca-links-") as temp:
        folder = Path(temp)
        src = folder / "input"
        side = fixture(src, args.terrain, args.passengers)
        before = snapshot(src)
        scope = folder / "scope.csv"
        grid = itertools.product(range(side), repeat=2)
        scope.write_text("".join(f"{x};{z}\n" for x, z in grid), encoding="ascii")
        print("Generated", side ** 2 * 1024, "chunks with", 3 if args.passengers else 2, "mobs per chunk")
        with args.report.open("x", newline="", encoding="ascii") as f:
            writer = csv.writer(f)
            writer.writerow(["Round", "Program", "Milliseconds", "PeakMiB", "FreshIDs", "LinksToCopy", "StaleLinks"])
            for turn in range(args.runs + 1):
                for program in orders[(turn - 1) % len(orders)]:
                    result = run(folder, src, scope, side, program, commands[program], args.passengers)
                    row = [turn, program, *result]
                    rows.append(row)
                    print(*row, flush=True)
                    writer.writerow(row)
                    f.flush()
                    assert before == snapshot(src)
    if args.runs:
        for name in commands:
            times = [row[2] for row in rows if row[0] and row[1] == name]
            print(name, "median", round(median(times), 2), "ms")
    print("Verified", len(rows), "imports and unchanged source files")


if __name__ == "__main__":
    main()
