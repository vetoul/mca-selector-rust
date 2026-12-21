"""Verify mixed biome colors at every surface pixel on two section layouts."""

import argparse
import io
from pathlib import Path
import tempfile

import nbtlib as n
import numpy as np

from validate_anvil import parse, records, REGION
from validate_scripts import canonical, run
from validate_versions import fixture, render

BIOMES = ["plains", "badlands", "swamp", "jungle", "desert"]


def section(side, names):
    biomes = n.Compound(palette=n.List([n.String("minecraft:" + name) for name in names]))
    bits = (len(names) - 1).bit_length()
    if bits:
        per_word = 64 // bits
        data = [0] * ((side ** 3 + per_word - 1) // per_word)
        for i in range(side ** 3):
            x, z, y = i % side, i // side % side, i // side ** 2
            color = (x + 3 * z + y) % len(names)
            data[i // per_word] |= color << ((i % per_word) * bits)
        biomes["data"] = n.LongArray(np.array(data, dtype=np.uint64).view(np.int64))
    blocks = n.Compound(palette=n.List([n.String("minecraft:grass_block")]))
    return n.Compound(Y=n.Byte(0), block_states=blocks, biomes=biomes)


def sample(root, version, side, names, label, pending=False):
    folder = root / label
    (folder / REGION).parent.mkdir(parents=True)
    doc = n.File(dict(DataVersion=n.Int(version),
                      xPos=n.Int(0), yPos=n.Int(-4), zPos=n.Int(0),
                      sections=n.List([section(side, names)])))
    doc["status" if version >= 5116 else "Status"] = n.String("minecraft:full")
    if pending:
        row = doc["sections"][0]
        row["noise_biomes"] = row["biomes"]
        row["biomes"] = section(16, ["plains"])["biomes"]
        doc["status"] = n.String("minecraft:noise_biomes")
        doc["retrogen"] = n.Compound(target_status=n.String("minecraft:full"),
                                     statuses_to_rerun=n.List([n.String("minecraft:biomes")]))
    buf = io.BytesIO()
    doc.write(buf)
    (folder / REGION).write_bytes(fixture(buf.getvalue(), 0, 0))
    return folder


def verify(root, rust, java, version, side, pending=False):
    scope = root / "scope.csv"
    scope.write_text("0;0;0;0\n", encoding="ascii")
    colors = []
    for name in BIOMES:
        folder = sample(root, version, side, [name], name)
        control = render(rust, name, folder, scope)
        if java:
            # A packed-grid comparison only makes sense if base tints agree.
            assert np.array_equal(render(java, name + "-java", folder, scope), control), name
        colors.append(control)
    assert len({tuple(img[8, 8]) for img in colors}) == len(colors)
    for size in (2, 3, 5):
        label = f"mix-{size}"
        folder = sample(root, version, side, BIOMES[:size], label, pending)
        original = (folder / REGION).read_bytes()
        indices = np.arange(16) // (16 // side)
        expected = np.empty_like(colors[0])
        for z, row in enumerate(indices):
            for x, column in enumerate(indices):
                i = (column + 3 * row + side - 1) % size
                expected[z, x] = colors[i][z, x]
        image = render(rust, label, folder, scope)
        assert np.array_equal(image, expected), (version, size, np.any(image != expected, axis=2).sum())
        selected = root / (label + ".csv")
        run(*rust, "-m", "select", "-w", folder, "-q", f"Biome contains {BIOMES[size - 1]}", "-o", selected)
        assert selected.read_text().splitlines() == ["0;0;0;0"]
        result = root / (label + "-edited")
        run(*rust, "-m", "change", "-w", folder, "--fields", "Biome=swamp", "-o", result)
        before, = records(folder / REGION)
        record, = records(result / REGION)
        assert before[:2] == record[:2]
        expected_doc = parse(before[2])
        key = "noise_biomes" if pending else "biomes"
        expected_doc["sections"][0][key] = section(side, ["swamp"])["biomes"]
        assert canonical(parse(record[2])) == canonical(expected_doc)
        assert np.array_equal(render(rust, label + "-changed", result, scope), colors[2])
        print(f"Rust {version} with {size} biomes matched 256 pixels before and after editing")
        if java:
            reference = render(java, label + "-java", folder, scope)
            same = np.all(expected == reference, axis=2).sum()
            print(f"Java {version} with {size} biomes matched {same}/256 pixels")
        assert (folder / REGION).read_bytes() == original


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--jar", type=Path)
    parser.add_argument("--javafx")
    args = parser.parse_args()
    java = []
    if args.jar:
        java = ["java"]
        if args.javafx:
            java.extend(["--module-path", args.javafx, "--add-modules", "javafx.controls,javafx.swing"])
        java.extend(["-jar", args.jar.resolve()])
    for version, side in ((5023, 4), (5136, 16)):
        with tempfile.TemporaryDirectory() as tmp:
            verify(Path(tmp), [args.exe.resolve()], java, version, side)
    with tempfile.TemporaryDirectory() as tmp:
        verify(Path(tmp), [args.exe.resolve()], None, 5141, 4, pending=True)
