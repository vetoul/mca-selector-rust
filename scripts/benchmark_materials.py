"""Measure slab and fence edits on disposable copies of the pinned rust-anvil region.

Requires Python 3.10+, nbtlib, NumPy and a trusted MCA Selector 2.9 JAR.
Time includes startup and writing. Check all target positions outside the timed interval.
"""
import argparse
import csv
import hashlib
import json
from pathlib import Path
from statistics import median
import tempfile

import numpy as np

from benchmark_import import java_runtime
from benchmark_layer_edits import timed
from validate_anvil import parse, records, states
from validate_rust_anvil import SAMPLES


RULES = {"smooth_stone_slab": "quartz_slab", "prismarine_brick_slab": "quartz_slab",
         "oak_fence": "spruce_fence"}
FIELDS = 'ReplaceBlocks="' + ",".join(f"{a}={b}" for a, b in RULES.items()) + '"'
TOTAL = 13_816
JAVA_SHA256 = "8e35eaa6a5119ce711b53530c22aaac531332e8fdffda2357d16eb6f52327267"


def expected_positions(source):
    """Group the target positions by original state, including every property."""
    targets = {"minecraft:" + a: "minecraft:" + b for a, b in RULES.items()}
    points = {}
    for slot, _, raw in records(source):
        for section in parse(raw)["sections"]:
            palette = section.get("block_states", {}).get("palette", [])
            if not any(state["Name"] in targets for state in palette):
                continue
            data = states(section)
            for item in set(data):
                state = json.loads(item)
                if state["Name"] in targets:
                    indices, = np.where(data == item)
                    state["Name"] = targets[state["Name"]]
                    points.setdefault(slot, []).append((int(section["Y"]), indices, state))
    assert sum(len(indices) for rows in points.values() for _, indices, _ in rows) == TOTAL
    return points


def verify(path, points):
    """Require all substitutions, count those that also retain the original properties."""
    count = changed = exact = 0
    for slot, _, raw in records(path):
        assert slot == count
        count += 1
        if slot not in points:
            continue
        sections = {int(s["Y"]): s for s in parse(raw)["sections"]}
        cache = {}
        for y, indices, expected in points[slot]:
            if y not in cache:
                cache[y] = states(sections[y])
            for item in cache[y][indices]:
                state = json.loads(item)
                changed += state["Name"] == expected["Name"]
                exact += state == expected
    assert count == 1024 and changed == TOTAL, (path, count, changed)
    return exact


def trial(name, command, source, payload, points):
    relative = Path("region") / source.name
    with tempfile.TemporaryDirectory(prefix="MCA materials ") as tmp:
        world = Path(tmp) / "input"
        (world / relative).parent.mkdir(parents=True)
        (world / relative).write_bytes(payload)
        dest = world if name == "java" else Path(tmp) / "output"
        cmd = [*command, "-m", "change", "-w", world, "--fields", FIELDS,
               "--process-threads", "1", "--write-threads", "1"]
        if dest != world:
            cmd.extend(["-o", dest])
        ms, peak = timed(cmd, tmp, timeout=900)
        if dest != world:
            assert (world / relative).read_bytes() == payload
        exact = verify(dest / relative, points)
        assert source.read_bytes() == payload
        if name == "rust":
            assert exact == TOTAL, (name, exact, TOTAL)
        return ms, peak, exact


def compare(args):
    source = args.assets / "r.8.-9.mca"
    payload = source.read_bytes()
    digest = next(d for x, z, _, _, d in SAMPLES if (x, z) == (8, -9))
    if hashlib.sha256(payload).hexdigest() != digest:
        raise ValueError("Expected the pinned region at (8, -9) from rust-anvil")
    jar = args.jar.resolve(strict=True)
    if hashlib.sha256(jar.read_bytes()).hexdigest() != JAVA_SHA256:
        raise ValueError("Expected the original MCA Selector 2.9 release JAR")
    commands = {}
    if args.previous:
        commands["previous"] = [args.previous.resolve(strict=True)]
    commands["rust"] = [args.cli.resolve(strict=True)]
    commands["java"] = [java_runtime(), "-Xmx2g", "-jar", jar]
    order = list(commands)
    samples = {name: [] for name in order}
    points = expected_positions(source)
    with args.csv.open("x", encoding="utf-8", newline="") as out:
        writer = csv.writer(out)
        writer.writerow(["run", "order", "engine", "ms", "peak_MiB", "total", "exact"])
        for turn in range(1 + len(order) * args.cycles):
            for position, name in enumerate(order):
                print(f"Starting {name} run {turn}, position {position + 1}", flush=True)
                ms, peak, exact = trial(name, commands[name], source, payload, points)
                memory = round(peak, 3) if peak is not None else None
                writer.writerow([turn, position, name, round(ms, 3), memory, TOTAL, exact])
                out.flush()
                print(f"{ms:.1f} ms, {exact}/{TOTAL} complete states preserved", flush=True)
                if turn:
                    samples[name].append(ms)
            order = order[1:] + order[:1]
    for name, times in samples.items():
        print(f"{name} median {median(times):.1f} ms")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Keep Python assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("assets", type=Path, help="Pinned rust-anvil assets directory")
    parser.add_argument("csv", type=Path, help="New output file, run 0 is a warm-up")
    parser.add_argument("--previous", type=Path)
    parser.add_argument("--cycles", type=int, default=1, help="Complete rotations after warm-up")
    args = parser.parse_args()
    if args.cycles < 1:
        parser.error("Use at least one cycle")
    compare(args)
