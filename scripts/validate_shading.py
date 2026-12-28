"""Verify surface shading on generated terrain spanning all 384 modern Overworld heights.

Requires nbtlib, NumPy and Pillow. Optionally compare directly with a trusted
MCA Selector 2.9 JAR and JavaFX in addition to the recorded pixel hashes.
"""
import argparse
from hashlib import sha256
from io import BytesIO
import os
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory

import nbtlib as nbt
from PIL import Image

from benchmark_scripts import snapshot
from validate_anvil import REGION
from validate_versions import fixture


# SHA-256 of decoded 512 × 512 RGBA from MCA Selector 2.9.
VIEWS = [
    ("all", [],
     "2a3572447c4c934d6e0159853fbc2a7ef471a6dfa731c6add9c620408f999b0b"),
    ("slope", ["--render-height-shade", "false"],
     "f5237fb985d0cd33e48e0f84e5868451aca758687720d5e58431c48ba26b5133"),
    ("dry", ["--render-water-shade", "false"],
     "8325dd9897f19d75db096f7e818b3d74af4be47a44a381fb2a34f36a3a6ed2e4"),
    ("below", ["--render-height", "-9"],
     "608a746861a67dec513c0adb631c9e72ea5fe0eb7f5075863e8470c3b96b1c35"),
    ("unshaded", ["--render-shade", "false"],
     "51635ad3ff909ace8c470f1447170da0d95e7fce4f27b19e3a3cefe55856aee6"),
    ("slice", ["--render-height", "64", "--render-layer-only"],
     "ad0d3ab6a6ac71e657265540ae36b9497efe94374b58adfb4bedd5149061acdc"),
]


def make_region(path):
    data = bytearray(8192)
    blocks = ("air", "stone", "snow_block", "sand", "black_concrete", "grass_block", "water")
    palette = nbt.List([nbt.Compound(Name=nbt.String("minecraft:" + b)) for b in blocks])
    biomes = nbt.Compound(palette=nbt.List([nbt.String("minecraft:plains")]))
    heights = set()
    for slot in range(1024):
        if slot % 43 == 13:
            continue  # Leave 24 transparent gaps between occupied chunks.
        cx, cz = slot % 32, slot // 32
        section_y = (cx * 5 + cz * 11) % 24 - 4
        # Alternate opposing slopes, sharp drops, near-black and white
        # surfaces and submerged columns. One packed word spans 16 blocks.
        words = [0] * 256
        for z in range(16):
            for x in range(16):
                y = (x + (cz % 3 - 1) * z + cx) % 16
                surface = max(y, 9) if slot % 4 == 0 else y
                heights.add(16 * section_y + surface)
                material = (slot + x // 3 + z // 4) % 5 + 1
                for layer in range(surface + 1):
                    block = 6 if layer > y else (material if layer == y else 1)
                    words[layer * 16 + z] |= block << (4 * x)
        states = nbt.Compound(palette=palette, data=nbt.LongArray(words))
        section = nbt.Compound(Y=nbt.Byte(section_y), block_states=states, biomes=biomes)
        chunk = nbt.File(dict(DataVersion=nbt.Int(3465), xPos=nbt.Int(cx), yPos=nbt.Int(-4),
                              zPos=nbt.Int(cz), Status=nbt.String("minecraft:full"),
                              sections=nbt.List([section])))
        stream = BytesIO()
        chunk.write(stream)
        record = fixture(stream.getvalue(), cx, cz)[8192:]
        location = (len(data) // 4096 << 8) | (len(record) // 4096)
        struct.pack_into(">I", data, slot * 4, location)
        struct.pack_into(">I", data, 4096 + slot * 4, 1700000000 + slot)
        data.extend(record)
    assert heights == set(range(-64, 320))
    with path.open("xb") as out:
        out.write(data)


def run(command, home, *args):
    env = dict(os.environ, APPDATA=str(home), LOCALAPPDATA=str(home), RAYON_NUM_THREADS="2")
    result = subprocess.run([*command, *args], cwd=home, env=env, timeout=90, capture_output=True,
                            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    if result.returncode:
        raise RuntimeError((command[0], result.returncode, result.stdout[-500:], result.stderr[-700:]))


def check(root, programs):
    world = root / "source"
    world.mkdir()
    run(programs["rust"], root, "-m", "fixture", "--side", "1", "-o", root / "template")
    (world / "level.dat").write_bytes((root / "template" / "level.dat").read_bytes())
    (world / REGION).parent.mkdir()
    make_region(world / REGION)
    selection = root / "all.csv"
    selection.write_bytes(b"0;0\n")
    before = snapshot(world)
    for label, flags, expected in VIEWS:
        for name, command in programs.items():
            home = root / f"{label}-{name}"
            home.mkdir()
            out = home / "map.png"
            run(command, home, "-m", "image", "-w", world, "-s", selection, "-o", out,
                "--process-threads", "2", "--write-threads", "1", *flags)
            assert snapshot(world) == before and selection.read_bytes() == b"0;0\n"
            with Image.open(out) as image:
                assert image.size == (512, 512)
                pixels = image.convert("RGBA").tobytes()
            actual = sha256(pixels).hexdigest()
            assert actual == expected, (label, name, actual, expected)
        print(label, "matches Java 2.9", expected)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("--jar", type=Path, help="also render with a trusted MCA Selector 2.9 JAR")
    parser.add_argument("--javafx", help="JavaFX module path for the reference JAR")
    args = parser.parse_args()
    if bool(args.jar) != bool(args.javafx) or not __debug__:
        parser.error("Enable assertions and supply --jar and --javafx together or omit both")
    with TemporaryDirectory(prefix="mca-shading-") as folder:
        root = Path(folder)
        programs = {"rust": [args.cli.resolve(strict=True)]}
        if args.jar:
            programs["java"] = [
                "java", "-Djava.awt.headless=true", f"-Duser.home={root}", f"-DlogDir={root}",
                "--module-path", args.javafx, "--add-modules", "javafx.controls,javafx.swing",
                "-jar", args.jar.resolve(strict=True),
            ]
        check(root, programs)


if __name__ == "__main__":
    main()
