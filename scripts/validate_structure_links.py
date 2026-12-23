"""Exercise linked swaps and deletions across generated region boundaries.

Only a CLI executable is accepted. All saves are created in temporary folders.
Requires Python 3.10+, nbtlib and NumPy.
"""
import argparse
from collections import defaultdict
from hashlib import sha256
import io
from pathlib import Path
from random import Random
import struct
import subprocess
import tempfile
import zlib

import nbtlib as nbt

from validate_anvil import parse, records
from validate_references import packed
from validate_scripts import canonical

# Keep the number of keys fixed so changing spellings doesn't change the
# generated positions, selection or link graph. Imports use the same sets.
KEY_SETS = (
    ("minecraft:village", "mod:ruin", "minecraft:fortress"),
    ("Mine", "mine", "minecraft:mine"),
    ("mod:tower", "mod:Tower", "mod:TOWER"),
    ("minecraft:village", "minecraft:village_plains", "minecraft:village_desert"),
    ("minecraft:mineshaft", "minecraft:mineshaft_mesa", "mod:mineshaft"),
)


def fixture(root, rng, case):
    keys = KEY_SETS[case % len(KEY_SETS)]
    a = rng.choice([-32, -1, 0, 31, 32]), rng.choice([-33, -1, 0, 1, 31])
    b = a[0] + rng.choice([1, 2, 5, 9, 16, 17, 45, 70]), a[1] + rng.randint(-4, 4)
    swap = {a: b, b: a}
    points = set(swap)
    for x, z in swap:
        points.update((x + dx, z + dz) for dx in range(-9, 10)
                      for dz in range(-9, 10) if rng.random() < 0.48)
    points = sorted(points)
    deleted = set(swap) | {p for p in points if rng.random() < (case % 5) * 0.06}
    targets = sorted(deleted)
    starts = {(p, k) for p in swap for k in keys if rng.random() < 0.72}
    links = set()
    files = defaultdict(lambda: bytearray(8192))
    for i, p in enumerate(points):
        x, z = p
        refs = nbt.Compound()
        for key in keys:
            coords = {s for s in swap if rng.random() < 0.22}
            if rng.random() < 0.15:
                coords.add((x + 100, z))
            if rng.random() < 0.2:
                coords.add(rng.choice(targets))
            if coords:
                refs[key] = nbt.LongArray(sorted(packed(*s) for s in coords))
                links.update((p, key, s) for s in coords)
        structures = nbt.Compound(References=refs)
        if p in swap:
            structures["starts"] = nbt.Compound({
                k: nbt.Compound(id=nbt.String(k if (p, k) in starts else "INVALID")) for k in keys
            })
        chunk = nbt.File({"xPos": nbt.Int(x), "zPos": nbt.Int(z), "structures": structures,
                          "opaque": nbt.String(f"térrain {i}"), "flag": nbt.Byte(7)}, root_name="named")
        buf = io.BytesIO()
        chunk.write(buf)
        raw = b"\x02" + zlib.compress(buf.getvalue())
        assert len(raw) <= 4092
        region = files[x // 32, z // 32]
        slot = (z % 32) * 32 + x % 32
        struct.pack_into(">I", region, 4 * slot, ((len(region) // 4096) << 8) | 1)
        struct.pack_into(">I", region, 4096 + 4 * slot, 100 + i)
        region.extend((struct.pack(">I", len(raw)) + raw).ljust(4096, b"\0"))
    (root / "region").mkdir(parents=True)
    for (x, z), data in files.items():
        (root / "region" / f"r.{x}.{z}.mca").write_bytes(data)
    return swap, deleted, starts, links


def read(root):
    for path in (root / "region").glob("r.*.mca"):
        _, x, z, _ = path.name.split(".")
        for i, stamp, raw in records(path):
            yield (int(x) * 32 + i % 32, int(z) * 32 + i // 32), (stamp, raw)


def expected(links, remaining, swap, deleted, starts, distant):
    # Translate only recorded footprints of valid, in-scope starts.
    result = set()
    for here, key, start in links:
        if here in deleted:
            continue
        dx, dz = here[0] - start[0], here[1] - start[1]
        if distant or max(abs(dx), abs(dz)) <= 8:
            if start in deleted:
                continue
            if start in swap and (start, key) in starts:
                start = swap[start]
                here = start[0] + dx, start[1] + dz
        if here in remaining:
            result.add((here, key, packed(*start)))
    return result


def verify(after, before, swap, wanted):
    actual = []
    changed = 0
    for here, (stamp, raw) in after.items():
        old_stamp, old_raw = before[swap.get(here, here)]
        assert stamp == old_stamp
        old, new = parse(old_raw), parse(raw)
        assert old.root_name == new.root_name == "named"
        assert (new["xPos"], new["zPos"]) == here
        old["xPos"], old["zPos"] = map(nbt.Int, here)
        original = old["structures"].pop("References")
        current = new["structures"].pop("References")
        assert canonical(old) == canonical(new)
        for k, ids in current.items():
            assert type(ids) is nbt.LongArray
            actual.extend((here, k, int(ref)) for ref in ids)
        if here not in swap and canonical(original) == canonical(current):
            assert raw == old_raw
        elif here not in swap:
            changed += 1
    assert len(actual) == len(set(actual)) and set(actual) == wanted
    return changed


def check(exe, root, rng, case, distant):
    src = root / "source"
    swap, deleted, starts, links = fixture(src, rng, case)
    hashes = {p: sha256(p.read_bytes()).digest() for p in (src / "region").iterdir()}
    before = dict(read(src))
    changed = 0
    for mode, flag, moved, removed in [
        ("delete", "--prune-structure-references", {}, deleted),
        ("swap", "--move-structure-references", swap, set()),
    ]:
        output = root / mode
        csv = root / "selection.csv"
        inverted = mode == "delete" and case % 2 == 1
        selected = before.keys() - removed if inverted else removed or moved.keys()
        csv.write_text(("inverted\n" if inverted else "") +
                       "".join(f"{x // 32};{z // 32};{x};{z}\n" for x, z in sorted(selected)))
        subprocess.run([exe, "-m", mode, flag, *(["--include-distant-links"] if distant else []),
                        "--process-threads", "4", "-s", csv,
                        "-w", src, "-o", output], check=True, stdout=subprocess.DEVNULL)
        assert hashes == {p: sha256(p.read_bytes()).digest() for p in (src / "region").iterdir()}
        after = dict(read(output))
        assert after.keys() == before.keys() - removed
        wanted = expected(links, after, moved, removed, starts, distant)
        changed += verify(after, before, moved, wanted)
    return len(before), len(links), changed


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    args = parser.parse_args()
    for distant in (False, True):
        run(args.exe.resolve(), distant)


def run(exe, distant):
    rng = Random(7654321)
    chunks = links = changed = 0
    for case in range(32):
        with tempfile.TemporaryDirectory() as tmp:
            counts = check(exe, Path(tmp), rng, case, distant)
            chunks += counts[0]
            links += counts[1]
            changed += counts[2]
    print("Dimension" if distant else "Nearby", f"32 swaps and 32 deletions on {chunks} input chunks, {links} links, {changed} neighbor edits")


if __name__ == "__main__":
    main()
