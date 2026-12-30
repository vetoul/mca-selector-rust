"""Compare two optimized Rust NBT test executables on synthetic records."""
import argparse
import filecmp
import re
from pathlib import Path
from statistics import median

from benchmark_process import measure_process


ARRAYS = [
    ("benchmark_large_array_patch", ("set", "fill")),
    ("benchmark_array_moves", ("drag", "shift")),
    ("benchmark_packed_array_edits", ("individual", "batch")),
]
LISTS = [
    ("benchmark_list_patch", ("drag", "swap", "remove", "paste")),
]
HISTORY = [
    ("desktop::tag_editor::tests::benchmark_array_history",
     ("append", "remove", "paste", "set", "undo", "redo")),
]
FIELDS = [
    ("benchmark_scalar_patch", (
        "rename", "remove", "n snbt", "n typed", "label snbt", "label typed",
        "added snbt", "added typed",
    )),
]


def timings(exe, benchmarks):
    result = {}
    for name, labels in benchmarks:
        # Separate processes so a larger fixture cannot hide the other peaks.
        raw, _, peak = measure_process(
            [str(exe), "--ignored", "--exact", name, "--nocapture", "--test-threads=1"]
        )
        text = raw.decode("utf8")
        if "1 passed; 0 failed" not in text:
            raise RuntimeError(f"Missing check for {name} in {exe}\n{text}")
        for label in labels:
            # Before the fixed-width fast path the Set API rebuilt the record.
            key = "(?:set|rebuild)" if label == "set" else label
            sample = re.search(rf"\b{key} median(?:_ns=| )([0-9.]+)(ms|µs|ns)?\b", text)
            if not sample:
                raise RuntimeError(f"Missing {label} timing in {exe}\n{text}")
            units = {None: 1e-6, "ns": 1e-6, "µs": 1e-3, "ms": 1.0}
            result[f"{label} (ms)"] = float(sample[1]) * units[sample[2]]
        if peak is not None:
            result[f"{name} peak (MiB)"] = peak
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--pairs", type=int, default=8)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--fields", action="store_const", dest="suite", const=FIELDS,
                       help="Time named field edits with the shared large array fixture")
    group.add_argument("--lists", action="store_const", dest="suite", const=LISTS,
                       help="Time edits to a list of 256 compounds in a 5 MiB record")
    group.add_argument("--history", action="store_const", dest="suite", const=HISTORY,
                       help="Time twelve edits, undo and redo in the desktop test executable")
    parser.set_defaults(suite=ARRAYS)
    args = parser.parse_args()
    if args.pairs < 2 or args.pairs % 2:
        parser.error("Use a positive even number of pairs for balanced order")
    builds = [args.before.resolve(strict=True), args.after.resolve(strict=True)]
    if filecmp.cmp(*builds, shallow=False):
        parser.error("The two test binaries are identical. Rebuild after changing the source.")
    samples = [[], []]
    for trial in range(args.pairs + 1):
        for index in (trial % 2, 1 - trial % 2):
            result = timings(builds[index], args.suite)
            if trial:
                samples[index].append(result)
    print(f"One warmup and {args.pairs} timed pairs, alternating order")
    for metric in samples[0][0]:
        old, new = ([row[metric] for row in runs] for runs in samples)
        wins = sum(b < a for a, b in zip(old, new))
        print(f"{metric}  {median(old):.6f} -> {median(new):.6f}  lower in {wins}/{args.pairs}")


if __name__ == "__main__":
    main()
