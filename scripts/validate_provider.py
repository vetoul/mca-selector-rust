"""Check the public prismarine-provider-anvil test regions, on temporary copies.
See https://github.com/PrismarineJS/prismarine-provider-anvil/tree/0d45bd505788405293f52dc12306a78109faf260/test/fixtures
"""
import argparse
import csv
import hashlib
import os
import struct
import zlib
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import nbtlib as nbt
import numpy as np
from PIL import Image

from validate_anvil import parse, records
from validate_scripts import canonical, run

# Git blobs identify the inputs. The second digest is SHA-256 of the decoded
# 512×512 RGBA output from MCA Selector 2.9, independent of PNG compression.
SAMPLES = {
    "1.8.9": ("acc1aa17edefc41320860905bdb1063e8d750ca5",
               "f5903eab19c6468ca5f6328c5b5270401e62acc83030591b320c028ab0c0b486"),
    "1.9": ("6b0946128b55d4cef7c26fc547b75ab8a8f4cbb6",
             "25d8cdfa2e0e60cd3dca509e565586846742af3b61e13e3adc704198ede01550"),
    "1.11.2": ("1e2c10ac0cf8260e167d8e8230aa796ee7c9b5dd",
                "0e54b08f4e986207566ad989dff38042bb95896121aa894a4f8fe67980497eca"),
    "1.12.2": ("f99c377723aea01e7da5d338a5862614ed32a95d",
                "7a8dbfaaeececa1ae121c42cae6df276835a4b1546a2428e9ea548f100525947"),
    "1.13.2": ("8661c4b465e567d83fdd12538bc3748c7c2f525e",
                "6b67c5e90d25d1f0c7202db7a6c7be975154c042729f55cfea1bc1eb39e56022"),
    "1.14.4": ("4eabdb60cc5918732825d88bbd6ca4a0fbf24af0",
                "5bfa317a0a3556f98e94ab46076d8143ea60bd338972db0a8b9463cfdcc2724c"),
    "1.16": ("04e68f0730a32ddca56d6c6b9f7ac75217534335",
              "2cac7b4b0320acb6654917f6f385ddd38cb4810cb4fa64ae99a8e439d93044ab"),
    "1.17.1": ("a012153b1477f61b7ced67579afbeb3781d88416",
                "7c88ef6a20ee164da90c933fdcbf50fe8ba04960f7072b3e11923c8df0370773"),
    "1.18.2": ("582dd52aeaeca7fc105d30a1f0a471286be23066",
                "3a17998257ac2854775c63bacb6d654e1a47abcf013d7c78d1b43847261dd3d6"),
    "1.19.4": ("3645f1fa4f3a7af55acd7b9a5851a89af90d2260",
                "2e16f4e3485a0f8241fec0aa991e8044efa92c6057f50a20c5f82741fda95837"),
    "1.20.6": ("3683ea56ec5b29a7ba67a9f61a2b31da46fc60c1",
                "860b49800db4827dd7e8b9d1ebf42e9ef4b66a231dfbb8bd258f07bc66910c47"),
    "1.21.1": ("bb1d59d4ba6e04ba92c2b9a0907541f7cba1e6bb",
                "415bc9391f74d1017a659071981fe1e1c1cbd4a695da090938bf0db5554f1734"),
}


VIEWS = {
    "below": ("--render-height", "62"),
    "layer": ("--render-height", "51", "--render-layer-only"),
    "caves": ("--render-height", "96", "--render-caves"),
    "opaque": ("--render-water-shade", "false"),
    "noalt": ("--render-height-shade", "false"),
}


def reference_views():
    """SHA-256 of decoded Java 2.9 RGBA, with the same inputs as SAMPLES."""
    with Path(__file__).with_name("provider_views.csv").open(encoding="ascii", newline="") as f:
        rows = list(csv.DictReader(f))
    expected = {(r["Version"], r["View"]): r["RGBA"] for r in rows}
    assert len(expected) == len(rows)
    assert expected.keys() == {(version, view) for version in SAMPLES for view in VIEWS}
    return expected


def render(cmd, folder, name, scope, world, flags=()):
    output = folder / f"{name}.png"
    run(*cmd, "-m", "image", "-w", world, "-s", scope, "-o", output,
        "--process-threads", "1", "--write-threads", "1", *flags)
    with Image.open(output) as image:
        assert image.size == (512, 512)
        return image.convert("RGBA").tobytes()


def check_trees(rust, world, region, raw):
    """Swap tree species twice. Log axes, leaf flags and light heights must survive."""
    species = "oak spruce birch jungle acacia dark_oak".split()
    swap = [4, 5, 3, 2, 0, 1]
    rules = ",".join(f"{name}_{part}={species[swap[i]]}_{part}"
                     for part in ("log", "wood", "leaves") for i, name in enumerate(species))
    edited, restored = world.parent / "trees", world.parent / "restored"
    for src, dst in ((world, edited), (edited, restored)):
        run(*rust, "-m", "change", "-w", src, "-o", dst, "--fields", f'ReplaceBlocks="{rules}"')
    changed = {i: (stamp, record) for i, stamp, record in records(edited / region)}
    reverted = {i: (stamp, record) for i, stamp, record in records(restored / region)}
    assert changed.keys() == reverted.keys() == raw.keys()
    total = 0
    for i, (stamp, record) in raw.items():
        assert stamp == changed[i][0] == reverted[i][0]
        expected = parse(record)
        level = expected["Level"]
        # Edits invalidate cached lighting, but these species block the same light.
        level.pop("LightPopulated", None)
        for section in level.get("Sections", []):
            section.pop("BlockLight", None)
            section.pop("SkyLight", None)
        original = canonical(expected)
        count = 0
        for section in level.get("Sections", []):
            # The pinned originals contain only the first four species.
            ids = np.asarray(section["Blocks"]).view(np.uint8)
            assert "Add" not in section and not np.isin(ids, [161, 162]).any()
            positions, = np.nonzero((ids == 17) | (ids == 18))
            if not len(positions):
                continue
            count += len(positions)
            blocks = bytearray(ids)
            data = bytearray(section["Data"])
            for pos in positions.tolist():
                shift = (pos & 1) * 4
                target = swap[(data[pos // 2] >> shift) & 3]
                if target >= 4:
                    blocks[pos] = 162 if blocks[pos] == 17 else 161
                data[pos // 2] = (data[pos // 2] & ~(3 << shift)) | ((target & 3) << shift)
            section["Blocks"] = nbt.ByteArray(memoryview(blocks).cast("b"))
            section["Data"] = nbt.ByteArray(memoryview(data).cast("b"))
        if count:
            assert canonical(parse(changed[i][1])) == canonical(expected), i
            assert canonical(parse(reverted[i][1])) == original, i
            total += count
        else:
            assert raw[i] == changed[i] == reverted[i], i
    return total


def check_generation(rust, java, world, region, raw):
    """In 1.13.2 neighboring chunks can be at different generation stages."""
    from validate_heights_113 import packed

    def unpack(words, bits, count):
        # Pre-1.16 values may straddle a word boundary.
        data = np.frombuffer(np.asarray(words, dtype="<i8").tobytes(), dtype=np.uint8)
        bits_le = np.unpackbits(data, bitorder="little")[:count * bits].reshape(count, bits)
        return bits_le @ (1 << np.arange(bits))

    fixed, again = world.parent / "fixed", world.parent / "again"
    for src, dst in ((world, fixed), (fixed, again)):
        run(*rust, "-m", "change", "-w", src, "-o", dst, "--fields", "FixHeightmaps=true")
    result = {i: (stamp, record) for i, stamp, record in records(fixed / region)}
    assert raw.keys() == result.keys()
    assert result == {i: (stamp, record) for i, stamp, record in records(again / region)}
    completed = {}
    empty, forest, changed, columns = set(), set(), 0, 0
    for i, (stamp, record) in raw.items():
        assert result[i][0] == stamp
        expected = parse(record)
        level = expected["Level"]
        if 4 in np.asarray(level["Biomes"]):
            forest.add(i)
        if level["Status"] in ("fullchunk", "postprocessed"):
            completed[i % 32 - 32, i // 32 - 32] = str(level["Status"])
        if level["Status"] == "empty":
            assert not level["Sections"] and len(level["Biomes"]) == 0
            empty.add(i)
        if level["Status"] != "postprocessed":
            # Includes generation-only maps, four live maps before lighting,
            # complete maps and the three empty structure placeholders.
            assert raw[i] == result[i], i
            continue
        # This fixture has trees extending above the stored light heights.
        # Derive the missing canopy from the untouched palette and indices.
        maps = level["Heightmaps"]
        old = unpack(maps["LIGHT_BLOCKING"], 9, 256)
        tops = old.copy()
        for section in level["Sections"]:
            palette = section.get("Palette", [])
            leaves = [n for n, state in enumerate(palette) if state["Name"].endswith("_leaves")]
            if not leaves:
                continue
            indices = unpack(section["BlockStates"], max(4, (len(palette) - 1).bit_length()), 4096)
            pos, = np.nonzero(np.isin(indices, leaves))
            np.maximum.at(tops, pos % 256, int(section["Y"]) * 16 + pos // 256 + 1)
        if np.array_equal(old, tops):
            assert raw[i] == result[i], i
            continue
        columns += np.count_nonzero(old != tops)
        changed += 1
        maps["LIGHT_BLOCKING"] = packed(tops, 9)
        assert canonical(expected) == canonical(parse(result[i][1])), i
    assert (len(empty), changed, columns) == (3, 22, 229)

    # Use occupied slots from the unmodified header, including unfinished
    # neighbors. Only completed chunks qualify as centers of a neighborhood.
    occupied = {(i % 32 - 32, i // 32 - 32) for i in raw}
    border = {
        (x, z): sum((x + dx, z + dz) not in occupied
                    for dx in (-1, 0, 1) for dz in (-1, 0, 1))
        for x, z in completed
    }
    assert len(border) == 75
    for missing, count in [(0, 50), (3, 25)]:
        expected = {f"-1;-1;{x};{z}" for (x, z), value in border.items() if value == missing}
        assert len(expected) == count
        out = world.parent / f"border-{missing}.csv"
        run(*rust, "-m", "select", "-w", world, "-q", f"Border = {missing}", "-o", out)
        assert sorted(out.read_text().splitlines()) == sorted(expected)
    for stage, count in [("postprocessed", 46), ("fullchunk", 29)]:
        expected = {f"-1;-1;{x};{z}" for (x, z), value in completed.items() if value == stage}
        assert len(expected) == count
        for label, cmd in (("rust", rust), ("java", java)):
            if not cmd:
                continue
            out = world.parent / f"{label}-{stage}.csv"
            run(*cmd, "-m", "select", "-w", world, "-q", f"Status = {stage}", "-o", out,
                "--process-threads", "1")
            assert sorted(out.read_text().splitlines()) == sorted(expected)
    print(f"Verified border counts on {len(border)} completed chunks")

    assert len(forest) == 135
    for label, cmd in (("rust", rust), ("java", java)):
        if not cmd:
            continue
        # A negated membership filter also includes unoccupied region slots.
        for op, wanted in (("contains", forest), ("!contains", set(range(1024)) - forest)):
            out = world.parent / f"{label}-{op}.csv"
            run(*cmd, "-m", "select", "-w", world, "-q", f"Biome {op} forest", "-o", out,
                "--process-threads", "1")
            expected = {f"-1;-1;{i % 32 - 32};{i // 32 - 32}" for i in wanted}
            assert sorted(out.read_text().splitlines()) == sorted(expected), (label, op)

    for force in (False, True):
        out = world.parent / ("forced" if force else "biomes")
        run(*rust, "-m", "change", "-w", world, "-o", out, "--fields", "Biome=desert",
            *(["--force"] if force else []))
        edited = {i: (stamp, record) for i, stamp, record in records(out / region)}
        assert raw.keys() == edited.keys()
        for i, (stamp, record) in raw.items():
            if i in empty and not force:
                assert raw[i] == edited[i]
                continue
            expected = parse(record)
            expected["Level"]["Biomes"] = nbt.IntArray([2] * 256)
            assert edited[i][0] == stamp and canonical(expected) == canonical(parse(edited[i][1])), i
    print(f"Verified {len(empty)} empty chunks, {columns} canopy heights and both biome edits")


def check_numeric_fields(rust, world, region, raw):
    """Verify an exact byte edit on the pinned regions, including legacy Level."""
    target = world.parent / "numbers"
    again = world.parent / "numbers-repeat"
    fields = "InhabitedTime=39,LastUpdate=4425354,DataVersion=4321"
    for src, dst in ((world, target), (target, again)):
        run(*rust, "-m", "change", "-w", src, "-o", dst, "--fields", fields)
    edited = {i: (stamp, record) for i, stamp, record in records(target / region)}
    assert raw.keys() == edited.keys()
    assert edited == {i: (stamp, record) for i, stamp, record in records(again / region)}
    versions = 0
    for slot, (stamp, record) in raw.items():
        saved_stamp, saved = edited[slot]
        assert stamp == saved_stamp
        root = parse(record)
        body = root.get("Level", root)
        # All pinned records use zlib. Compute the expected byte changes in the
        # original payload so a reordered key or retyped empty list fails too.
        payload = zlib.decompress(record[5:])
        expected = bytearray(payload)
        for owner, key, tag, fmt, replacement in (
            (root, "DataVersion", nbt.Int, ">i", 4321),
            (body, "InhabitedTime", nbt.Long, ">q", 39),
            (body, "LastUpdate", nbt.Long, ">q", 4425354),
        ):
            if key == "DataVersion":
                if key not in owner:
                    continue
                versions += 1
            assert isinstance(owner[key], tag)
            header = struct.pack(">BH", tag.tag_id, len(key)) + key.encode("ascii")
            field = header + struct.pack(fmt, owner[key])
            assert payload.count(field) == 1, (region, slot, key)
            offset = payload.index(field) + len(header)
            struct.pack_into(fmt, expected, offset, replacement)
        assert zlib.decompress(saved[5:]) == expected, (region, slot)
    print(f"Verified {len(raw)} counter pairs, {versions} versions and a second save")


def check(folder, sample, rust, java, views, numeric_fields=False):
    original = sample.read_bytes()
    blob = hashlib.sha1(f"blob {len(original)}\0".encode() + original).hexdigest()
    expected_blob, digest = SAMPLES[sample.parent.name]
    assert blob == expected_blob, f"Unexpected file {sample}"
    world = folder / "test"
    region = Path("region") / sample.name
    (world / "region").mkdir(parents=True)
    (world / region).write_bytes(original)
    _, rx, rz = sample.stem.split(".")
    left, top = int(rx) * 32, int(rz) * 32
    raw = {i: (stamp, record) for i, stamp, record in records(world / region)}
    boundary = left + sorted(i % 32 for i in raw)[len(raw) // 2]
    excluded = top + 14
    wanted = set()
    for i, (_, record) in raw.items():
        root = parse(record)
        pos = root.get("Level", root)
        x, z = left + i % 32, top + i // 32
        assert (pos["xPos"], pos["zPos"]) == (x, z)
        if x <= boundary and z != excluded:
            wanted.add(f"{rx};{rz};{x};{z}")
    assert 0 < len(wanted) < len(raw)
    expr = f"xPos <= {boundary} AND zPos != {excluded}"
    scope = folder / "all.csv"
    scope.write_text(f"{rx};{rz}\n", encoding="ascii")
    for name, cmd in (("rust", rust), ("java", java)):
        if not cmd:
            continue
        cache = folder / name
        cache.mkdir()
        os.environ.update(APPDATA=str(cache), LOCALAPPDATA=str(cache))
        out = folder / f"{name}.csv"
        run(*cmd, "-m", "select", "-w", world, "-q", expr, "-o", out, "--process-threads", "1")
        rows = out.read_text().splitlines()
        assert sorted(rows) == sorted(wanted), (name, expr, len(rows), len(wanted))
        image = render(cmd, folder, name, scope, world)
        assert hashlib.sha256(image).hexdigest() == digest, (sample, name, "different pixels")
        if views:
            for view, flags in VIEWS.items():
                # Give each set of render settings an empty application cache.
                isolated = cache / view
                isolated.mkdir()
                with patch.dict(os.environ, APPDATA=str(isolated), LOCALAPPDATA=str(isolated)):
                    image = render(cmd, isolated, name, scope, world, flags)
                actual = hashlib.sha256(image).hexdigest()
                assert actual == views[sample.parent.name, view], (sample, name, view, actual)
    tree_counts = {"1.8.9": 56_742, "1.9": 7_545, "1.11.2": 3_099, "1.12.2": 26_465}
    if sample.parent.name == "1.13.2":
        check_generation(rust, java, world, region, raw)
    if sample.parent.name in tree_counts:
        # These numeric chunks already contain the original light heights.
        # A repair must be a no-op, including snowy columns in 1.11.2.
        repaired = folder / "repaired"
        run(*rust, "-m", "change", "-w", world, "-o", repaired, "--fields", "FixHeightmaps=true")
        assert raw == {i: (stamp, record) for i, stamp, record in records(repaired / region)}, sample
        assert check_trees(rust, world, region, raw) == tree_counts[sample.parent.name], sample
    changed = folder / "changed"
    run(*rust, "-m", "change", "-s", folder / "rust.csv", "-w", world,
        "-o", changed, "--fields", "InhabitedTime=424242")
    result = {i: (stamp, record) for i, stamp, record in records(changed / region)}
    assert raw.keys() == result.keys()
    for i, (stamp, record) in raw.items():
        time, updated = result[i]
        assert stamp == time
        x, z = left + i % 32, top + i // 32
        if f"{rx};{rz};{x};{z}" not in wanted:
            assert record == updated
            continue
        expected = parse(record)
        expected.get("Level", expected)["InhabitedTime"] = nbt.Long(424242)
        assert canonical(parse(updated)) == canonical(expected), (sample.name, i)
    if numeric_fields:
        check_numeric_fields(rust, world, region, raw)
    assert (world / region).read_bytes() == original and sample.read_bytes() == original
    print(sample.parent.name, len(wanted), "changed of", len(raw), "chunks verified", flush=True)
    return len(wanted), len(raw)


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser()
    parser.add_argument("exe", type=Path)
    parser.add_argument("fixtures", type=Path)
    parser.add_argument("--jar", type=Path)
    parser.add_argument("--javafx")
    parser.add_argument("--numeric-fields", action="store_true",
                        help="Check byte-exact version and counter edits and a second save")
    parser.add_argument("--views", action="store_true",
                        help="Also verify height, layer, cave, water and altitude settings")
    args = parser.parse_args()
    views = reference_views() if args.views else None
    rust = [args.exe.resolve()]
    mods = ["--module-path", args.javafx, "--add-modules", "javafx.controls,javafx.swing"] if args.javafx else []
    java = ["java", *mods, "-jar", args.jar.resolve()] if args.jar else None
    edited = checked = 0
    for version in SAMPLES:
        sample, = (args.fixtures / version).glob("*.mca")
        with TemporaryDirectory(prefix=f"provider-{version}-") as tmp, patch.dict(os.environ):
            count, total = check(Path(tmp), sample, rust, java, views, args.numeric_fields)
            edited += count
            checked += total
    print(f"Verified {edited:,} edits and {checked - edited:,} untouched records "
          f"across {len(SAMPLES)} regions and {len(SAMPLES) + len(views or {})} maps")


if __name__ == "__main__":
    main()
