"""Measure verified NBT writes on generated data or copies of the MCWorldLib sample.

Use a Windows release CLI, its predecessor and the original 2.9 JAR. Requires
Python 3.10+, nbtlib and NumPy. All decoding and comparisons run outside the timer.

For --mixed use fastanvil/resources/1.12.chunk from the pinned FastNBT checkout
in validate_versions.py. Compare --regions 16 --process-threads 1 with
--regions 16 --process-threads 4, using a new CSV for each run.
"""
import argparse
from collections import defaultdict
import csv
import os
import struct
from hashlib import sha1, sha256
from io import BytesIO
from itertools import permutations
from pathlib import Path
from statistics import median
from tempfile import TemporaryDirectory

import nbtlib as nbt
import numpy as np

from benchmark_import import java_runtime
from benchmark_layer_edits import timed
from legacy_fixture import write_region
from validate_anvil import parse, records
from validate_mcworldlib import decode, indices, sample, slots
from validate_scripts import canonical
from validate_versions import BLOBS, fixture
from verify_optional import JAVA_SHA256


ORE = "minecraft:diamond_ore"
FIELDS = 'ReplaceBlocks="diamond_ore=gold_ore"'

# Java 2.9 raises both motion heightmaps above dry glow lichen in these
# columns when replacing ore underground. The extended check includes both
# chunks on the Rust side before timing the common, strictly verified scope.
DRY_LICHEN = {(-3, 21), (4, 20)}


def count_ore(chunk):
    total = 0
    for section in chunk["Level"]["Sections"]:
        for index, state in enumerate(section.get("Palette", ())):
            if state["Name"] == ORE:
                total += int(np.count_nonzero(indices(section) == index))
    return total


def selection(terrain, full=False):
    # Derive the selection from occupied positions, not just palette membership.
    counts = {point: count_ore(parse(raw)) for point, (_, raw) in terrain.items()}
    hits = sorted(point for point, count in counts.items() if count)
    assert len(hits) == 964 and sum(counts.values()) == 3669
    if full:
        assert all(counts[point] == 3 for point in DRY_LICHEN)
        return hits
    # Spread the same 128 chunks across the sample on every machine.
    points = [hits[i * len(hits) // 128] for i in range(128)]
    assert len(set(points)) == 128 and sum(counts[p] for p in points) == 505
    return points


def contents(raw, *, original):
    chunk = parse(raw)
    level = chunk["Level"]
    # Java writes a zero flag. Rust removes it. Both must invalidate lighting.
    light = level.pop("isLightOn", None)
    if not original:
        assert light is None or (isinstance(light, (nbt.Byte, nbt.Long)) and light == 0)
    blocks = {}
    for section in level["Sections"]:
        for key in ("SkyLight", "BlockLight"):
            if original:
                section.pop(key, None)
            else:
                assert key not in section, (section["Y"], key)
        if "Palette" not in section:
            continue
        if original:
            for state in section["Palette"]:
                if state["Name"] == ORE:
                    state["Name"] = nbt.String("minecraft:gold_ore")
        y = int(section["Y"])
        assert y not in blocks
        blocks[y] = decode(section)
        del section["Palette"], section["BlockStates"]
    # Compare section data by position. Palette order and word packing may vary.
    # Everything else, including the heightmaps, must retain its NBT values.
    return blocks, (chunk.root_name, canonical(chunk))


def verify_ore(output, terrain, entities, expected):
    after = slots(output, "region")
    assert after.keys() == terrain.keys()
    assert slots(output, "entities") == entities
    checked = 0
    for point, (stamp, raw) in terrain.items():
        saved, data = after[point]
        assert saved == stamp, (point, "timestamp")
        if point not in expected:
            assert raw == data, (point, "outside selection")
            continue
        blocks, other = contents(data, original=False)
        wanted, tags = expected[point]
        assert other == tags, (point, "other NBT")
        assert blocks.keys() == wanted.keys(), (point, "sections")
        for y, states in blocks.items():
            assert np.array_equal(states, wanted[y]), (point, y)
            checked += len(states)
    assert checked == len(expected) * 16 * 4096


class OreSwap:
    description = "8,388,608 blocks and 505 swaps"

    def __init__(self, source, full=False):
        self.source = source
        sample(source)
        self.terrain = slots(source, "region")
        self.entities = slots(source, "entities")
        assert len(self.terrain) == 1967 and len(self.entities) == 201
        points = selection(self.terrain, full)
        self.expected = {p: contents(self.terrain[p][1], original=True) for p in points}
        if full:
            self.description = "63,176,704 blocks and 3,669 swaps"

    def restrict_to_matching_heights(self):
        assert len(self.expected) == 964
        for point in DRY_LICHEN:
            del self.expected[point]
        self.description = "63,045,632 blocks and 3,663 swaps"

    def stage(self, world):
        sample(self.source, world)
        selected = world.parent / "selection.csv"
        rows = (f"{x // 32};{z // 32};{x};{z}\n" for x, z in self.expected)
        selected.write_text("".join(rows), encoding="ascii")
        return ["-s", selected, "--fields", FIELDS]

    def verify(self, world, dest):
        sample(self.source)
        if world != dest:
            sample(world)
        verify_ore(dest, self.terrain, self.entities, self.expected)


class LargeArrays:
    description = "24 MiB of arrays and all metadata"
    region = Path("region/r.0.0.mca")

    def __init__(self):
        # Repetitive extension data fits one inline record even after the
        # large arrays are added. This exercises the expanded NBT size.
        arrays = nbt.Compound()
        pattern = (np.arange(512, dtype=np.int64) * 215 + 13) % 237 - 119
        for name, length, kind, marker in (
            ("bytes", 8 << 20, nbt.ByteArray, -125),
            ("ints", 2 << 20, nbt.IntArray, 0x12345678),
            ("longs", 1 << 20, nbt.LongArray, -0x0123456789ABCDEF),
        ):
            data = np.tile(pattern, length // len(pattern))
            data[0], data[length // 2], data[-1] = 110, marker, -1
            arrays[name] = kind(data)
        assert sum(array.nbytes for array in arrays.values()) == 24 << 20
        root = nbt.File({
            "DataVersion": nbt.Int(3463), "xPos": nbt.Int(0), "zPos": nbt.Int(0), "yPos": nbt.Int(-4),
            "Status": nbt.String("minecraft:full"), "sections": nbt.List[nbt.Compound]([]),
            "LastUpdate": nbt.Long(12345), "InhabitedTime": nbt.Long(1234), "mod:packed": arrays,
        })
        raw = BytesIO()
        root.write(raw)
        self.payload = bytes(fixture(raw.getvalue(), 0, 0))
        assert len(self.payload) <= (255 + 2) * 4096
        # A synthetic field edit, not a save upgrade.
        root["DataVersion"] = nbt.Int(3465)
        self.expected = canonical(root)

    def stage(self, world):
        file = world / self.region
        file.parent.mkdir(parents=True)
        file.write_bytes(self.payload)
        return ["--fields", "DataVersion=3465"]

    def verify(self, world, dest):
        if world != dest:
            assert (world / self.region).read_bytes() == self.payload
        (slot, stamp, raw), = records(dest / self.region)
        assert slot == 0 and stamp == (1700000000).to_bytes(4, "big")
        saved = parse(raw)
        assert saved.root_name == "" and canonical(saved) == self.expected


class NumericEdit:
    """Exercise both repeater IDs and all four-bit metadata combinations."""
    count = 512
    region = Path("region/r.0.0.mca")
    input_ids = bytes([93] * 16 + [94] * 16) * 128
    input_data = bytes(range(0x10, 0x100, 0x22)) * 256

    def __init__(self):
        self.description = f"{self.count * 16 * 4096:,} numeric blocks"
        sections = nbt.List([
            nbt.Compound(Y=nbt.Byte(y), Blocks=nbt.ByteArray(memoryview(self.input_ids).cast("b")),
                         Data=nbt.ByteArray(memoryview(self.input_data).cast("b")))
            for y in range(16)
        ])
        level = nbt.Compound(Sections=sections, HeightMap=nbt.IntArray([0] * 256),
                             TerrainPopulated=nbt.Byte(1), TileEntities=nbt.List[nbt.Compound]([]))
        chunk = nbt.File({"DataVersion": nbt.Int(1343), "Level": level})
        data = bytearray(8192)
        for slot in range(self.count):
            x, z = slot % 32, slot // 32
            level["xPos"], level["zPos"] = nbt.Int(x), nbt.Int(z)
            buf = BytesIO()
            chunk.write(buf)
            raw = fixture(buf.getvalue(), x, z)
            assert len(raw) == 12288
            struct.pack_into(">I", data, slot * 4, (slot + 2) * 256 + 1)
            struct.pack_into(">I", data, 4096 + slot * 4, 1700000000)
            data.extend(raw[8192:])
        self.payload = bytes(data)

    def stage(self, world):
        file = world / self.region
        file.parent.mkdir(parents=True)
        file.write_bytes(self.payload)
        return ["--fields", 'ReplaceBlocks="repeater=stone"']

    def verify(self, world, dest):
        if world != dest:
            assert (world / self.region).read_bytes() == self.payload
        self.check_sections(dest, bytes([1]) * 4096, bytes(2048), height=256)

    def check_sections(self, world, ids, metadata, *, height=0):
        count = 0
        for slot, _, raw in records(world / self.region):
            level = parse(raw)["Level"]
            assert slot == count and (level["xPos"], level["zPos"]) == (slot % 32, slot // 32)
            assert np.array_equal(level["HeightMap"], np.full(256, height))
            assert sorted(int(s["Y"]) for s in level["Sections"]) == list(range(16))
            for section in level["Sections"]:
                assert bytes(section["Blocks"]) == ids
                assert bytes(section["Data"]) == metadata
                assert "Add" not in section
            count += 1
        assert count == self.count


class MixedEdit:
    """Real 1.12 terrain with a tall plant in just one of its five sections."""

    def __init__(self, path, regions):
        raw = path.read_bytes()
        if sha1(f"blob {len(raw)}\0".encode() + raw).hexdigest() != BLOBS["fastanvil/resources/1.12.chunk"]:
            raise ValueError("Expected the pinned FastAnvil 1.12.chunk")
        off_x = raw.index(b"\x03\x00\x04xPos") + 7
        off_z = raw.index(b"\x03\x00\x04zPos") + 7
        axis = range(-2, 2) if regions == 16 else range(1)
        self.payloads = {}
        with TemporaryDirectory() as tmp:
            for rx in axis:
                for rz in axis:
                    name = f"r.{rx}.{rz}.mca"
                    file = Path(tmp) / name
                    write_region(file, raw, rx, rz, off_x, off_z)
                    self.payloads[name] = (rx, rz, file.read_bytes())
        self.description = f"{regions * 1024:,} mixed 1.12 chunks"
        self.expected = self.reference(raw)

    @staticmethod
    def reference(raw):
        doc = nbt.File.parse(BytesIO(raw))
        level = doc["Level"]
        assert (level["xPos"], level["zPos"]) == (0, 7)
        stone = lilacs = 0
        for section in level["Sections"]:
            blocks = section["Blocks"].copy()
            data = section["Data"].copy()
            # An even index uses the low nibble. Only plain stone and
            # lilac bases change. Upper halves keep their original metadata.
            for i, block in enumerate(blocks.tobytes()):
                k, half = divmod(i, 2)
                shift = 4 * half
                meta = (int(data[k]) >> shift) & 15
                if block == 1 and meta == 0:
                    blocks[i] = 3
                    stone += 1
                elif block == 175 and meta == 1:
                    data[k] = int(data[k]) | (4 << shift)
                    lilacs += 1
                assert block != 54  # No chests in this sample.
            section["Blocks"], section["Data"] = blocks, data
            del section["BlockLight"], section["SkyLight"]
        assert (stone, lilacs) == (12723, 1)
        # Both editors invalidate lighting. Only Java writes a zero long.
        del level["LightPopulated"]
        rust = canonical(doc)
        level["LightPopulated"] = nbt.Long(0)
        return {"rust": rust, "java": canonical(doc)}

    def stage(self, world):
        folder = world / "region"
        folder.mkdir(parents=True)
        for name, (_, _, payload) in self.payloads.items():
            (folder / name).write_bytes(payload)
        return ["--fields", 'ReplaceBlocks="stone=dirt,lilac=peony,chest=trapped_chest"']

    def verify(self, world, dest):
        expected = self.expected["java" if world == dest else "rust"]
        assert {p.name for p in (dest / "region").glob("*.mca")} == self.payloads.keys()
        for name, (rx, rz, payload) in self.payloads.items():
            if world != dest:
                assert (world / "region" / name).read_bytes() == payload
            count = 0
            for slot, timestamp, raw in records(dest / "region" / name):
                assert slot == count and int.from_bytes(timestamp, "big") == 1700000000
                doc = parse(raw)
                level = doc["Level"]
                assert isinstance(level["xPos"], nbt.Int) and isinstance(level["zPos"], nbt.Int)
                assert (level["xPos"], level["zPos"]) == (32 * rx + slot % 32, 32 * rz + slot // 32)
                level["xPos"], level["zPos"] = nbt.Int(0), nbt.Int(7)
                assert canonical(doc) == expected, (name, slot)
                count += 1
            assert count == 1024


def run_edit(workload, program, *, in_place=False, workers=1):
    with TemporaryDirectory(prefix="MCA writes ") as tmp:
        root = Path(tmp)
        world = root / "source"
        flags = workload.stage(world)
        dest = world if in_place else root / "output"
        cmd = [*program, "-m", "change", "-w", world, *flags,
               "--process-threads", str(workers), "--write-threads", "1"]
        if world != dest:
            cmd.extend(["-o", dest])
        env = dict(os.environ, APPDATA=tmp, LOCALAPPDATA=tmp, RAYON_NUM_THREADS=str(workers))
        options = env.get("JDK_JAVA_OPTIONS", "")
        env["JDK_JAVA_OPTIONS"] = f'{options} -DlogDir="{tmp}" -Duser.home="{tmp}" -Djava.awt.headless=true'
        result = timed(cmd, root, timeout=300, env=env)
        workload.verify(world, dest)
        return result


def compare(args):
    jar = args.jar.resolve(strict=True)
    if sha256(jar.read_bytes()).hexdigest() != JAVA_SHA256:
        raise ValueError("Expected the original MCA Selector 2.9 release JAR")
    programs = {"current": [args.cli.resolve(strict=True)],
                "previous": [args.previous.resolve(strict=True)],
                "java": [java_runtime(), "-Xmx2g", "-jar", jar]}
    if args.large_arrays:
        workload = LargeArrays()
    elif args.mixed:
        workload = MixedEdit(args.mixed, args.regions)
    elif args.numeric:
        workload = NumericEdit()
        with TemporaryDirectory() as tmp:
            source = Path(tmp) / "source"
            workload.stage(source)
            workload.check_sections(source, workload.input_ids, workload.input_data)
    elif args.extended_sample:
        workload = OreSwap(args.extended_sample, full=True)
        for name in ("current", "previous"):
            run_edit(workload, programs[name], workers=args.process_threads)
            print(f"{name} verified all 964 chunks including dry glow lichen", flush=True)
        print(f"Timing 962 chunks. Java 2.9 changes motion heights in {sorted(DRY_LICHEN)}.")
        workload.restrict_to_matching_heights()
    else:
        workload = OreSwap(args.sample)
    samples = defaultdict(list)
    with args.csv.open("x", encoding="utf8", newline="") as log:
        writer = csv.writer(log)
        writer.writerow(["trial", "order", "engine", "ms", "peak_MiB", "verified", "workers"])
        for trial, order in enumerate([tuple(programs), *permutations(programs)]):
            for i, name in enumerate(order):
                ms, peak = run_edit(workload, programs[name], in_place=name == "java",
                                    workers=args.process_threads)
                writer.writerow([trial, i, name, round(ms, 3), peak, workload.description, args.process_threads])
                log.flush()
                print(f"{trial} {name} {ms:.2f} ms, {workload.description} verified", flush=True)
                if trial:
                    samples[name].append((ms, peak))
    for name, runs in samples.items():
        times, peaks = zip(*runs, strict=True)
        memory = f", {median(peaks):.2f} MiB" if peaks[0] is not None else ""
        print(f"{name} median {median(times):.2f} ms{memory}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("cli", type=Path)
    parser.add_argument("previous", type=Path)
    parser.add_argument("jar", type=Path)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--sample", type=Path, help="Pinned MCWorldLib New World folder")
    mode.add_argument("--extended-sample", type=Path,
                      help="Verify all 964 ore chunks with Rust, then time 962 with matching heights")
    mode.add_argument("--large-arrays", action="store_true", help="Generate one large chunk")
    mode.add_argument("--numeric", action="store_true", help="Replace repeaters in 512 generated 1.12 chunks")
    mode.add_argument("--mixed", type=Path, help="Pinned FastAnvil 1.12.chunk for mixed terrain and plant edits")
    parser.add_argument("--regions", type=int, default=1, choices=(1, 16), help="Region count for --mixed")
    parser.add_argument("--process-threads", type=int, default=1, help="Processing workers per program (default 1)")
    parser.add_argument("csv", type=Path, help="New CSV file. Trial zero is the warmup")
    if not __debug__:
        parser.error("Keep Python assertions enabled")
    options = parser.parse_args()
    if options.regions != 1 and not options.mixed:
        parser.error("--regions requires --mixed")
    if not 1 <= options.process_threads <= 128:
        parser.error("--process-threads must be between 1 and 128")
    compare(options)
