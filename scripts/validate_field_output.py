"""Independently verify the desktop field editor example in docs/testing.md."""
import argparse
from pathlib import Path

import nbtlib

from validate_anvil import REGION, parse, records
from validate_scripts import canonical


def verify(source, edited):
    before = {i: (timestamp, body) for i, timestamp, body in records(source / REGION)}
    after = {i: (timestamp, body) for i, timestamp, body in records(edited / REGION)}
    assert before.keys() == after.keys() == set(range(1024))
    assert (source / "level.dat").read_bytes() == (edited / "level.dat").read_bytes()
    assert {path.name for path in (edited / "region").iterdir()} == {REGION.name}
    changed = 0
    for i, (timestamp, raw) in before.items():
        actual_time, actual_raw = after[i]
        assert actual_time == timestamp, f"timestamp changed at slot {i}"
        expected = parse(raw)
        if expected["InhabitedTime"] >= 1200:
            assert raw == actual_raw, f"unselected payload changed at slot {i}"
            continue
        expected["InhabitedTime"] = nbtlib.Long(1200)
        expected["LastUpdate"] = nbtlib.Long(56789)
        assert canonical(parse(actual_raw)) == canonical(expected), f"wrong NBT at slot {i}"
        changed += 1
    assert changed == 85, f"expected 85 matches, found {changed}"
    print(f"{changed} edited, {1024-changed} byte-identical, all timestamps and level.dat preserved")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("edited", type=Path)
    args = parser.parse_args()
    verify(args.source, args.edited)
