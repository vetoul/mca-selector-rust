"""Benchmark button, pressure plate and candle edits on disposable 1.20.1 chunks."""
import argparse
from collections import Counter, defaultdict
import csv
import hashlib
import io
import json
from pathlib import Path
from statistics import median
import struct
import tempfile

import nbtlib as n

from benchmark_import import java_runtime
from benchmark_layer_edits import timed
from benchmark_materials import JAVA_SHA256
from validate_anvil import REGION, parse, records, states
from validate_materials import layout, make_section, materials, scheduled_controls
from validate_versions import fixture

VERSION = 3465
RULES = {"stone_button": "oak_button", "oak_pressure_plate": "stone_pressure_plate",
         "light_weighted_pressure_plate": "heavy_weighted_pressure_plate",
         "candle": "blue_candle", "red_candle_cake": "candle_cake"}
FIELDS = 'ReplaceBlocks="' + ",".join(f"{a}={b}" for a, b in RULES.items()) + '"'


def generate(folder, count):
    raw, _, _, _ = materials(VERSION)
    path = folder / REGION
    path.parent.mkdir()
    path.write_bytes(raw)
    chunk = parse(next(records(path))[2])
    data = bytearray(8192)
    for i in range(count):
        x, z = i % 32, i // 32
        chunk["xPos"], chunk["zPos"] = n.Int(x), n.Int(z)
        for tick in chunk["block_ticks"]:
            tick["x"] = n.Int(16 * x + (tick["x"] & 15))
            tick["z"] = n.Int(16 * z + (tick["z"] & 15))
        buf = io.BytesIO()
        chunk.write(buf)
        one = fixture(buf.getvalue(), x, z)
        struct.pack_into(">I", data, i * 4, (len(data) // 4096 << 8) | one[4 * i + 3])
        struct.pack_into(">I", data, 4096 + i * 4, 1700000000)
        data.extend(one[8192:])
    return bytes(data)


def expected():
    entries = list(layout(VERSION))
    slots = defaultdict(list)
    for (x, y, z), name, *_ in entries:
        if name in RULES:
            slots[y // 16].append((y % 16) * 256 + z * 16 + x)
    targets = {y: (indices, states(make_section(VERSION, y, RULES, entries))[indices])
               for y, indices in slots.items()}
    ticks = scheduled_controls(VERSION, entries, RULES)
    # Count by source position. Some destinations already occur in the same chunk.
    changed = {pos for pos, name, *_ in entries if name in RULES}
    all_ticks = Counter(tick_key(t, 0, 0) for t in ticks)
    scheduled = Counter({key: n for key, n in all_ticks.items() if key[:3] in changed})
    assert sum(len(indices) for indices in slots.values()) == 56 and scheduled.total() == 28
    return targets, scheduled, all_ticks


def tick_key(tick, x, z):
    return (int(tick["x"]) - x * 16, int(tick["y"]), int(tick["z"]) - z * 16,
            str(tick["i"]), int(tick["t"]), int(tick["p"]))


def verify(path, count, targets, scheduled, all_ticks, strict):
    exact = updates = seen = 0
    for slot, stamp, raw in records(path):
        chunk = parse(raw)
        x, z = slot % 32, slot // 32
        assert slot == seen and (chunk["xPos"], chunk["zPos"]) == (x, z)
        sections = {int(s["Y"]): s for s in chunk["sections"]}
        for y, (indices, wanted) in targets.items():
            actual = states(sections[y])[indices]
            # A no-op command cannot qualify as a fast edit. Require every
            # engine to write the right material even if it lost properties.
            for a, b in zip(actual, wanted, strict=True):
                assert json.loads(a)["Name"] == json.loads(b)["Name"], (slot, y, a, b)
                exact += int(a == b)
        ticks = Counter(tick_key(t, x, z) for t in chunk.get("block_ticks", []))
        updates += (ticks & scheduled).total()
        if strict:
            assert ticks == all_ticks and stamp == struct.pack(">I", 1700000000)
        else:
            assert not (all_ticks - scheduled - ticks), (slot, "lost unrelated ticks")
        seen += 1
    assert seen == count
    if strict:
        assert (exact, updates) == (56 * count, 28 * count)
    return exact, updates


def compare(args):
    jar = args.jar.resolve(strict=True)
    if hashlib.sha256(jar.read_bytes()).hexdigest() != JAVA_SHA256:
        raise ValueError("Expected the original MCA Selector 2.9 release JAR")
    commands = {"rust": [args.cli.resolve(strict=True)], "java": [java_runtime(), "-Xmx2g", "-jar", jar]}
    if args.previous:
        commands["previous"] = [args.previous.resolve(strict=True)]
    order = list(commands)
    samples = defaultdict(list)
    checks = expected()
    with tempfile.TemporaryDirectory() as folder:
        payload = generate(Path(folder), args.chunks)
    with args.csv.open("x", encoding="utf-8", newline="") as out:
        writer = csv.writer(out)
        writer.writerow(["run", "order", "engine", "ms", "peak_MiB", "blocks", "exact", "updates", "retained"])
        for turn in range(1 + len(order) * args.cycles):
            for position, name in enumerate(order):
                with tempfile.TemporaryDirectory(prefix="MCA controls ") as tmp:
                    world = Path(tmp) / "input"
                    src = world / REGION
                    src.parent.mkdir(parents=True)
                    src.write_bytes(payload)
                    dest = world if name == "java" else Path(tmp) / "output"
                    cmd = [*commands[name], "-m", "change", "-w", world, "--fields", FIELDS,
                           "--process-threads", "1", "--write-threads", "1"]
                    if dest != world:
                        cmd.extend(["-o", dest])
                    ms, peak = timed(cmd, tmp, timeout=900)
                    if dest != world:
                        assert src.read_bytes() == payload
                    exact, kept = verify(dest / REGION, args.chunks, *checks, name == "rust")
                writer.writerow([turn, position, name, round(ms, 3), peak, 56 * args.chunks, exact,
                                 28 * args.chunks, kept])
                out.flush()
                print(f"{turn} {name} {ms:.1f} ms, {exact} complete states, {kept} matching ticks", flush=True)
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
    parser.add_argument("csv", type=Path, help="New output file, run 0 is a warm-up")
    parser.add_argument("--previous", type=Path)
    parser.add_argument("--cycles", type=int, default=2, help="Complete rotations after warm-up")
    parser.add_argument("--chunks", type=int, default=64)
    args = parser.parse_args()
    if args.cycles < 1 or not 1 <= args.chunks <= 1024:
        parser.error("Use at least one cycle and 1 to 1,024 chunks")
    compare(args)
