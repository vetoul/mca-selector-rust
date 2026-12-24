"""Swap water and lava twice on copies of the pinned public PrismarineJS regions.

Uses the same test/fixtures folder as validate_provider.py. The check reads the
saved block states without simulating Minecraft's subsequent fluid updates.
"""
import argparse
import hashlib
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np

from validate_anvil import parse, records
from validate_provider import SAMPLES
from validate_scripts import canonical, run


SWAP = {"minecraft:water": "minecraft:lava", "minecraft:lava": "minecraft:water"}
NUMERIC = {"1.8.9", "1.9", "1.11.2", "1.12.2"}


def indices(words, length, padded):
    if length == 1:
        return np.zeros(4096, dtype=np.uint16)
    bits = max(4, (length - 1).bit_length())
    width = 64 // bits
    total = (4096 + width - 1) // width if padded else 64 * bits
    assert len(words) == total, (length, len(words), total)
    # Reassemble the little-endian bit stream, including older entries
    # split across words. Discard per-word padding starting in 1.16.
    raw = np.asarray(words, dtype="<i8").view(np.uint8)
    stream = np.unpackbits(raw, bitorder="little").reshape(-1, 64)
    if padded:
        stream = stream[:, :width * bits]
    rows = stream.ravel()[:4096 * bits].reshape(-1, bits)
    return rows @ (1 << np.arange(bits))


def decode(section, padded, names, *, swap=False):
    """Intern exact states across all three copies to allow palette reordering."""
    if "Blocks" in section:
        assert "Add" not in section
        blocks = np.asarray(section.pop("Blocks")).astype(np.uint8)
        data = np.asarray(section.pop("Data")).view(np.uint8)
        level = np.empty(4096, dtype=np.int16)
        level[::2], level[1::2] = data & 15, data >> 4
        wet = (blocks >= 8) & (blocks <= 11)
        if swap:
            # 8 <-> 10 and 9 <-> 11. Only the ID changes.
            blocks[wet] ^= 2
        return blocks.astype(np.int32) * 16 + level, np.where(wet, level, -1)

    if "Palette" in section:
        palette, data = section.pop("Palette"), section.pop("BlockStates", None)
    elif "block_states" in section:
        container = section.pop("block_states")
        assert set(container) <= {"palette", "data"}
        palette, data = container["palette"], container.get("data")
    else:
        return None, None
    ids = indices(data, len(palette), padded)
    levels = np.full(len(palette), -1, dtype=np.int16)
    states = []
    for index, state in enumerate(palette):
        name = state["Name"]
        if name in SWAP:
            levels[index] = int(state.get("Properties", {}).get("level", 0))
            assert 0 <= levels[index] <= 15
            if swap:
                name = SWAP[name]
        # The fixtures contain vanilla name and property strings only.
        assert set(state) <= {"Name", "Properties"}
        props = state.get("Properties")
        key = (name, None if props is None else tuple(sorted(props.items())))
        states.append(names.setdefault(key, len(names)))
    return np.asarray(states)[ids], levels[ids]


def compare(raw, edited, restored, levels):
    slot, _, record = raw
    assert raw[:2] == edited[:2] == restored[:2]
    source = parse(record)
    padded = int(source.get("DataVersion", 0)) >= 2529
    docs = [source, parse(edited[2]), parse(restored[2])]
    bodies = [doc.get("Level", doc) for doc in docs]
    sections = [body.get("Sections", body.get("sections", [])) for body in bodies]
    wet_by_y = {}
    checked = 0
    for original, changed, back in zip(*sections, strict=True):
        y = int(original["Y"])
        assert y == changed["Y"] == back["Y"]
        names = {}
        # Invert just the edited copy. All three must now agree at every
        # position, even if the writer reordered or deduplicated the palette.
        want, fluid = decode(original, padded, names)
        got, _ = decode(changed, padded, names, swap=True)
        undo, _ = decode(back, padded, names)
        assert np.array_equal(want, got) and np.array_equal(want, undo), (slot, y)
        if want is not None:
            checked += 4096
            wet = fluid >= 0
            if wet.any():
                levels += np.bincount(fluid[wet], minlength=16)
                wet_by_y[y] = wet
        for section in (original, changed, back):
            for key in ("BlockLight", "SkyLight"):
                section.pop(key, None)
    if not wet_by_y:
        assert raw == edited == restored, slot
        return checked, False
    for body in bodies:
        # Height and lighting caches are version-dependent and can be rebuilt.
        for key in ("HeightMap", "Heightmaps", "LightPopulated", "isLightOn"):
            body.pop(key, None)
    before = bodies[0]
    for key in ("TileTicks", "LiquidTicks", "block_ticks", "fluid_ticks"):
        ticks = before.get(key, [])
        for j in reversed(range(len(ticks))):
            x, y, z = (int(ticks[j][axis]) for axis in "xyz")
            mask = wet_by_y.get(y // 16)
            if mask is not None and (x >> 4, z >> 4) == (before["xPos"], before["zPos"]):
                if mask[(y & 15) * 256 + (z & 15) * 16 + (x & 15)]:
                    del ticks[j]
    for doc in docs[1:]:
        assert canonical(source) == canonical(doc), (slot, "unrelated tags")
    return checked, True


def verify(exe, path, root):
    version = path.parent.name
    data = path.read_bytes()
    digest = hashlib.sha1(f"blob {len(data)}\0".encode() + data).hexdigest()
    if digest != SAMPLES[version][0]:
        raise ValueError(f"Unexpected test fixture {path}")
    region = Path("region") / path.name
    src, edited, restored = (root / folder for folder in ("source", "edited", "restored"))
    (src / region).parent.mkdir(parents=True)
    (src / region).write_bytes(data)
    rules = "water=lava,lava=water"
    if version in NUMERIC:
        rules += ",flowing_water=flowing_lava,flowing_lava=flowing_water"
    for a, b in ((src, edited), (edited, restored)):
        run(exe, "-m", "change", "-w", a, "-o", b, "--fields", f'ReplaceBlocks="{rules}"')
    levels = np.zeros(16, dtype=np.int64)
    positions = touched = chunks = 0
    for three in zip(*(records(world / region) for world in (src, edited, restored)), strict=True):
        count, changed = compare(*three, levels)
        positions += count
        touched += changed
        chunks += 1
    assert (src / region).read_bytes() == path.read_bytes() == data
    print(f"{version} verified {levels.sum():,} fluid blocks in {touched:,} of {chunks:,} chunks", flush=True)
    return chunks, touched, positions, levels


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("fixtures", type=Path)
    args = parser.parse_args()
    chunks = touched = positions = 0
    levels = np.zeros(16, dtype=np.int64)
    for version in SAMPLES:
        path, = (args.fixtures / version).glob("*.mca")
        with TemporaryDirectory() as tmp:
            count, changed, checked, histogram = verify(args.exe.resolve(), path, Path(tmp))
            chunks += count
            touched += changed
            positions += checked
            levels += histogram
    assert (chunks, touched, positions) == (2903, 1634, 178569216)
    assert levels.tolist() == [3547744, 1721, 1161, 694, 713, 467, 549, 345,
                               1954, 794, 327, 81, 70, 65, 33, 10]
    print(f"Verified {levels.sum():,} replacements and reversals across {positions:,} block positions, "
          f"including {levels[1:].sum():,} nonzero levels and {chunks - touched:,} untouched chunks")


if __name__ == "__main__":
    main()
