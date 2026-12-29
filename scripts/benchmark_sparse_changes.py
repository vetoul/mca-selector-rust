"""Time the same trusted edit in Java 2.9 and Rust on disposable sparse regions."""
import argparse
import csv
from itertools import permutations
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
from validate_groovy import sparse_world
from validate_scripts import canonical


EDIT = """import net.querz.mcaselector.io.mca.ChunkData
import net.querz.mcaselector.config.ConfigProvider
import groovy.transform.Field
@Field long calls = 0
void apply(ChunkData data) {
    calls++
    if (data.region() != null) {
        data.region().getData().putLong('InhabitedTime', calls % 1024)
    }
}
void after() {
    def root = ConfigProvider.WORLD.worldDirs.region.parentFile.parentFile
    new File(root, 'calls.txt').text = calls.toString()
}
"""


def verify(source, output, native):
    expected = {p.name for p in (source / "region").glob("*.mca")}
    assert {p.name for p in (output / "region").glob("*.mca")} == expected
    for name in expected:
        [old], [new] = records(source / "region" / name), records(output / "region" / name)
        assert old[0] == new[0] and (not native or old[1] == new[1]), name
        tag = parse(old[2])
        # x advances after z. Local (1,7) is the 40th callback of every region.
        tag["InhabitedTime"] = nbt.Long(40)
        assert canonical(parse(new[2])) == canonical(tag), name


def compare(args, root, writer):
    source, script = root / "source", root / "edit.groovy"
    axis = range(-(args.side // 2), args.side - args.side // 2)
    sparse_world(source, ((x, z) for x in axis for z in axis))
    script.write_text(EDIT, encoding="utf-8")
    original = snapshot(source)
    callbacks = len(original) * 1024
    java = java_runtime()
    env = os.environ.copy()
    if isinstance(java, Path):
        env["JAVA_HOME"] = str(java.parent.parent)
    else:
        env.pop("JAVA_HOME", None)
    programs = {"java": [java, "-Xmx512m", "-jar", args.jar],
                "rust": [args.cli, "--trusted-groovy-jar", args.jar]}
    if args.previous:
        programs["prior"] = [args.previous, "--trusted-groovy-jar", args.jar]
    options = ["-m", "change", "--script", script, "--process-threads", "1", "--write-threads", "1"]
    samples = {name: [] for name in programs}
    writer.writerow(["round", "order", "program", "ms", "regions", "calls"])
    for turn, order in enumerate([tuple(programs), *permutations(programs)]):
        for slot, name in enumerate(order):
            with tempfile.TemporaryDirectory(dir=root) as folder:
                work = Path(folder)
                world = shutil.copytree(source, work / "input")
                native = name != "java"
                output = work / "edited" if native else world
                cmd = [*programs[name], *options, "-w", world]
                if native:
                    cmd.extend(["-o", output])
                # Rust launches a JVM child. A parent-only memory figure is misleading.
                ms, _ = timed(cmd, work, env=env)
                assert int((work / "calls.txt").read_text()) == callbacks, name
                verify(source, output, native)
                if native:
                    assert snapshot(world) == {world / p.relative_to(source): h for p, h in original.items()}
                assert snapshot(source) == original and script.read_text(encoding="utf-8") == EDIT
                writer.writerow([turn, slot, name, round(ms, 3), len(original), callbacks])
                if turn:
                    samples[name].append(ms)
                print(f"{turn} {name} {ms:.1f} ms, {callbacks:,} callbacks verified", flush=True)
    for name, values in samples.items():
        print(f"{name} median {median(values):.1f} ms")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--previous", type=Path)
    parser.add_argument("--side", type=int, default=16)
    args = parser.parse_args()
    args.cli, args.jar = args.cli.resolve(strict=True), args.jar.resolve(strict=True)
    if args.previous:
        args.previous = args.previous.resolve(strict=True)
    if not 1 <= args.side <= 64 or digest(args.jar).hex() != JAVA_SHA256:
        parser.error("Expected a side of 1 to 64 and the pinned MCA Selector 2.9 jar")
    with tempfile.TemporaryDirectory(prefix="Sparse changes ") as folder:
        with args.output.open("x", newline="", encoding="utf-8") as output:
            compare(args, Path(folder), csv.writer(output))


if __name__ == "__main__":
    main()
