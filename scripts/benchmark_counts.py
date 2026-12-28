"""Time checked #Blocks and Path totals on MCWorldLib or generated terrain."""
import argparse
from collections import Counter
from hashlib import file_digest
from itertools import permutations
import os
from pathlib import Path
from shutil import copyfile
from statistics import median
import subprocess
from tempfile import TemporaryDirectory

import numpy as np

from benchmark_import import digest, java_runtime
from benchmark_totals import measure
from validate_anvil import records
from validate_mcworldlib import indices, parse, path_totals, sample, slots
from verify_optional import generated


def expected(world):
    counts = Counter()
    for _, raw in slots(world, "region").values():
        for section in parse(raw)["Level"].get("Sections", []):
            if "Palette" not in section:
                continue
            palette = section["Palette"]
            freq = np.bincount(indices(section).astype(np.intp), minlength=len(palette))
            for entry, n in zip(palette, freq, strict=True):
                counts[str(entry["Name"]).removeprefix("minecraft:")] += int(n)
    assert counts["stone"] == 17_622_689 and counts["diamond_ore"] == 3669
    assert "barrier" not in counts
    return counts


def terrain_counts(world, side):
    """Independently check each chunk and count the two indices in each byte."""
    frequencies = np.zeros(256, dtype=np.uint64)
    ticks = chunks = 0
    for path in sorted((world / "region").glob("r.*.mca")):
        rx, rz = map(int, path.stem.split(".")[1:])
        data = bytearray()
        for slot, _, raw in records(path):
            chunk = parse(raw)
            x, z = rx * 32 + slot % 32, rz * 32 + slot // 32
            assert (chunk["xPos"], chunk["zPos"]) == (x, z)
            expected_ticks = (193 * x + 317 * z) % 12000
            assert chunk["InhabitedTime"] == expected_ticks
            ticks += expected_ticks
            section, = chunk["sections"]
            states = section["block_states"]
            palette = [str(e["Name"]) for e in states["palette"]]
            assert len(palette) == 7 and palette[4] == "minecraft:stone" and palette.count("minecraft:stone") == 1
            assert len(states["data"]) == 256
            data.extend(states["data"].tobytes())
            chunks += 1
        frequencies += np.bincount(np.frombuffer(data, dtype=np.uint8), minlength=256).astype(np.uint64)
    assert chunks == side * side * 1024 and int(frequencies.sum()) * 2 == chunks * 4096
    stone = 0
    for byte, count in enumerate(frequencies):
        if count:
            high, low = divmod(byte, 16)
            assert high < 7 and low < 7
            stone += int(count) * ((low == 4) + (high == 4))
    print(f"Verified {chunks:,} chunks and {chunks * 4096:,} block indices")
    return {"stone": stone, "region/InhabitedTime": ticks}


def compare(args, world, terrain=None):
    root = world.parent
    selection = root / "all.csv"
    regions = sorted(p.stem.split(".")[1:] for p in (world / "region").glob("r.*.mca"))
    selection.write_text("".join(f"{x};{z}\n" for x, z in regions), encoding="ascii")
    metric = "Path" if args.paths else "#Blocks"
    flags = ["-w", world, "--process-threads", "1", "--write-threads", "1",
             "-m", "sum", "-s", selection, "--overlay-type", metric, "--overlay-data"]
    apps = {"baseline": [args.baseline.resolve(), *flags], "candidate": [args.candidate.resolve(), *flags]}
    if args.jar:
        jar = args.jar.resolve(strict=True)
        subprocess.run(["javac", "-proc:none", "-cp", jar, "-d", root,
                        Path(__file__).resolve().with_name("SumBenchmark.java")], check=True)
        apps["java"] = [java_runtime(), "-Xmx512m", "-Djava.awt.headless=true",
                        "-cp", os.pathsep.join(map(str, (root, jar))), "SumBenchmark", world, selection, metric]
    for path in [args.baseline, args.candidate] + ([args.jar] if args.jar else []):
        with path.open("rb") as source:
            print(path, file_digest(source, "sha256").hexdigest())

    if terrain is not None:
        counts = terrain
        names = ["region/InhabitedTime"] if args.paths else ["stone"]
    elif args.paths:
        counts = path_totals(world)
        # Numeric array indexing is specific to Rust. Use paths supported
        # by both readers and available on every chunk in the sample.
        names = ["region/Level/InhabitedTime", "region/Level/Sections.size",
                 "region/Level/Sections/[1]/Palette.size"]
    else:
        counts = expected(world)
        names = ["stone", "diamond_ore", "air", "barrier"]
    orders = list(permutations(apps))
    for case, name in enumerate(names):
        samples = {app: [] for app in apps}
        for turn in range(args.runs + 1):
            for app in orders[turn % len(orders)]:
                profile = root / f"{case}-{app}-{turn}"
                profile.mkdir()
                env = dict(os.environ, LOCALAPPDATA=str(profile), APPDATA=str(profile))
                cmd = [*apps[app], name]
                if app == "java":
                    cmd[1:1] = [f"-Duser.home={profile}", f"-DlogDir={profile}"]
                result, ms, peak = measure(cmd, profile, env)
                if int(result) != counts[name]:
                    raise ValueError(f"{app}: expected {counts[name]} for {name}, got {result!r}")
                if turn:
                    samples[app].append((ms, peak))
        print(name, counts[name])
        for app, values in samples.items():
            times, memory = zip(*values)
            usage = "" if memory[0] is None else f" / {median(memory):.2f} MiB"
            print(app, f"{median(times):.2f} ms{usage}", *(f"{t:.2f}" for t in times))


def main():
    if not __debug__:
        raise RuntimeError("Enable assertions for validation")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    parser.add_argument("sample", type=Path)
    parser.add_argument("--terrain-side", type=int, help="Use a generated --terrain fixture of this even side length")
    parser.add_argument("--paths", action="store_true", help="Measure numeric, list length and nested paths")
    parser.add_argument("--jar", type=Path, help="Also run MCA Selector 2.9 via its desktop sum API (requires a JDK)")
    parser.add_argument("--runs", type=int, default=12, help="Use multiples of 6 with --jar for balanced order")
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    with TemporaryDirectory() as tmp:
        world = Path(tmp) / "sample"
        if args.terrain_side is None:
            sample(args.sample, world)
            compare(args, world)
            sample(world)
        else:
            side = args.terrain_side
            if not 2 <= side <= 64 or side % 2:
                parser.error("Use an even --terrain-side from 2 through 64")
            source = generated(args.sample, side, terrain=True)
            before = {p: digest(p) for p in source}
            for path in source:
                dest = world / path.relative_to(args.sample)
                dest.parent.mkdir(parents=True, exist_ok=True)
                copyfile(path, dest)
                assert digest(dest) == before[path]
            compare(args, world, terrain_counts(world, side))
            assert generated(args.sample, side, terrain=True) == source
            for path, expected_hash in before.items():
                assert digest(path) == digest(world / path.relative_to(args.sample)) == expected_hash
            print(f"Verified {len(before)} unchanged source and copy hashes")


if __name__ == "__main__":
    main()
