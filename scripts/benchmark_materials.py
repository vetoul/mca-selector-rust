"""Measure building material, crop or cave edits on copies of the pinned rust-anvil region.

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
from typing import NamedTuple

import numpy as np

from benchmark_import import java_runtime
from benchmark_layer_edits import timed
from validate_anvil import parse, records, states
from validate_rust_anvil import SAMPLES


JAVA_SHA256 = "8e35eaa6a5119ce711b53530c22aaac531332e8fdffda2357d16eb6f52327267"


class Workload(NamedTuple):
    rules: dict[str, str]
    total: int
    placement: str | None = None

    def edits(self, target):
        if not self.placement:
            return {}
        if self.placement == "cave":
            if target == "cave_vines":
                return dict(age="11")
            if target == "grindstone":
                return dict(face="ceiling")
            return dict(waterlogged="true")
        if target == "quartz_slab":
            patch = dict(waterlogged="false")
            if self.placement == "complete":
                patch.update(type="top")
        else:
            assert target == "spruce_fence"
            patch = dict(north="true")
            if self.placement == "complete":
                patch.update(south="false", east="false", west="false", waterlogged="false")
        return patch

    def fields(self):
        rules = []
        for name, target in self.rules.items():
            props = self.edits(target)
            if props:
                fields = ",".join(f"{key}:'{value}'" for key, value in props.items())
                target = f"{{Name:'minecraft:{target}',Properties:{{{fields}}}}}"
            rules.append(f"{name}={target}")
        return 'ReplaceBlocks="' + ",".join(rules) + '"'


BUILDING = Workload({"smooth_stone_slab": "quartz_slab", "prismarine_brick_slab": "quartz_slab",
                     "oak_fence": "spruce_fence"}, 13_816)
# The pinned region has 439 dry crystals, nine age-25 vines and a floor grindstone.
CAVE = Workload({name: name for name in ("amethyst_cluster", "small_amethyst_bud",
                                          "medium_amethyst_bud", "large_amethyst_bud",
                                          "cave_vines", "grindstone")}, 449, "cave")
# Use distinct source and target sets. Java can apply overlapping rules in sequence.
CROPS = Workload({"wheat": "carrots", "melon_stem": "potatoes", "pumpkin_stem": "potatoes"}, 114)


def expected_positions(source, workload):
    """Group the target positions by original state, including every property."""
    targets = {"minecraft:" + a: "minecraft:" + b for a, b in workload.rules.items()}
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
                    if workload == CROPS:
                        assert state["Properties"] == {"age": "7"}
                    state["Name"] = targets[state["Name"]]
                    if workload.placement:
                        edits = workload.edits(state["Name"].removeprefix("minecraft:"))
                        if workload == CAVE:
                            assert any(state["Properties"][k] != v for k, v in edits.items())
                        state["Properties"].update(edits)
                    points.setdefault(slot, []).append((int(section["Y"]), indices, state))
    assert sum(len(indices) for rows in points.values() for _, indices, _ in rows) == workload.total
    return points


def verify(path, points, workload):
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
            if workload == CAVE:
                edits = workload.edits(expected["Name"].removeprefix("minecraft:"))
            for item in cache[y][indices]:
                state = json.loads(item)
                if workload == CAVE:
                    # This edit keeps every block ID. A name match alone
                    # would also count a program that skipped the whole edit.
                    assert all(state["Properties"][k] == v for k, v in edits.items()), (slot, y, state)
                changed += state["Name"] == expected["Name"]
                exact += state == expected
    assert count == 1024 and changed == workload.total, (path, count, changed)
    return exact


def verify_cave_region(source, path, points):
    """Check unchanged records byte for byte and every block in edited chunks."""
    def sections(raw):
        entries = [s for s in parse(raw)["sections"] if "block_states" in s]
        by_y = {int(s["Y"]): s for s in entries}
        assert len(entries) == len(by_y) == 24
        return by_y

    for original, result in zip(records(source), records(path), strict=True):
        slot, timestamp, raw = original
        assert (slot, timestamp) == result[:2], slot
        if slot not in points:
            assert result[2] == raw, slot
            continue
        before, after = sections(raw), sections(result[2])
        assert before.keys() == after.keys(), slot
        for y, section in before.items():
            expected = states(section)
            for level, indices, target in points[slot]:
                if level == y:
                    expected[indices] = json.dumps(target, sort_keys=True)
            assert np.array_equal(states(after[y]), expected), (slot, y)


def trial(name, command, source, payload, points, workload):
    relative = Path("region") / source.name
    with tempfile.TemporaryDirectory(prefix="MCA materials ") as tmp:
        world = Path(tmp) / "input"
        (world / relative).parent.mkdir(parents=True)
        (world / relative).write_bytes(payload)
        dest = world if name == "java" else Path(tmp) / "output"
        cmd = [*command, "-m", "change", "-w", world, "--fields", workload.fields(),
               "--process-threads", "1", "--write-threads", "1"]
        if dest != world:
            cmd.extend(["-o", dest])
        ms, peak = timed(cmd, tmp, timeout=900)
        if dest != world:
            assert (world / relative).read_bytes() == payload
        exact = verify(dest / relative, points, workload)
        assert source.read_bytes() == payload
        if name == "rust":
            assert exact == workload.total, (name, exact, workload.total)
            if workload == CAVE:
                verify_cave_region(source, dest / relative, points)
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
    if args.crops:
        workload = CROPS
    elif args.cave:
        workload = CAVE
    else:
        workload = BUILDING._replace(placement=args.placement)
    points = expected_positions(source, workload)
    with args.csv.open("x", encoding="utf-8", newline="") as out:
        writer = csv.writer(out)
        writer.writerow(["run", "order", "engine", "ms", "peak_MiB", "total", "exact"])
        for turn in range(1 + len(order) * args.cycles):
            for position, name in enumerate(order):
                print(f"Starting {name} run {turn}, position {position + 1}", flush=True)
                ms, peak, exact = trial(name, commands[name], source, payload, points, workload)
                memory = round(peak, 3) if peak is not None else None
                writer.writerow([turn, position, name, round(ms, 3), memory, workload.total, exact])
                out.flush()
                print(f"{ms:.1f} ms, {exact}/{workload.total} complete states preserved", flush=True)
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
    features = parser.add_mutually_exclusive_group()
    features.add_argument("--cave", action="store_true", help="Edit 439 amethysts, nine vines and a grindstone")
    features.add_argument("--crops", action="store_true", help="Replace 114 mature crops and stems")
    features.add_argument("--placement", choices=("partial", "complete"),
                          help="Specify one or all placement properties on each building material")
    parser.add_argument("--cycles", type=int, default=1, help="Complete rotations after warm-up")
    args = parser.parse_args()
    if args.cycles < 1:
        parser.error("Use at least one cycle")
    compare(args)
