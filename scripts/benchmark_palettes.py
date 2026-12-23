"""Compare ReplaceBlocks on sections with many properties for the same ID.

Generates disposable copies only. Each program receives identical region
bytes. Java changes its copy in place. Rust writes a new world.
"""
import argparse
import csv
import io
import json
from hashlib import sha256
from itertools import permutations, product
from pathlib import Path
from statistics import median
from tempfile import TemporaryDirectory

import nbtlib as nbt
import numpy as np

from benchmark_import import java_runtime
from benchmark_layer_edits import timed
from validate_anvil import REGION, records, parse, states
from validate_transfers import terrain
from validate_versions import fixture
from verify_optional import JAVA_SHA256


def generate(case):
    palette = nbt.List([nbt.Compound(Name=nbt.String("minecraft:stone"))])
    if case in ("wire", "wire11"):
        keys = ("north", "south", "east", "west", "power")
        directions = ["none", "side", "up"]
        for values in product(*([directions] * 4), range(12 if case == "wire" else 16)):
            props = nbt.Compound({k: nbt.String(str(v)) for k, v in zip(keys, values, strict=True)})
            palette.append(nbt.Compound(Name=nbt.String("minecraft:redstone_wire"), Properties=props))
    else:
        for level in range({"small": 15, "dense": 4093, "full": 4095}[case]):
            props = nbt.Compound(level=nbt.String(str(level)))
            palette.append(nbt.Compound(Name=nbt.String("mod:sensor"), Properties=props))
    bits = max(4, (len(palette) - 1).bit_length())
    per = 64 // bits
    slots = np.arange(4096, dtype=np.uint64) % len(palette)
    padded = np.pad(slots, (0, -len(slots) % per)).reshape(-1, per)
    words = (padded << (np.arange(per, dtype=np.uint64) * bits)).sum(axis=1)
    doc = terrain(0, 0)
    doc["DataVersion"] = nbt.Int(3465)
    storage = nbt.Compound(palette=palette, data=nbt.LongArray(words.view(np.int64)))
    doc["sections"] = nbt.List([nbt.Compound(Y=nbt.Byte(0), block_states=storage)])
    buffer = io.BytesIO()
    doc.write(buffer)
    expected = np.array([json.dumps(block.unpack(), sort_keys=True) for block in palette], object)
    expected[0] = json.dumps({"Name": "minecraft:dirt"})
    return fixture(buffer.getvalue(), 0, 0), expected[slots]


def execute(program, name, world, original, expected):
    region = world / REGION
    region.parent.mkdir(parents=True)
    region.write_bytes(original)
    command = [*program, "-m", "change", "-w", world, "--fields", 'ReplaceBlocks="stone=dirt"',
               "--process-threads", "1", "--write-threads", "1"]
    if name != "java":
        output = world.parent / (world.name + "-edited")
        command.extend(["-o", output])
    else:
        output = world
    ms, peak = timed(command, world.parent)
    if name != "java":
        assert region.read_bytes() == original
    (slot, _, raw), = records(output / REGION)
    assert slot == 0
    section, = (s for s in parse(raw)["sections"] if s["Y"] == 0)
    try:
        actual = states(section)
    except IndexError as error:
        return ms, peak, str(error)
    mismatches = np.count_nonzero(actual != expected)
    return ms, peak, f"{mismatches} incorrect positions" if mismatches else ""


def compare(args, root, writer):
    programs = {
        "previous": [args.previous.resolve(strict=True)],
        "current": [args.cli.resolve(strict=True)],
        "java": [java_runtime(), "-Xmx512m", "-jar", args.jar.resolve(strict=True)],
    }
    for case in ("small", "wire", "dense", "wire11", "full"):
        # Java 2.9 can misread 11-bit words and grow a 4,096-state
        # palette beyond a section's capacity. Check those outputs too,
        # without including failed edits in any timing comparison.
        check_only = case in ("wire11", "full")
        original, expected = generate(case)
        samples = {name: [] for name in programs}
        orders = [tuple(programs)]
        if not check_only:
            orders.extend(permutations(programs))
        for turn, order in enumerate(orders):
            for position, name in enumerate(order):
                world = root / f"{case}-{turn}-{name}"
                ms, peak, error = execute(programs[name], name, world, original, expected)
                timed_run = turn > 0 and not error
                writer.writerow([case, turn, position, name, round(ms, 3) if timed_run else "",
                                 peak if timed_run else "", error or "verified"])
                if error and not (check_only and name == "java"):
                    raise ValueError(f"{case} {name} run {turn}: {error}")
                if check_only:
                    print(f"{case} {name}: {error or 'verified'}", flush=True)
                if timed_run:
                    samples[name].append((ms, peak))
        if not check_only:
            for name, measurements in samples.items():
                times, peaks = zip(*measurements)
                memory = f", {median(peaks):.2f} MiB" if peaks[0] is not None else ""
                print(f"{case} {name} median {median(times):.2f} ms{memory}", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path)
    parser.add_argument("cli", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("csv", type=Path, help="New CSV with results and verification failures")
    args = parser.parse_args()
    if not __debug__:
        parser.error("Run with assertions enabled")
    if sha256(args.jar.read_bytes()).hexdigest() != JAVA_SHA256:
        parser.error("Expected the original 2.9 JAR")
    with TemporaryDirectory(prefix="MCA palettes ") as tmp, args.csv.open("x", encoding="utf8", newline="") as file:
        writer = csv.writer(file)
        writer.writerow(["case", "turn", "order", "program", "ms", "peak_mib", "result"])
        compare(args, Path(tmp), writer)
