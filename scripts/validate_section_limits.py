"""Exercise vertical pastes between two generated regions of different chunk heights."""

import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

import nbtlib as n

from validate_anvil import REGION, parse, records
from validate_biomes import add_chunk
from validate_scripts import canonical, run

DESTINATION = Path("region/r.1.0.mca")


def chunk(slot, source):
    # Adjacent chunks deliberately disagree about their limits. A single
    # height per region would erase edge sections for some of these columns.
    start, stop = -(slot % 8 + 1), 2 + slot // 8 % 8
    version = (2834, 2844, 3465, 5141)[slot // 64 % 4]
    origin = (n.Byte, n.Short, n.Int, n.Long)[slot // 256]
    label, biome = ("source", "desert") if source else ("destination", "plains")

    def row(y):
        value = n.Compound(Y=n.Byte(y))
        if start <= y < stop:
            value["biomes"] = n.Compound(palette=n.List([n.String("minecraft:" + biome)]))
            value["id"] = n.String(f"{label} {slot} {y}")
        else:
            value["BlockLight"] = n.ByteArray([5] * 2048)
        return value

    marker = 100 if source else 200
    level = n.Compound(xPos=n.Int(slot % 32 + (0 if source else 32)), zPos=n.Int(slot // 32),
                       yPos=origin(start), PostProcessing=n.List([
                           n.List([n.Short(marker + y)]) for y in range(start, stop)]))
    level["Sections" if version < 2844 else "sections"] = n.List([row(y) for y in range(start - 1, stop + 1)])
    root = n.File({"Level": level} if version < 2844 else level)
    root["DataVersion"] = n.Int(version)
    return root


def expected(raw, slot, shift):
    control = parse(raw)
    level = control.get("Level", control)
    rows = level["PostProcessing"]
    start = int(level["yPos"])
    # Copy from the bottom through zero, or from zero to the top. The
    # destination outside that shifted interval retains its original data.
    selected = range(start, 1) if shift == 1 else range(0, start + len(rows))
    for row in level["Sections" if "Level" in control else "sections"]:
        y = int(row["Y"])
        old = y - shift
        row.pop("BlockLight", None)
        if old in selected:
            row["biomes"]["palette"][0] = n.String("minecraft:desert")
            row["id"] = n.String(f"source {slot} {old}")
            rows[y - start][0] = n.Short(100 + old)
    return control


def verify(exe, root):
    src, dst = root / "src", root / "dst"
    originals = {}
    for path in (src / REGION, dst / DESTINATION):
        data = bytearray(8192)
        for slot in range(1024):
            add_chunk(data, slot, chunk(slot, path == src / REGION))
        path.parent.mkdir(parents=True)
        path.write_bytes(data)
        originals[path] = data

    for scope, shift in [("0:", -1), (":0", 1)]:
        out = root / f"out{shift}"
        run(exe, "-m", "import", "--overwrite", "-w", dst, "--source-world", src,
            "--x-offset", "32", "--sections=" + scope, "--y-offset", str(shift), "-o", out)
        count = 0
        for prior, after in zip(records(dst / DESTINATION), records(out / DESTINATION), strict=True):
            slot, stamp, raw = prior
            assert after[:2] == (slot, stamp)
            assert canonical(parse(after[2])) == canonical(expected(raw, slot, shift)), (slot, shift)
            count += 1
        assert count == 1024
        assert all(path.read_bytes() == data for path, data in originals.items())
        print(f"Verified {count} pastes across 64 height ranges and four versions at Y offset {shift}")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without Python optimization to enable verification")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    with TemporaryDirectory(prefix="mca-vertical-") as temp:
        verify(parser.parse_args().exe.resolve(), Path(temp))
