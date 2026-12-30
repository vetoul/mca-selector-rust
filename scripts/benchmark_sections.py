"""Check both paste directions on generated terrain and measure downward imports.

Exclude setup and verification. Report peak working sets on Windows.
"""
import argparse
from itertools import permutations
from pathlib import Path
import shutil
from statistics import median
from tempfile import TemporaryDirectory

from nbtlib import Byte

from benchmark_import import digest, java_runtime
from benchmark_process import measure_process
from validate_anvil import parse, records
from validate_scripts import canonical, run


def verify(before, output, shift, java):
    # The reference creates missing empty lists and appends instead of sorting.
    # All other fields, slot locations and timestamps must match exactly.
    changed = 0
    for path in before:
        new = output / "region" / path.name
        for old, saved in zip(records(path), records(new), strict=True):
            assert old[:2] == saved[:2], (path, old[0])
            expected, got = parse(old[2]), parse(saved[2])
            assert expected.root_name == got.root_name
            section, = expected.pop("sections")
            assert type(section["Y"]) is Byte and section["Y"] == 3
            actual = got.pop("sections")
            if java:
                for name in ("block_entities", "block_ticks", "fluid_ticks"):
                    assert name not in expected
                    if name in got:
                        extra = got.pop(name)
                        assert isinstance(extra, list) and not extra
            assert canonical(got) == canonical(expected), (old[0], got)
            heights = [3] if java and shift > 0 else sorted([3, 3 + shift])
            assert sorted(int(s["Y"]) for s in actual) == heights, (old[0], heights)
            for row in actual:
                section["Y"] = Byte(row["Y"])
                assert canonical(row) == canonical(section), (old[0], row["Y"])
            changed += len(actual) - 1
    omitted = java and shift > 0
    assert changed == (0 if omitted else len(before) * 1024)
    return changed


def trial(cmd, src, before, java, shift):
    with TemporaryDirectory(prefix="mca-sections-") as tmp:
        base = Path(tmp) / "destination"
        shutil.copytree(src, base)
        out = base if java else Path(tmp) / "copy"
        params = [*cmd, "-m", "import", "-w", base, "--source-world", src,
                  "--process-threads", "4", "--write-threads", "2",
                  "--sections", "3", "--y-offset", str(shift), "--overwrite"]
        if not java:
            params += ["-o", out]
        _, elapsed, peak = measure_process(params, timeout=90)
        assert {p.name for p in (out / "region").glob("*.mca")} == {p.name for p in before}
        if not java:
            assert all(digest(base / "region" / p.name) == sha for p, sha in before.items())
        count = verify(before, out, shift, java)
        assert all(digest(p) == sha for p, sha in before.items())
        return elapsed, peak, count


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rust", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--runs", type=int, default=6)
    args = parser.parse_args()
    if args.runs < 1:
        parser.error("positive --runs required")
    commands = {"rust": [args.rust.resolve()], "java": [java_runtime(), "-jar", args.jar.resolve()]}
    if args.baseline:
        commands["previous"] = [args.baseline.resolve()]
    with TemporaryDirectory(prefix="mca-terrain-") as tmp:
        src = Path(tmp) / "source"
        run(args.rust.resolve(), "-m", "fixture", "--terrain", "--side", "2", "-o", src)
        before = {p: digest(p) for p in sorted((src / "region").glob("*.mca"))}
        assert len(before) == 4
        # Do not compare timings where 2.9 clips the only populated section.
        for name, cmd in commands.items():
            _, _, count = trial(cmd, src, before, name == "java", 1)
            print(f"{name} upward, {count} of 4096 copied sections", flush=True)
        samples = {name: [] for name in commands}
        memory = {name: [] for name in commands}
        # With a baseline, simply reversing the order always puts Java second.
        # Six measured rounds give every program two turns in each position.
        orders = list(permutations(commands))
        for pair in range(args.runs + 1):
            for name in orders[(pair - 1) % len(orders)]:
                ms, peak, count = trial(commands[name], src, before, name == "java", -1)
                working_set = f", {peak:.2f} MiB" if peak is not None else ""
                print(f"{pair} {name} downward {ms:.2f} ms{working_set}, verified {count}", flush=True)
                if pair:
                    samples[name].append(ms)
                    if peak is not None:
                        memory[name].append(peak)
        print("Median ms", {name: round(median(times), 2) for name, times in samples.items()})
        if all(memory.values()):
            print("Peak MiB (median)", {name: round(median(peaks), 2) for name, peaks in memory.items()})


if __name__ == "__main__":
    main()
