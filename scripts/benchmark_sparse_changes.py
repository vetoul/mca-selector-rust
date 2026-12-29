"""Time the same trusted edit in Java 2.9 and Rust on disposable sparse regions."""
import argparse
import csv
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
from validate_groovy import sparse_world
from validate_scripts import canonical


def edit_script(selected_only):
    # Local (1,7) is callback 40 when x advances after z. With the CSV
    # only this slot runs. Produce exactly the same final record either way.
    value = "40L" if selected_only else "calls % 1024"
    return """import net.querz.mcaselector.io.mca.ChunkData
import net.querz.mcaselector.config.ConfigProvider
import groovy.transform.Field
@Field long calls = 0
void apply(ChunkData data) {
    calls++
    if (data.region() != null) {
        data.region().getData().putLong('InhabitedTime', %s)
    }
}
void after() {
    def root = ConfigProvider.WORLD.worldDirs.region.parentFile.parentFile
    new File(root, 'calls.txt').text = calls.toString()
}
""" % value


def verify(source, output, native):
    expected = {p.name for p in (source / "region").glob("*.mca")}
    assert {p.name for p in (output / "region").glob("*.mca")} == expected
    for name in expected:
        [old], [new] = records(source / "region" / name), records(output / "region" / name)
        assert old[0] == new[0] and (not native or old[1] == new[1]), name
        tag = parse(old[2])
        tag["InhabitedTime"] = nbt.Long(40)
        assert canonical(parse(new[2])) == canonical(tag), name


def compare(args, root, writer):
    source, script = root / "source", root / "edit.groovy"
    axis = range(-(args.side // 2), args.side - args.side // 2)
    sparse_world(source, ((x, z) for x in axis for z in axis))
    edit = edit_script(args.selected_only)
    script.write_text(edit, encoding="utf-8")
    original = snapshot(source)
    callbacks = len(original) * (1 if args.selected_only else 1024)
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
    # Stateful callbacks require a single processing worker in both programs.
    # File writers can overlap without affecting the callback counter.
    options = ["-m", "change", "--script", script, "--process-threads", "1",
               "--write-threads", str(args.write_threads)]
    if args.selected_only:
        csv_file = root / "selection.csv"
        selection = "".join(f"{x};{z};{x * 32 + 1};{z * 32 + 7}\n" for x in axis for z in axis)
        csv_file.write_text(selection, encoding="ascii")
        options.extend(["-s", csv_file])
    samples = {name: [] for name in programs}
    writer.writerow(["round", "order", "program", "ms", "regions", "calls", "writers"])
    orders = (order for _ in range(args.cycles) for order in permutations(programs))
    for turn, order in enumerate(chain([tuple(programs)], orders)):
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
                assert snapshot(source) == original and script.read_text(encoding="utf-8") == edit
                if args.selected_only:
                    assert csv_file.read_text(encoding="ascii") == selection
                writer.writerow([turn, slot, name, round(ms, 3), len(original), callbacks,
                                 args.write_threads])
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
    parser.add_argument("--selected-only", action="store_true",
                        help="select the single generated chunk per region with a CSV")
    parser.add_argument("--write-threads", type=int, default=1,
                        help="file writers for both programs (1–128, default 1)")
    parser.add_argument("--cycles", type=int, default=1,
                        help="repetitions of every launch order after one warmup")
    args = parser.parse_args()
    if not 1 <= args.write_threads <= 128 or args.cycles < 1:
        parser.error("Expected 1–128 writers and at least one cycle")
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
