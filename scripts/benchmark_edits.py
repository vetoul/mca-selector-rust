"""Compare two Rust builds on generated, ZLIB-compressed terrain fixtures.

Inputs stay read-only. Each run writes a new copy in a temporary directory.
Requires Python 3.10+, nbtlib 2.0.4 and NumPy. Never run against a live save.
"""
import argparse
from pathlib import Path
from statistics import median
import subprocess
import tempfile
from time import perf_counter

import nbtlib
from validate_anvil import parse, records
from validate_scripts import canonical


def verify(source, output, scripted):
    expected = sorted((source / "region").glob("r.*.*.mca"))
    actual = sorted((output / "region").glob("r.*.*.mca"))
    assert expected and [p.name for p in expected] == [p.name for p in actual]
    count = 0
    changed = 0
    for src, dst in zip(expected, actual, strict=True):
        for old, new in zip(records(src), records(dst), strict=True):
            i, stamp, raw = old
            j, new_stamp, new_raw = new
            assert i == j
            assert new_stamp == (stamp if scripted else (1700000000).to_bytes(4, "big"))
            if scripted and src.name == "r.0.0.mca" and i == 0:
                tag = parse(raw)
                tag["InhabitedTime"] = nbtlib.Long(56789)
                assert canonical(tag) == canonical(parse(new_raw))
                changed += 1
            else:
                assert raw == new_raw, (src.name, i)
            count += 1
    assert changed == int(scripted)
    return count


def main():
    if not __debug__:
        raise RuntimeError("Verification requires Python assertions")
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("before", "after", "fixture"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    for scripted in [False, True]:
        name = "script" if scripted else "timestamp"
        times = {"before": [], "after": []}
        for pair in range(6):
            order = ["before", "after"]
            if pair and pair % 2 == 0:
                order.reverse()
            for label in order:
                with tempfile.TemporaryDirectory(prefix="mca-edits-") as work:
                    output = Path(work) / "copy"
                    options = ["--fields", "Timestamp=1700000000"]
                    if scripted:
                        script = Path(work) / "update.rhai"
                        script.write_text('if x == 0 && z == 0 { region.putLong("InhabitedTime", 56789); }', encoding="utf-8")
                        options = ["--change-script", script]
                    command = [getattr(args, label).resolve(), "-m", "change",
                               "-w", args.fixture.resolve(), "-o", output,
                               "--process-threads", "1", "--write-threads", "4", *options]
                    start = perf_counter()
                    subprocess.run(command, stdout=subprocess.DEVNULL, check=True, timeout=300)
                    elapsed = (perf_counter() - start) * 1000
                    count = verify(args.fixture, output, scripted)
                    if pair:
                        times[label].append(elapsed)
                    print(f"{name} pair {pair} {label} {elapsed:.2f} ms, {count} records verified", flush=True)
        old, new = map(median, times.values())
        print(f"{name} medians {old:.2f} ms vs {new:.2f} ms ({old / new:.2f}x)", flush=True)


if __name__ == "__main__":
    main()
