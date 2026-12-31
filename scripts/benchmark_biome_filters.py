"""Compare biome, block, structure, entity and metadata filters on identical synthetic region files.

All selections are checked against the fixture coordinates. Only temporary
copies are read by the editors. Rust-only checks cover
pending biome upgrades, exact biome comparisons and structure starts.
"""
import argparse
from collections import Counter
from contextlib import nullcontext
import csv
import io
from itertools import permutations
import os
from pathlib import Path
from statistics import median
import struct
import subprocess
from tempfile import TemporaryDirectory
import zlib

import nbtlib as nbt

from benchmark_import import digest, java_runtime
from benchmark_layer_edits import timed
from benchmark_sites import append
from validate_layer_filters import coordinates
from verify_optional import JAVA_SHA256


BIOME = "Biome contains forest"
BOTH = BIOME + ' AND Palette contains "gold_block"'
CASES = {"columns": (1343, BIOME), "cells": (2730, BIOME), "names": (3465, BIOME),
         "combined": (3465, BOTH), "pending": (5141, BOTH)}


# Each 1.17 grid contains 1024 cells. In even columns only the last
# cell is forest, so both queries check every cell and select the same set.
NUMERIC_BIOMES = {
    "quoted": (2730, 'Biome contains "\'4\'"'),
    "numeric-exact": (2730, 'Biome != "\'1\'"'),
}


# Each named palette has eight blocks. In one quarter of the chunks, section
# 14 replaces coal ore with gold. The whole column then contains nine.
COMMON = "stone,dirt,gravel,cobblestone,air,sand,bedrock"
HAS_GOLD = f'Palette contains "{COMMON},coal_ore,gold_block"'
NO_GOLD = f'Palette = "{COMMON},coal_ore"'
BLOCK_CASES = {
    "legacy-combined": (1343, BOTH),
    "classic": (2730, NO_GOLD),
    "block-all": (3465, HAS_GOLD),
    "block-exact": (3465, NO_GOLD),
    "combined": (3465, BOTH),
    "pending": (5141, BOTH),
}


# In the membership fixture, granite replaces one stone at an odd index
# in section 13 for even X. Gold appears in section 14 when Z % 4 == 1.
MEMBERSHIP = {
    "single": (1343, 'Palette contains "gold_block"'),
    "pair": (1343, 'Palette contains "stone,gold_block"'),
    "variants": (1343, 'Palette contains "stone,granite"'),
    "branches": (1343, 'Palette contains granite OR Palette contains "gold_block"'),
}


# A vertical slice with 24 different section biomes. Odd columns lack forest.
SET_NAMES = ("ocean plains desert taiga swamp river frozen_ocean frozen_river mushroom_fields beach "
             "jungle deep_ocean snowy_beach birch_forest dark_forest snowy_taiga savanna savanna_plateau "
             "badlands warm_ocean lukewarm_ocean cold_ocean deep_lukewarm_ocean forest").split()
SET_IDS = "0,1,2,5,6,7,10,11,14,16,21,24,26,27,29,30,35,36,37,44,45,46,48,4"
SET_CASES = {
    "set-names": (3465, 'Biome contains "' + ",".join(SET_NAMES) + '"'),
    "set-ids": (3465, f'Biome contains "{SET_IDS}"'),
    # In this format both 4 and 18 refer to forest.
    "set-exact": (3465, f'Biome = "{SET_IDS},18"'),
}


FOOTPRINT = "Structures contains mineshaft"
START = "StructureStarts contains stronghold"
BOTH_STRUCTURES = f"{FOOTPRINT} AND {START}"
STRUCTURE_CASES = {
    f"{era}-{case}": (version, query)
    for era, version in [("legacy", 2730), ("modern", 3465)]
    for case, query in [("references", FOOTPRINT), ("starts", START), ("both", BOTH_STRUCTURES)]
}


ACTIVITY = "InhabitedTime < 1200"
METADATA_CASES = {
    "metadata-level": (2730, ACTIVITY + " AND Status = full"),
    "metadata-root": (3465, ACTIVITY + " AND Status = full"),
    "metadata-pending": (5141, ACTIVITY),
}


# All section lists precede the scalar tags on this 1.20.1 fixture.
# Full status admits every chunk, activity admits half, empty admits none.
GOLD = 'Palette contains "gold_block"'
COMBINED_CASES = {
    "status-gold": (3465, f"Status = full AND {GOLD}"),
    "activity-gold": (3465, f"{ACTIVITY} AND {GOLD}"),
    "reject-gold": (3465, f"Status = empty AND {GOLD}"),
}


ENTITY_NAMES = 'Entities contains "pig,cow"'
ENTITY_CASES = {
    f"{era}-{case}": (version, query)
    for era, version in [("embedded", 2586), ("separate", 3465)]
    for case, query in [("counts", "#Entities >= 64"), ("names", ENTITY_NAMES)]
}


def generate_entities(world, version, side):
    # Even columns have 64 mobs, odd columns 63. Every chunk also has a
    # passenger cow that must never count as a top-level mob or name.
    separate = version >= 2681
    layers = ("region", "entities") if separate else ("region",)
    for layer in layers:
        (world / layer).mkdir(parents=True)
    for rx in range(-(side // 2), side - side // 2):
        for rz in range(side):
            files = {layer: bytearray(8192) for layer in layers}
            for slot in range(1024):
                x, z = rx * 32 + slot % 32, rz * 32 + slot // 32
                mobs = nbt.List[nbt.Compound]()
                for i in range(64 - x % 2):
                    mob = nbt.Compound(
                        Pos=nbt.List[nbt.Double]([16 * x + i % 8 + .5, 70., 16 * z + i // 8 + .5]),
                        Motion=nbt.List[nbt.Double]([0., -.0784, 0.]),
                        Rotation=nbt.List[nbt.Float]([i * 3., 0.]),
                        UUID=nbt.IntArray([1, x, z, i]),
                        Health=nbt.Float(10.), Air=nbt.Short(300), OnGround=nbt.Byte(1),
                        id=nbt.String("minecraft:sheep" if i % 8 == 0 else "minecraft:pig"))
                    mobs.append(mob)
                mobs[0]["Passengers"] = nbt.List([nbt.Compound(id=nbt.String("minecraft:cow"))])
                if z % 4 == 1:
                    mobs[-1]["id"] = nbt.String("minecraft:cow")
                body = nbt.Compound(xPos=nbt.Int(x), zPos=nbt.Int(z), Status=nbt.String("full"))
                if separate:
                    body.update(yPos=nbt.Int(-4), sections=nbt.List[nbt.Compound]([]))
                    live = nbt.File(dict(DataVersion=nbt.Int(version), Position=nbt.IntArray([x, z]),
                                         Entities=mobs))
                    append(files["entities"], slot, live)
                else:
                    body.update(Sections=nbt.List[nbt.Compound]([]), Entities=mobs)
                    body = nbt.Compound(Level=body)
                body["DataVersion"] = nbt.Int(version)
                append(files["region"], slot, nbt.File(body))
            for layer, data in files.items():
                (world / layer / f"r.{rx}.{rz}.mca").write_bytes(data)


def structure_tables(version, footprint, start):
    # Keep empty reference lists, inactive starts and an unrelated mod
    # structure. A legacy start uses its ID and a modern start uses its key.
    old = version < 2834
    refs = nbt.Compound({"Mineshaft" if old else "minecraft:mineshaft":
                         nbt.LongArray([0, -1] if footprint else []),
                         "mod:ruin": nbt.LongArray([1])})
    for name in ("igloo", "fortress", "monument", "mansion", "village", "buried_treasure"):
        refs[name if old else "minecraft:" + name] = nbt.LongArray([])
    starts = nbt.Compound({"mod:ruin": nbt.Compound(id=nbt.String("INVALID"))})
    key, label = ("old_slot", "Stronghold") if old else ("minecraft:stronghold", "mod:generator")
    entry = nbt.Compound(id=nbt.String(label if start else "INVALID"))
    if start:
        entry["Children"] = nbt.List([nbt.Compound(BB=nbt.IntArray([0, 0, i, 15, 20, i + 1]))
                                      for i in range(16)])
    starts[key] = entry
    return nbt.Compound({"References": refs, "Starts" if old else "starts": starts})


def biome(name):
    return nbt.Compound(palette=nbt.List([nbt.String("minecraft:" + name)]))


# Include simple and multi-property states in the two classic metadata cases.
# Rotating the palette and the indices together leaves these blocks unchanged.
METADATA_STATES = {
    "stone": ("oak_log", {"axis": "y"}),
    "dirt": ("grass_block", {"snowy": "false"}),
    "gravel": ("water", {"level": "0"}),
    "sand": ("oak_stairs", {"facing": "north", "half": "bottom", "shape": "straight", "waterlogged": "false"}),
}


def metadata_state(block):
    if block not in METADATA_STATES:
        return nbt.Compound(Name=nbt.String("minecraft:" + block))
    name, properties = METADATA_STATES[block]
    return nbt.Compound(Name=nbt.String("minecraft:" + name),
                        Properties=nbt.Compound({k: nbt.String(v) for k, v in properties.items()}))


def template(version, forest, gold, sets=False, vary=False, membership=False, structures=False, activity=False):
    """Save the decisive names near the end and status after sections."""
    rows = nbt.List[nbt.Compound]()
    for y in range(-4 if version >= 2834 else 0, 20 if version >= 2834 else 16):
        row = nbt.Compound(Y=nbt.Byte(y))
        if version < 1451:
            # Include one late gold block in the same chunks as the named
            # palettes. Neither condition alone identifies the right rows.
            blocks = [1] * 4096
            if gold and y == 14:
                blocks[-1] = 41
            metadata = [0] * 2048
            if membership and forest and y == 13:
                metadata[-1] = 0x10
            row.update(Blocks=nbt.ByteArray(blocks), Data=nbt.ByteArray(metadata))
        else:
            ids = ["stone", "dirt", "gravel", "cobblestone", "air", "sand", "bedrock",
                   "gold_block" if gold and y == 14 else "coal_ore"]
            if vary:
                # Rotate both the palette and its indices. Neighboring lists
                # differ on disk, but every block stays in its original place.
                shift = y % len(ids)
                ids = ids[shift:] + ids[:shift]
                word = sum(((i - shift) % len(ids)) << (4 * i) for i in range(16))
            else:
                word = 0x7654321076543210
            if activity and version < 5009:
                palette = nbt.List([metadata_state(block) for block in ids])
            else:
                names = [nbt.String("minecraft:" + name) for name in ids]
                palette = nbt.List(names if version >= 5009 else [nbt.Compound(Name=s) for s in names])
            data = nbt.LongArray([word] * 256)
            if version < 2834:
                row.update(Palette=palette, BlockStates=data)
            else:
                row["block_states"] = nbt.Compound(palette=palette, data=data)
                if sets:
                    name = SET_NAMES[y + 4]
                    chosen = biome("plains" if name == "forest" and not forest else name)
                else:
                    chosen = biome("forest" if forest and y == 13 else "plains")
                if version >= 5116:
                    row["noise_biomes"] = chosen
                    row["biomes"] = biome("desert" if forest else "forest")
                else:
                    row["biomes"] = chosen
        rows.append(row)
    body = nbt.Compound(xPos=nbt.Int(0), zPos=nbt.Int(0))
    if structures:
        body["Structures" if version < 2834 else "structures"] = structure_tables(version, forest, gold)
    if version < 2834:
        values = [1] * (256 if version < 1451 else 1024)
        values[-1] = 4 if forest else 1
        body.update(Sections=rows, Status=nbt.String("full"),
                    Biomes=nbt.ByteArray(values) if version < 1451 else nbt.IntArray(values))
    else:
        body.update(sections=rows, yPos=nbt.Int(-4))
        if version >= 5116:
            body["status"] = nbt.String("minecraft:noise_biomes")
        else:
            body["Status"] = nbt.String("minecraft:full")
    if activity:
        # The forest fixture marks even X. Keep both filter fields after the section list.
        body["InhabitedTime"] = nbt.Long(42 if forest else 2400)
    if version < 2834:
        body = nbt.Compound(Level=body)
    body["DataVersion"] = nbt.Int(version)
    stream = io.BytesIO()
    nbt.File(body).write(stream)
    data = bytearray(stream.getvalue())
    fields = b"\x03\x00\x04xPos", b"\x03\x00\x04zPos"
    assert all(data.count(key) == 1 for key in fields)
    x, z = (data.index(key) + len(key) for key in fields)
    return data, x, z


def generate(world, version, side, sets=False, vary=False, membership=False, structures=False, activity=False):
    region = world / "region"
    region.mkdir(parents=True)
    layouts = {(f, g): template(version, f, g, sets, vary, membership, structures, activity)
               for f in (True, False) for g in (True, False)}
    for rx in range(-(side // 2), side - side // 2):
        for rz in range(side):
            data = bytearray(8192)
            for slot in range(1024):
                x, z = rx * 32 + slot % 32, rz * 32 + slot // 32
                raw, px, pz = layouts[x % 2 == 0, z % 4 == 1]
                struct.pack_into(">i", raw, px, x)
                struct.pack_into(">i", raw, pz, z)
                payload = b"\x02" + zlib.compress(raw, level=1)
                assert len(payload) + 4 <= 4096
                struct.pack_into(">I", data, slot * 4, (slot + 2) * 256 + 1)
                struct.pack_into(">I", data, 4096 + slot * 4, 1700000000)
                data.extend((struct.pack(">I", len(payload)) + payload).ljust(4096, b"\0"))
            (region / f"r.{rx}.{rz}.mca").write_bytes(data)


def run_case(root, programs, case, query, side, threads, writer, rounds):
    world = root / "source"

    def inputs():
        return {p: (p.stat().st_mtime_ns, digest(p)) for p in world.rglob("*") if p.is_file()}

    files = inputs()
    assert sum(p.parent.name == "region" for p in files) == side * side
    assert len(files) == side * side * (2 if case.startswith("separate-") else 1)
    start = -32 * (side // 2)

    def matches(x, z):
        even, gold = x % 2 == 0, z % 4 == 1
        if case == "reject-gold":
            return False
        if case == "status-gold":
            return gold
        if case == "activity-gold":
            return even and gold
        if case == "branches":
            return even or gold
        if case in ("single", "pair") or query in (HAS_GOLD, START, ENTITY_NAMES):
            return gold
        if query == NO_GOLD:
            return not gold
        if query in (BOTH, BOTH_STRUCTURES):
            return even and gold
        return even

    expected = {(x, z) for x in range(start, start + 32 * side)
                for z in range(32 * side) if matches(x, z)}
    samples = {key: [] for key in programs}
    orders = list(permutations(programs))
    for turn in range(rounds + 1 if writer else 1):
        order = orders[(turn - 1) % len(orders)] if turn else tuple(programs)
        for position, name in enumerate(order):
            output = root / f"{case}-{turn}-{name}.csv"
            command = [*programs[name], "-m", "select", "-w", world, "-q", query,
                       "--process-threads", str(threads), "--write-threads", "1", "-o", output]
            if case in METADATA_CASES or case in COMBINED_CASES:
                # Each launch gets an empty application cache, including the warmup.
                profile = output.with_suffix("")
                profile.mkdir()
                home = str(profile)
                env = dict(os.environ, LOCALAPPDATA=home, APPDATA=home, HOME=home, TMP=home, TEMP=home,
                           XDG_CACHE_HOME=home, XDG_CONFIG_HOME=home, XDG_DATA_HOME=home,
                           RAYON_NUM_THREADS=str(threads))
                if name == "java":
                    command[1:1] = [f"-Duser.home={home}", f"-DlogDir={home}"]
                ms, peak = timed(command, profile, env=env, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            else:
                ms, peak = timed(command, root, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
            assert output.is_file(), (case, name, "missing selection", query)
            selected = coordinates(output)
            if selected != expected:
                missing = Counter((x // 32, z // 32) for x, z in expected - selected)
                raise AssertionError((case, name, turn, threads, len(selected), len(expected),
                                      "missing by region", missing.most_common(8),
                                      "extra", len(selected - expected)))
            if turn:
                samples[name].append(ms)
                writer.writerow([case, turn, position, name, side * side * 1024,
                                 len(selected), round(ms, 3), peak])
    assert files == inputs(), f"{case}: input file, timestamp or contents changed"
    print(f"{case}, {len(expected)} selected, all coordinates and inputs verified")
    if writer:
        for name, times in samples.items():
            print(f"  {name} median {median(times):.2f} ms")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path)
    parser.add_argument("cli", type=Path)
    parser.add_argument("jar", type=Path, nargs="?", help="Include Java 2.9 in compatible cases")
    # Java 2.9 predates the concurrent selection merge fix in Querz/mcaselector#636.
    parser.add_argument("--threads", type=int, default=1, help="Processing threads per editor")
    parser.add_argument("--side", type=int, default=1, help="Regions along each axis")
    parser.add_argument("--rounds", type=int, default=6,
                        help="Timed rounds with --csv, in multiples of six for balanced launch order")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--sets", action="store_true", help="Exercise 24-biome lists and merged numeric IDs")
    mode.add_argument("--numeric-biomes", action="store_true",
                      help="Scan 1.17 integer grids for one quoted ID and check exact inequality (Rust only)")
    mode.add_argument("--combined", action="store_true", help="Check metadata and block palettes with fresh caches")
    mode.add_argument("--metadata", action="store_true", help="Time late activity and status fields with fresh caches")
    mode.add_argument("--entities", action="store_true", help="Check embedded and separate entity lists")
    mode.add_argument("--structures", action="store_true", help="Check structure references and starts")
    mode.add_argument("--blocks", action="store_true", help="Check exact and combined block filters")
    mode.add_argument("--legacy-membership", action="store_true",
                      help="Check numeric IDs, shared metadata and separate OR branches on 1.12 terrain")
    parser.add_argument("--vary-palettes", action="store_true", help="Rotate block order for every section")
    parser.add_argument("--csv", type=Path, help="Save timings after a warmup (six rounds by default)")
    parser.add_argument("--javafx", help="JavaFX module path")
    args = parser.parse_args()
    if not __debug__ or not 1 <= args.side <= 32:
        parser.error("Enable assertions and choose a side between 1 and 32")
    if not 1 <= args.threads <= 64:
        parser.error("Choose between 1 and 64 processing threads")
    if args.rounds < 6 or args.rounds % 6 or (args.rounds != 6 and not args.csv):
        parser.error("Use --rounds with --csv and choose a positive multiple of six")
    if args.jar and digest(args.jar).hex() != JAVA_SHA256:
        parser.error("Expected the pinned Java 2.9 JAR")
    rust = {"previous": [args.previous.resolve(strict=True)], "rust": [args.cli.resolve(strict=True)]}
    programs = dict(rust)
    if args.jar:
        java = [java_runtime(), "-Djava.awt.headless=true", "-XX:ActiveProcessorCount=4", "-Xmx1g"]
        if args.javafx:
            java.extend(["--module-path", args.javafx, "--add-modules", "javafx.controls,javafx.swing"])
        java.extend(["-jar", args.jar.resolve()])
        programs["java"] = java
    with args.csv.open("x", newline="") if args.csv else nullcontext() as out:
        writer = csv.writer(out) if out else None
        if writer:
            writer.writerow(["case", "round", "position", "program", "chunks", "selected", "ms", "peak_mib"])
        cases = BLOCK_CASES if args.blocks else SET_CASES if args.sets else CASES
        if args.legacy_membership:
            cases = MEMBERSHIP
        elif args.numeric_biomes:
            cases = NUMERIC_BIOMES
        elif args.combined:
            cases = COMBINED_CASES
        elif args.metadata:
            cases = METADATA_CASES
        elif args.structures:
            cases = STRUCTURE_CASES
        elif args.entities:
            cases = ENTITY_CASES
        for version in sorted({v for v, _ in cases.values()}):
            with TemporaryDirectory(prefix="mca-filter-") as temp:
                root = Path(temp)
                if args.entities:
                    generate_entities(root / "source", version, args.side)
                else:
                    generate(root / "source", version, args.side, args.sets, args.vary_palettes,
                             args.legacy_membership, args.structures, activity=args.metadata or args.combined)
                for case, (target, query) in cases.items():
                    if version == target:
                        rust_only = (version >= 5116 or case in ("set-exact", "numeric-exact")
                                     or "StructureStarts" in query)
                        selected = rust if rust_only else programs
                        run_case(root, selected, case, query, args.side, args.threads, writer, args.rounds)


if __name__ == "__main__":
    main()
