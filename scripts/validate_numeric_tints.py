"""Check numeric biome tints against Java 2.9, using only disposable regions."""

import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

import nbtlib as n
import numpy as np

from validate_anvil import REGION
from validate_biomes import add_chunk, grid
from validate_scripts import rows, run
from validate_snapshot_biomes import cached_tiles, render

# Byte columns, integer columns, then 4x4x4 grids.
LAYOUTS = ((1343, 256), (1519, 256), (1976, 256), (2230, 1024), (2586, 1024), (2730, 1024))
BLOCKS = ("grass_block", "oak_leaves", "water", "stone")


def terrain(version):
    # Four adjacent strips exercise grass, foliage, water and an untinted control.
    section = n.Compound(Y=n.Byte(4))
    if version == 1343:
        section["Blocks"] = n.ByteArray(np.tile(np.repeat([2, 18, 9, 1], 4), 256))
        section["Data"] = n.ByteArray([0] * 2048)
    else:
        section["Palette"] = n.List([n.Compound(Name=n.String("minecraft:" + name)) for name in BLOCKS])
        section["BlockStates"] = n.LongArray([0x3333222211110000] * 256)
    return n.List([section])


def check(root, rust, java, baseline, version, size):
    ids = list(range(256))
    if version != 1343:
        ids.extend([-2**31, -1, 256, 65537, 2**31 - 1])
    ids.append(None)
    world = root / "world"
    run(*rust, "-m", "fixture", "--side", "1", "-o", world)
    region = bytearray(8192)
    sections = terrain(version)
    for i, biome in enumerate(ids):
        level = n.Compound(Sections=sections,
                           xPos=n.Int(i % 32), zPos=n.Int(i // 32), Status=n.String("full"),
                           TerrainPopulated=n.Byte(1))
        if biome is not None:
            level["Biomes"] = grid(version, size, biome)
        add_chunk(region, i, n.File({"DataVersion": n.Int(version), "Level": level}))
    (world / REGION).write_bytes(region)
    scope = root / "mask.csv"
    scope.write_text("".join(f"0;0;{i % 32};{i // 32}\n" for i in range(len(ids))), encoding="ascii")
    expected = render(java, world, scope, root / "java", root / "java.png", len(ids))
    cache = root / "cache"
    previous = {}
    if baseline:
        old = render([baseline], world, scope, cache, root / "before.png", len(ids))
        previous = cached_tiles(cache)
        assert len(previous) == 1
        changed = np.any(old != expected, axis=3).sum()
        print(f"DataVersion {version} had {changed:,} mismatched pixels before the fix")
    actual = render(rust, world, scope, cache, root / "after.png", len(ids))
    updated = cached_tiles(cache)
    assert len(updated.keys() - previous.keys()) == 1
    warm = render(rust, world, scope, cache, root / "warm.png", len(ids))
    assert np.array_equal(actual, warm) and cached_tiles(cache) == updated
    assert (actual[..., 3] == 255).all()
    assert np.array_equal(expected[-1], expected[0])
    assert not np.array_equal(expected[0], expected[1])
    if version == 1343:
        assert np.array_equal(expected[255], expected[1])
    else:
        assert not expected[255, :, :12, :3].any()
        assert all(np.array_equal(expected[i], expected[0]) for i in range(256, len(ids)))
    for nblock, block in enumerate(BLOCKS):
        strip = slice(4 * nblock, 4 * nblock + 4)
        diff = np.any(actual[:, :, strip] != expected[:, :, strip], axis=(1, 2, 3))
        if diff.any():
            bad = [ids[i] for i in np.flatnonzero(diff)]
            raise AssertionError((version, block, len(bad), "differing IDs", bad[:12]))
    # A fallback color must not turn into a filter match, even for a missing array.
    for biome in (0, 1, 255, -1, 256, 65537):
        out = root / f"matches-{biome}.csv"
        run(*rust, "-m", "select", "-w", world, "-q", f"Biome = {biome}", "-o", out)
        key = 255 if version == 1343 and biome == -1 else biome
        wanted = {i for i, value in enumerate(ids) if value == key}
        assert rows(out) == wanted, (version, biome, rows(out), wanted)
    assert (world / REGION).read_bytes() == region
    print(f"DataVersion {version} matched {len(ids) * 256:,} pixels and six selections")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("--javafx")
    parser.add_argument("--baseline", type=Path, help="Previous Rust CLI to populate the tile cache")
    args = parser.parse_args()
    java = ["java"]
    if args.javafx:
        java += ["--module-path", args.javafx, "--add-modules", "javafx.controls,javafx.swing"]
    java += ["-jar", args.jar.resolve()]
    baseline = args.baseline.resolve() if args.baseline else None
    for version, size in LAYOUTS:
        with TemporaryDirectory() as tmp:
            check(Path(tmp).resolve(), [args.exe.resolve()], java, baseline, version, size)


if __name__ == "__main__":
    main()
