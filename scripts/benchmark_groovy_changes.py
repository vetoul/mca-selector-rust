"""Measure trusted Groovy edits and JVM allocations on copies of two pinned rust-anvil regions."""
import argparse
import csv
import hashlib
from itertools import chain, permutations
import os
from pathlib import Path
import shutil
from statistics import median
import tempfile

import nbtlib as nbt

from benchmark_import import digest, java_runtime
from benchmark_layer_edits import timed
from benchmark_materials import JAVA_SHA256
from benchmark_scripts import snapshot
from validate_anvil import parse, records
from validate_rust_anvil import SAMPLES, stage_sample
from validate_scripts import canonical


# Sample inside the first and last apply calls. before/after can run on a
# different thread in Java. The measurement excludes the final serialization.
EDIT = """import net.querz.mcaselector.io.mca.ChunkData
import net.querz.mcaselector.config.ConfigProvider
import groovy.transform.Field
import java.lang.management.ManagementFactory
@Field def bean = ManagementFactory.threadMXBean
@Field long start = 0
@Field long worker = 0
@Field int count = 0
void apply(ChunkData data) {
    if (++count == 1) {
        worker = Thread.currentThread().threadId()
        start = bean.getCurrentThreadAllocatedBytes()
        assert start >= 0
    }
    assert Thread.currentThread().threadId() == worker
    def root = data.region().getData()
    def level = root.getCompoundTag("Level")
    if (level == null) level = root
    level.putLong("InhabitedTime", level.getLong("InhabitedTime") + 1L)
    if (count == 2048) {
        long total = bean.getCurrentThreadAllocatedBytes() - start
        def work = ConfigProvider.WORLD.worldDirs.region.parentFile.parentFile
        new File(work, 'allocated.txt').text = total.toString()
    }
}
void after() { assert count == 2048 }
"""


def verify(source, output, native, checked):
    expected = {p.name for p in (source / "region").glob("*.mca")}
    assert {p.name for p in (output / "region").glob("*.mca")} == expected
    for name in sorted(expected):
        relative = Path("region") / name
        count = 0
        for old, new in zip(records(source / relative), records(output / relative), strict=True):
            assert old[0] == new[0] == count and (not native or old[1] == new[1])
            count += 1
            # Later identical compressed records need no further NBT parsing.
            key = (name, old[0], hashlib.sha256(new[2]).digest())
            if key not in checked:
                chunk = parse(old[2])
                level = chunk.get("Level", chunk)
                level["InhabitedTime"] = nbt.Long(int(level["InhabitedTime"]) + 1)
                assert canonical(chunk) == canonical(parse(new[2])), (name, old[0])
                checked.add(key)
        assert count == 1024


def compare(args, root, writer):
    source = root / "source"
    for sample in SAMPLES:
        stage_sample(args.assets, source, *sample)
    original = snapshot(source)
    script = root / "edit.groovy"
    script.write_text(EDIT, encoding="utf-8")
    java = java_runtime()
    env = os.environ.copy()
    if isinstance(java, Path):
        env["JAVA_HOME"] = str(java.parent.parent)
    else:
        env.pop("JAVA_HOME", None)
    programs = {"rust": [args.cli, "--trusted-groovy-jar", args.jar],
                "java": [java, "-Xmx512m", "-jar", args.jar]}
    if args.previous:
        programs["prior"] = [args.previous, "--trusted-groovy-jar", args.jar]
    options = ["-m", "change", "--script", script, "--process-threads", "1", "--write-threads", "1"]
    checked = set()
    samples = {name: [] for name in programs}
    writer.writerow(["round", "order", "program", "ms", "allocated_bytes", "chunks"])
    orders = (order for _ in range(args.cycles) for order in permutations(programs))
    for turn, order in enumerate(chain([tuple(programs)], orders)):
        for slot, name in enumerate(order):
            with tempfile.TemporaryDirectory(dir=root) as folder:
                work = Path(folder)
                world = shutil.copytree(source, work / "input")
                native = name != "java"
                output = work / "edited" if native else world
                command = [*programs[name], *options, "-w", world]
                if native:
                    command.extend(["-o", output])
                ms, _ = timed(command, work, env=env)
                allocated = int((work / "allocated.txt").read_text())
                assert allocated > 0
                verify(source, output, native, checked)
                if native:
                    assert snapshot(world) == {world / p.relative_to(source): h for p, h in original.items()}
                assert snapshot(source) == original and script.read_text(encoding="utf-8") == EDIT
                writer.writerow([turn, slot, name, round(ms, 3), allocated, 2048])
                if turn:
                    samples[name].append((ms, allocated))
                print(f"{turn} {name} {ms:.1f} ms, {allocated / 2**20:.2f} MiB allocated, 2048 verified", flush=True)
    for name, values in samples.items():
        if values:
            times, sizes = zip(*values)
            print(f"{name} median {median(times):.1f} ms, {median(sizes) / 2**20:.2f} MiB allocated")


def main():
    if not __debug__:
        raise RuntimeError("Keep assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("assets", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--previous", type=Path)
    parser.add_argument("--cycles", type=int, default=1, help="Rounds of all launch orders, 0 for warm-up only")
    args = parser.parse_args()
    args.cli = args.cli.resolve(strict=True)
    args.jar = args.jar.resolve(strict=True)
    if args.previous:
        args.previous = args.previous.resolve(strict=True)
    if args.cycles < 0 or digest(args.jar).hex() != JAVA_SHA256:
        parser.error("Expected nonnegative cycles and the pinned MCA Selector 2.9 jar")
    with tempfile.TemporaryDirectory(prefix="Groovy edits ") as folder:
        with args.output.open("x", newline="", encoding="utf-8") as out:
            compare(args, Path(folder), csv.writer(out))


if __name__ == "__main__":
    main()
