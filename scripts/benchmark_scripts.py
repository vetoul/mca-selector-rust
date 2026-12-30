"""Time one reviewed filter on a fresh fixture, including process startup.

Requires a trusted MCA Selector 2.9 JAR, Java, nbtlib and NumPy. The only external
terrain accepted is a pair of pinned public rust-anvil samples. Each program
uses the same script, JDK (when needed), terrain and worker counts. Each
run writes a separate output file.
"""
import argparse
import csv
import os
from pathlib import Path
from statistics import median
import subprocess
import tempfile

from benchmark_import import digest, java_runtime
from benchmark_process import measure_process


FILTER = """import net.querz.mcaselector.io.mca.ChunkData
boolean filter(ChunkData data) {
    return data.region().getData().getLong("InhabitedTime") < 1200
}
"""


PACKED_FILTER = """import net.querz.mcaselector.io.mca.ChunkData
boolean filter(ChunkData data) {
    var section = data.region().getData().getList("sections").getCompound(0);
    var words = section.getCompound("block_states").getLongArray("data");
    return words.length == 256 && words[112] != 0;
}
"""


def packed_fixture(terrain, side):
    # Read the actual stored row with an independent parser. One 64-bit word
    # holds sixteen four-bit block indices, and palette index zero is air.
    from validate_anvil import parse, records

    expected = set()
    count = 0
    for path in (terrain / "region").glob("*.mca"):
        rx, rz = map(int, path.name.split(".")[1:3])
        for slot, _, raw in records(path):
            section = parse(raw)["sections"][0]["block_states"]
            if len(section["data"]) != 256 or section["palette"][0]["Name"] != "minecraft:air":
                raise ValueError("Unexpected terrain fixture")
            if section["data"][7 * 16] != 0:
                expected.add((32 * rx + slot % 32, 32 * rz + slot // 32))
            count += 1
    if count != side * side * 1024 or not 0 < len(expected) < count:
        raise ValueError("Expected both occupied and empty rows")
    return count, expected, PACKED_FILTER


# The two pinned regions straddle the move of chunk fields out of Level.
ANVIL_FILTER = """import net.querz.mcaselector.io.mca.ChunkData
boolean filter(ChunkData data) {
    def root = data.region().getData();
    def level = root.getCompoundTag("Level");
    return (level != null && level.getLong("InhabitedTime") >= 900)
        || (level == null && root.getLong("InhabitedTime") >= 120000);
}
"""


def anvil_fixture(assets, terrain):
    """Only copy the two pinned public test regions, never an arbitrary save."""
    from validate_rust_anvil import SAMPLES, stage_sample

    expected = set()
    for sample in SAMPLES:
        _, coords = stage_sample(assets, terrain, *sample)
        expected.update(coords)
    return len(SAMPLES) * 1024, expected, ANVIL_FILTER


def snapshot(root):
    return {p: digest(p) for p in root.rglob("*") if p.is_file()}


def run(command, output, env, expected, measure_peak):
    # A parent-only peak would underreport memory when the CLI starts a JVM.
    _, elapsed, peak = measure_process([*command, "-o", output], cwd=output.parent, env=env,
                                       measure_peak=measure_peak, expected_file=output)
    rows = output.read_text(encoding="utf-8").splitlines()
    actual = set()
    for row in rows:
        rx, rz, x, z = map(int, row.split(";"))
        if (x // 32, z // 32) != (rx, rz):
            raise ValueError(f"Bad region for {row}")
        actual.add((x, z))
    if len(rows) != len(expected) or actual != expected:
        raise ValueError(f"{output.name} has {len(rows)} rows and {len(actual ^ expected)} mismatches")
    return elapsed, peak


def fixture(args, root, terrain):
    if args.rust_anvil:
        return anvil_fixture(args.rust_anvil, terrain)
    subprocess.run([args.cli, "-m", "fixture", "--side", str(args.side), "--terrain", "-o", terrain],
                   cwd=root, check=True, timeout=180, capture_output=True)
    if args.packed:
        return packed_fixture(terrain, args.side)
    # InhabitedTime is generated from absolute coordinates in fixture.rs.
    low = -(args.side // 2) * 32
    axis = range(low, low + args.side * 32)
    if args.sections:
        from validate_scripts import SECTION_FILTER, section_matches
        return len(axis) ** 2, section_matches(axis), SECTION_FILTER
    expected = {(x, z) for x in axis for z in axis if (193 * x + 317 * z) % 12000 < 1200}
    return len(axis) ** 2, expected, FILTER


def trials(args, root, writer):
    terrain = root / "terrain"
    count, expected, script = fixture(args, root, terrain)
    original = snapshot(terrain)
    program = root / "visits.groovy"
    program.write_text(script, encoding="utf-8")
    source = program.read_bytes()
    java = java_runtime()
    env = os.environ.copy()
    if isinstance(java, Path):
        env["JAVA_HOME"] = str(java.parent.parent)
    else:
        env.pop("JAVA_HOME", None)
    trusted = ["--trusted-groovy-jar", args.jar]
    commands = {"native": [args.cli], "java": [java, "-Xmx512m", "-jar", args.jar],
                "trusted": [args.cli, *trusted]}
    if args.previous:
        commands["prior"] = [args.previous, *trusted]
    if args.previous_native:
        commands["prior-native"] = [args.previous_native]
    options = ["-m", "select", "-w", terrain, "--script", program, "--process-threads", "1",
               "--write-threads", "1"]
    names = list(commands)
    times = {name: [] for name in names}
    memory = {name: [] for name in names}
    print(f"{count:,} chunks, {len(expected):,} expected matches")
    # One warmup excluded from medians, then equal turns in each position.
    for turn in range(1 + args.cycles * len(names)):
        for slot, name in enumerate(names):
            output = root / f"{turn}-{name}.csv"
            elapsed, peak = run(commands[name] + options, output, env, expected,
                                name in ("native", "java", "prior-native"))
            if snapshot(terrain) != original or program.read_bytes() != source:
                raise RuntimeError(f"Input changed during {name}")
            writer.writerow([turn, slot, name, round(elapsed, 3), peak, len(expected)])
            if turn:
                times[name].append(elapsed)
                if peak is not None:
                    memory[name].append(peak)
            print(f"{turn} {name} {elapsed:.1f} ms", flush=True)
        names = names[1:] + names[:1]
    for name, values in times.items():
        peak = f", median peak {median(memory[name]):.1f} MiB" if memory[name] else ""
        print(f"{name} median {median(values):.1f} ms{peak}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("jar", type=Path, help="trusted local MCA Selector 2.9 JAR")
    parser.add_argument("csv", type=Path, help="new output file for individual trials")
    parser.add_argument("--previous", type=Path, help="optional earlier Rust CLI with Groovy support")
    parser.add_argument("--previous-native", type=Path, help="compare the previous CLI's native filter")
    inputs = parser.add_mutually_exclusive_group()
    parser.add_argument("--side", type=int)
    inputs.add_argument("--rust-anvil", type=Path, help="pinned rust-anvil assets directory")
    inputs.add_argument("--sections", action="store_true", help="filter generated chunks by 3D section coordinates")
    inputs.add_argument("--packed", action="store_true", help="read a packed block row in generated terrain")
    parser.add_argument("--cycles", type=int, default=1)
    args = parser.parse_args()
    if args.side is not None and args.rust_anvil:
        parser.error("--side requires generated terrain")
    if args.side is None:
        args.side = 4
    if args.sections and args.side < 2:
        parser.error("--sections needs at least two regions per side for negative coordinates")
    if not 1 <= args.side <= 16 or args.cycles < 1:
        parser.error("Use 1–16 regions per side and at least one cycle")
    args.cli = args.cli.resolve(strict=True)
    args.jar = args.jar.resolve(strict=True)
    if args.previous:
        args.previous = args.previous.resolve(strict=True)
    if args.previous_native:
        args.previous_native = args.previous_native.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="MCA script benchmark ") as tmp, \
            args.csv.open("x", encoding="utf-8", newline="") as file:
        writer = csv.writer(file)
        writer.writerow(["run", "position", "program", "ms", "peak_mib", "selected"])
        trials(args, Path(tmp), writer)


if __name__ == "__main__":
    main()
