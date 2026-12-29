"""Check whole-ID ReplaceBlocks patterns on disposable Anvil regions.

Both editors receive identical bytes. Rust writes a new directory, Java
edits a separate copy in place. Neither editor supplies the expected states.
"""
import argparse
import csv
from hashlib import sha256
import io
from pathlib import Path
from statistics import median
import subprocess
from tempfile import TemporaryDirectory

import nbtlib as nbt
import numpy as np

from benchmark_import import java_runtime
from benchmark_layer_edits import timed
from validate_air import sample
from validate_anvil import REGION, parse, records
from validate_scripts import canonical, run
from validate_transfers import put
from validate_versions import fixture, repeat_terrain
from verify_optional import JAVA_SHA256

NAMES = ("minecraft:red_wool", "minecraft:blue_wool", "minecraft:white_wool",
         "minecraft:blue_terracotta", "mod:blue_wool", "mod:lamp_1",
         "mod:lamp_23", "mod:lamp_123", "mod:red_wool_exterior", "minecraft:air")
PATTERN = "minecraft:(red|blue)_wool=stone,'mod:lamp_[0-9]{1,2}'=glass"
EXPECTED = ("minecraft:stone", "minecraft:stone", *NAMES[2:5],
            "minecraft:glass", "minecraft:glass", *NAMES[7:])
FORMATTED = (
    "red_wool={ Name : 'minecraft:chest', Properties : { facing : 'west', type : 'single', "
    "waterlogged : 'false' } };{ id : 'minecraft:chest', Label : ' keep , : [ ] ', "
    "Items : [ { Slot : 4b, id : 'minecraft:apple', Count : 3b } ], Flags : [I; 1, 2, -3 ] },"
    "blue_wool={ Name : 'minecraft:oak_stairs', Properties : { facing : 'west', "
    "half : 'top', shape : 'straight', waterlogged : 'true' } }"
)
FURNITURE = ("minecraft:chest", "minecraft:oak_stairs", *NAMES[2:])
SLOTS = np.arange(4096, dtype=np.int64) % len(NAMES)


def generate(version, count):
    doc = sample(version)
    body = doc.get("Level", doc)
    key = "Sections" if "Level" in doc else "sections"
    section = body[key][0]
    body[key] = nbt.List([section])
    # Ten states fit in four bits in both packed layouts.
    packed = (SLOTS.reshape(-1, 16) << (np.arange(16) * 4)).sum(axis=1)
    label = "Name" if version < 5009 else ""
    palette = nbt.List([nbt.Compound({label: nbt.String(name)}) for name in NAMES])
    if "Level" in doc:
        assert count == 1
        section.update(Palette=palette, BlockStates=nbt.LongArray(packed))
        data = io.BytesIO()
        doc.write(data)
        return fixture(data.getvalue(), 0, 0)
    section["block_states"] = nbt.Compound(palette=palette, data=nbt.LongArray(packed))
    return repeat_terrain(doc, count)


def verify(path, version, count, names):
    expected = np.array(names)[SLOTS]
    for i, (slot, stamp, raw) in zip(range(count), records(path), strict=True):
        doc = parse(raw)
        assert slot == i and doc["DataVersion"] == version
        assert int.from_bytes(stamp, "big") == 1700000000
        body = doc.get("Level", doc)
        assert (body["xPos"], body["zPos"]) == (i % 32, i // 32)
        section, = body["Sections" if "Level" in doc else "sections"]
        assert section["Y"] == 2
        if "Level" in doc:
            palette, words = section["Palette"], section["BlockStates"]
        else:
            blocks = section["block_states"]
            palette, words = blocks["palette"], blocks["data"]
        assert 1 < len(palette) <= 16 and len(words) == 256
        ids = np.array([str(state if isinstance(state, str) else
                            state.get("Name", state.get("id", state.get("")))) for state in palette])
        indices = (np.asarray(words)[:, None] >> (np.arange(16) * 4)) & 15
        actual = ids[indices.ravel()]
        bad = np.flatnonzero(actual != expected)
        if bad.size:
            k = bad[0]
            raise AssertionError((version, i, k, actual[k], expected[k], len(bad)))


def verify_formatted(path):
    """DataVersion 3465. Verify the full state and typed block entities independently."""
    (_, _, raw), = records(path)
    root = parse(raw)
    palette = root["sections"][0]["block_states"]["palette"]
    for name, properties in (
        ("minecraft:chest", dict(facing="west", type="single", waterlogged="false")),
        ("minecraft:oak_stairs", dict(facing="west", half="top", shape="straight", waterlogged="true")),
    ):
        states = [entry for entry in palette if entry.get("Name") == name]
        assert len(states) == 1
        expected = nbt.Compound({k: nbt.String(v) for k, v in properties.items()})
        assert canonical(states[0]["Properties"]) == canonical(expected)
    seen = set()
    for block in root["block_entities"]:
        x, y, z = map(int, (block["x"], block["y"], block["z"]))
        assert 0 <= x < 16 and 32 <= y < 48 and 0 <= z < 16
        index = ((y - 32) * 16 + z) * 16 + x
        assert index not in seen
        seen.add(index)
        item = nbt.Compound(Slot=nbt.Byte(4), id=nbt.String("minecraft:apple"), Count=nbt.Byte(3))
        expected = nbt.Compound(id=nbt.String("minecraft:chest"), Label=nbt.String(" keep , : [ ] "),
                                x=nbt.Int(x), y=nbt.Int(y), z=nbt.Int(z),
                                Flags=nbt.IntArray([1, 2, -3]), Items=nbt.List([item]))
        assert canonical(block) == canonical(expected), (index, block)
    assert seen == set(np.flatnonzero(SLOTS == 0))


def execute(program, java, original, version, count, rule, expected):
    with TemporaryDirectory(prefix="mca-pattern-") as trial:
        source = Path(trial) / "input"
        destination = source if java else Path(trial) / "output"
        region = source / REGION
        region.parent.mkdir(parents=True)
        region.write_bytes(original)
        command = [*program, "-m", "change", "-w", source, "--fields", f'ReplaceBlocks="{rule}"',
                   "--process-threads", "1", "--write-threads", "1"]
        if not java:
            command.extend(["-o", destination])
        elapsed, peak = timed(command, trial)
        if not java:
            assert region.read_bytes() == original
        verify(destination / REGION, version, count, expected)
        if rule == FORMATTED:
            verify_formatted(destination / REGION)
        return elapsed, peak


def check_guards(cli):
    with TemporaryDirectory(prefix="mca-pattern-guards-") as trial:
        source = Path(trial) / "source"
        region = source / REGION
        region.parent.mkdir(parents=True)
        original = generate(3465, 5)
        region.write_bytes(original)
        # The second failure is detected only after the editor reads a palette.
        for index, (rule, detail) in enumerate([
            ("minecraft:(?!red).*_wool=glass", b"pattern"),
            ("minecraft:.*_wool=stone,minecraft:red_.*=gold_block", b"minecraft:red_wool"),
            ("minecraft:a)|(?:b=stone", b"pattern"),
            ("red_wool=chest;{id:chest, Flags: [I; 1 2]}", b"SNBT"),
            ("oak_stairs={Name:oak_stairs, Properties: { half: to p }}", b"SNBT"),
            ("oak_stairs={Name:oak_stairs, Properties: { half: sideways }}", b"invalid minecraft:oak_stairs half"),
        ]):
            output = Path(trial) / f"rejected-{index}"
            result = subprocess.run([*cli, "-m", "change", "-w", source, "-o", output,
                                     "--fields", f'ReplaceBlocks="{rule}"'],
                                    capture_output=True, timeout=30, cwd=trial)
            assert result.returncode and detail in result.stderr, result.stderr
            assert not output.exists() and region.read_bytes() == original

        output = Path(trial) / "edited"
        run(*cli, "-m", "change", "-w", source, "-o", output, "--fields",
            'ReplaceBlocks="minecraft:.*_wool=red_wool,red_wool=blue_wool"')
        verify(output / REGION, 3465, 5, (NAMES[1], NAMES[0], NAMES[0], *NAMES[3:]))
        assert region.read_bytes() == original

        sparse = Path(trial) / "sparse"
        sparse_file, sparse_bytes = put(sparse, "region", sample(3465), (0, 0))
        output = Path(trial) / "sparse-edited"
        run(*cli, "-m", "change", "-w", sparse, "-o", output, "--fields",
            'ReplaceBlocks="minecraft:a[i]r=glass"')
        assert sparse_file.read_bytes() == sparse_bytes
        (_, _, raw), = records(output / REGION)
        sections = parse(raw)["sections"]
        assert [s["Y"] for s in sections] == [2, 4, 5]
        assert "block_states" not in sections[1]
        assert sections[2]["block_states"]["palette"][0]["Name"] == "minecraft:glass"
        print("Six rejected edits, exact overrides, single-pass replacements and sparse air verified")


def compare(programs, output, chunks):
    original = generate(3465, chunks)
    with output.open("x", encoding="utf-8", newline="") as file:
        writer = csv.writer(file)
        writer.writerow(["case", "run", "position", "program", "ms", "peak_mib", "chunks"])
        literal = ("literal", "red_wool=stone", ("minecraft:stone", *NAMES[1:]), "previous")
        cases = [("pattern", PATTERN, EXPECTED, "java")]
        if "previous" in programs:
            cases.append(literal)
        for case, rule, expected, other in cases:
            samples = {other: [], "rust": []}
            for turn in range(7):
                order = list(samples)
                if turn % 2:
                    order.reverse()
                for position, name in enumerate(order):
                    ms, peak = execute(programs[name], name == "java", original, 3465, chunks, rule, expected)
                    if turn:
                        samples[name].append(ms)
                        writer.writerow([case, turn, position, name, round(ms, 3), peak, chunks])
            for name, times in samples.items():
                print(f"{case}, {name}, {chunks} chunks, median {median(times):.2f} ms")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("--csv", type=Path, help="Run six timed pairs after a warmup pair")
    parser.add_argument("--previous", type=Path, help="Also time exact matches against this build")
    parser.add_argument("--chunks", type=int, default=64)
    args = parser.parse_args()
    if not __debug__ or not 1 <= args.chunks <= 1024:
        parser.error("Enable assertions and use 1 to 1,024 chunks")
    if args.previous and not args.csv:
        parser.error("--previous requires --csv")
    if sha256(args.jar.read_bytes()).hexdigest() != JAVA_SHA256:
        parser.error("Expected the pinned MCA Selector 2.9 JAR")
    programs = {"rust": [args.cli.resolve(strict=True)],
                "java": [java_runtime(), "-Xmx512m", "-jar", args.jar.resolve()]}
    check_guards(programs["rust"])
    for version in (2230, 2730, 3465, 5023):
        original = generate(version, 1)
        for name, program in programs.items():
            execute(program, name == "java", original, version, 1, PATTERN, EXPECTED)
        if version == 3465:
            for name, program in programs.items():
                execute(program, name == "java", original, version, 1, FORMATTED, FURNITURE)
                print(f"{name} verified 4,096 positions and 410 typed inventories with formatted SNBT")
        print(f"{version} matched all 4,096 positions in both outputs")
    if args.csv:
        if args.previous:
            programs["previous"] = [args.previous.resolve(strict=True)]
        compare(programs, args.csv, args.chunks)


if __name__ == "__main__":
    main()
