"""Time checked #Blocks or Path totals on the pinned MCWorldLib test save."""
import argparse
from collections import Counter
from hashlib import file_digest
from itertools import permutations
import os
from pathlib import Path
from statistics import median
import subprocess
from tempfile import TemporaryDirectory

import numpy as np

from benchmark_import import java_runtime
from benchmark_totals import measure
from validate_mcworldlib import indices, parse, path_totals, sample, slots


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


def compare(args, world):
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

    if args.paths:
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
    parser.add_argument("--paths", action="store_true", help="Measure numeric, list length and nested paths")
    parser.add_argument("--jar", type=Path, help="Also run MCA Selector 2.9 via its desktop sum API (requires a JDK)")
    parser.add_argument("--runs", type=int, default=12, help="Use multiples of 6 with --jar for balanced order")
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("--runs must be positive")
    with TemporaryDirectory() as tmp:
        world = Path(tmp) / "sample"
        sample(args.sample, world)
        compare(args, world)
        sample(world)


if __name__ == "__main__":
    main()
