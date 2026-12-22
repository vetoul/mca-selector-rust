"""Check imports with neighboring structure links on generated worlds.

Run with the Rust CLI, Python 3.10+, nbtlib and NumPy. Only temporary
fixtures and output copies are opened. No Minecraft installation is needed.
"""
import argparse
from hashlib import sha256
from pathlib import Path
from random import Random
import subprocess
import tempfile

from validate_references import packed
from validate_structure_links import fixture, read, verify


def fingerprints(*worlds):
    return {p: sha256(p.read_bytes()).digest() for world in worlds
            for p in (world / "region").iterdir()}


def selection(path, points):
    path.write_text("".join(f"{x // 32};{z // 32};{x};{z}\n" for x, z in sorted(points)))
    return path


def in_range(a, b):
    return max(abs(x - y) for x, y in zip(a, b)) <= 8


def check(exe, root, rng, case, distant):
    source = root / "source"
    dest = root / "dest"
    output = root / "copy"
    anchors, selected, starts, links = fixture(source, rng, case)
    other, _, _, old_links = fixture(dest, rng, case)
    src, dst = dict(read(source)), dict(read(dest))
    hashes = fingerprints(source, dest)
    # Align a pair of starts or put them on opposite sides of a missing
    # chunk. Some passes also clip one start or protect occupied slots.
    a = next(iter(anchors))
    b = next(iter(other))
    dx = b[0] - a[0] + case % 2
    dz = b[1] - a[1]

    def translate(point):
        return point[0] + dx, point[1] + dz

    clip = {translate(p) for p in selected if rng.random() < 0.8} | {translate(a)}
    overwrite = case % 3 != 1
    moved = {translate(p): p for p in selected if translate(p) in clip
             and (overwrite or translate(p) not in dst)}
    subprocess.run([
        exe, "-m", "import", "--move-structure-references", "--process-threads", "4",
        "--source-world", source, "-w", dest, "--x-offset", str(dx), "--z-offset", str(dz),
        "--source-selection", selection(root / "from.csv", selected),
        "-s", selection(root / "to.csv", clip), "-o", output,
        *(["--overwrite"] if overwrite else []),
        *(["--include-distant-links"] if distant else []),
    ], check=True, stdout=subprocess.DEVNULL)
    assert hashes == fingerprints(source, dest)
    after = dict(read(output))
    assert after.keys() == dst.keys() | moved.keys()
    # Build the expected graph from the fixture's links, independently of
    # how the program locates each reference in the NBT stream.
    wanted = set()
    for p, key, start in old_links:
        if (start not in moved if distant or in_range(p, start) else p not in moved):
            wanted.add((p, key, packed(*start)))
    for p, key, start in links:
        here, new_start = translate(p), translate(start)
        if here not in after:
            continue
        if distant or in_range(p, start):
            if new_start not in moved or (start, key) not in starts:
                continue
        elif here not in moved:
            continue
        wanted.add((here, key, packed(*new_start)))

    # The comparison checks every unrelated typed tag, timestamp and root
    # name. Use destination records for neighbors and source records for
    # pasted positions, even when the two sets of coordinates overlap.
    before = dict(dst)
    before.update({p: src[old] for p, old in moved.items()})
    changed = verify(after, before, {p: p for p in moved}, wanted)
    return len(moved), len(after), len(wanted), changed


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    args = parser.parse_args()
    for distant in (False, True):
        run(args.exe.resolve(), distant)


def run(exe, distant):
    rng = Random(317874)
    totals = [0] * 4
    for case in range(32):
        with tempfile.TemporaryDirectory() as tmp:
            counts = check(exe, Path(tmp), rng, case, distant)
            totals = [a + b for a, b in zip(totals, counts)]
    print("Dimension" if distant else "Nearby",
          "32 imports, {} pasted chunks, {} output chunks, {} links, {} neighbor edits".format(*totals))


if __name__ == "__main__":
    main()
