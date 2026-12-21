"""Verify every output record of the generated change benchmark outside the timer."""
from pathlib import Path
import io
import sys
import zlib

import nbtlib

from validate_anvil import parse, records
from validate_scripts import canonical


def check(mode, baseline, java, rust, rust_input):
    assert mode in {"Script", "Timestamp", "Counters"}
    expected = {path.name for path in (baseline / "region").iterdir()}
    assert expected
    for root in (java, rust, rust_input):
        assert {path.name for path in (root / "region").iterdir()} == expected
        assert (root / "level.dat").read_bytes() == (baseline / "level.dat").read_bytes()
    count = 0
    for name in sorted(expected):
        relative = Path("region", name)
        assert (baseline / relative).read_bytes() == (rust_input / relative).read_bytes()
        streams = (records(root / relative) for root in (baseline, java, rust))
        for old, j, r in zip(*streams, strict=True):
            slot, stamp, data = old
            assert j[0] == r[0] == slot, (name, slot)
            expected_stamp = (1710000000).to_bytes(4, "big") if mode == "Timestamp" else stamp
            assert r[1] == expected_stamp, (name, slot, "rust timestamp")
            assert j[1] == expected_stamp, (name, slot, "java timestamp", j[1], expected_stamp)
            tag = parse(data)
            if mode == "Script":
                tag["InhabitedTime"] = nbtlib.Long(int(tag["InhabitedTime"]) + 1)
            elif mode == "Counters":
                tag["InhabitedTime"] = nbtlib.Long(77777)
                tag["LastUpdate"] = nbtlib.Long(7654321)
                out = io.BytesIO()
                tag.write(out)
                assert zlib.decompress(r[2][5:]) == out.getvalue(), (name, slot, "changed unrelated bytes")
            else:
                assert r[2] == data, (name, slot, "unnecessary rewrite")
            reference = canonical(tag)
            assert canonical(parse(j[2])) == reference, (name, slot, "java tags")
            assert canonical(parse(r[2])) == reference, (name, slot, "rust tags")
            count += 1
    assert count == 1024 * len(expected)
    return count


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Enable Python assertions")
    mode, *paths, pair = sys.argv[1:]
    if mode == "Sites":
        from benchmark_sites import verify

        baseline, java, rust, rust_input = map(Path, paths)
        for original in baseline.glob("*/*.mca"):
            assert original.read_bytes() == (rust_input / original.relative_to(baseline)).read_bytes()
        assert verify(baseline, java) == verify(baseline, rust) == (128, 16)
        print(f"Run {pair} verified 128 sites, 16 changes and every block and timestamp")
    else:
        count = check(mode, *map(Path, paths))
        print(f"Run {pair} matched all {count} timestamps and typed chunk trees")
