"""Read pinned FastNBT test chunks and compare Rust and Java on temporary copies.

Use Python 3.10+, nbtlib, NumPy and Pillow. Supply the path to a directory
containing the files below, or to the pinned fastnbt repository checkout.
https://github.com/owengage/fastnbt/tree/60c7ee0de70c7ce6bfffc553fe372f834c3b32e9
"""
import argparse
import hashlib
import io
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import zlib

import nbtlib as nbt
import numpy as np

from validate_anvil import parse, records, REGION
from validate_scripts import canonical, run


BLOBS = {
    "fastanvil/resources/1.12.chunk": "c557033db76d27c9b8500c6bc6eef7ef2407b4e9",
    "fastanvil/resources/1.17.0.chunk": "ecf9876ac43527e771cab29e002c91194684f9ca",
    "fastanvil/resources/1.17.1-custom-heights.chunk": "2df76633408b3032eb2f69757eaab6b27e50d8d4",
    "fastanvil/resources/1.17.1.chunk": "a26c671d9ba7572f48277e29bf1be3857b57a518",
    "fastanvil/resources/chunk.nbt": "4eee1b0468fd96e6325a4906ac163d1d70a2306b",
    "fastanvil/resources/forge-1.20.1.nbt": "c1483fbdace4f462eb66f062fa7b5e41912dc7e8",
    "fastnbt/src/test/resources/chunk1.14.nbt": "6f19ccfa8860ef4b94c17a5b827c4da11deacfb1",
}


def fixture(data, x, z):
    """Place the unmodified binary NBT in one 0,0 region."""
    assert 0 <= x < 32 and 0 <= z < 32
    payload = b"\x02" + zlib.compress(data)
    record = struct.pack(">I", len(payload)) + payload
    sectors = (len(record) + 4095) // 4096
    header = bytearray(8192)
    i = x + 32 * z
    struct.pack_into(">I", header, 4 * i, (2 << 8) + sectors)
    struct.pack_into(">I", header, 4096 + 4 * i, 1700000000)
    return header + record.ljust(sectors * 4096, b"\0")


def repeat_terrain(chunk, count):
    """Lay out modern terrain and its scheduled block and fluid ticks in region 0,0."""
    assert 1 <= count <= 1024
    data = bytearray(8192)
    for i in range(count):
        x, z = i % 32, i // 32
        chunk["xPos"], chunk["zPos"] = nbt.Int(x), nbt.Int(z)
        for key in ("block_ticks", "fluid_ticks"):
            for tick in chunk.get(key, ()):
                tick["x"] = nbt.Int(16 * x + (tick["x"] & 15))
                tick["z"] = nbt.Int(16 * z + (tick["z"] & 15))
        buf = io.BytesIO()
        chunk.write(buf)
        one = fixture(buf.getvalue(), x, z)
        sectors = len(one) // 4096 - 2
        assert 1 <= sectors <= 255
        struct.pack_into(">I", data, i * 4, (len(data) // 4096 << 8) | sectors)
        struct.pack_into(">I", data, 4096 + i * 4, 1700000000)
        data.extend(one[8192:])
    return bytes(data)


def render(cmd, name, src, scope, *, columns=1, layer=None):
    from PIL import Image

    png = src.parent / (name + ".png")
    cache = src.parent / (name + "-cache")
    cache.mkdir()
    os.environ.update(APPDATA=str(cache), LOCALAPPDATA=str(cache))
    flags = () if layer is None else ("--render-height", str(layer), "--render-layer-only")
    run(*cmd, "-m", "image", "-s", scope, "-w", src, "--process-threads", "1", "-o", png, *flags)
    with Image.open(png) as image:
        assert image.size == (columns * 16, 16)
        pixels = np.asarray(image.convert("RGBA"))
        assert pixels[..., 3].any(), "empty preview"
        return pixels


def verify_tints(src, raw, x, z, scope, rust, java, images):
    # Java 2.9's ChunkRenderer_20w17a.getBiome returns zero if the array
    # length differs from 1024. Compare each renderer against the other
    # with just the grid size or the constant biome ID changed on a copy.
    root = nbt.File.parse(io.BytesIO(raw))
    assert set(root["Level"]["Biomes"]) == {19}
    assert len(root["Level"]["Biomes"]) == 2560
    # Give the underground half of the occupied terrain a different
    # biome. Reading Y as an unsigned distance from zero would tint the
    # whole surface with the underground biome.
    varied = src.parent / "different-underground-biome"
    run(*rust, "-m", "fixture", "--side", "1", "-o", varied)
    biomes = np.asarray(root["Level"]["Biomes"]).copy()
    biomes[:8 * 64] = 0
    root["Level"]["Biomes"] = nbt.IntArray(biomes)
    buf = io.BytesIO()
    root.write(buf)
    (varied / REGION).write_bytes(fixture(buf.getvalue(), x, z))
    assert np.array_equal(render(rust, "varied", varied, scope), images[0])
    root = shifted_grid(raw)
    for name, cmd, biome, expected in (
        ("java-id19", java, 19, images[0]),
        ("rust-id0", rust, 0, images[1]),
    ):
        control = src.parent / (name + "-world")
        run(*rust, "-m", "fixture", "--side", "1", "-o", control)
        root["Level"]["Biomes"] = nbt.IntArray(np.full(1024, biome, dtype=np.int32))
        buf = io.BytesIO()
        root.write(buf)
        (control / REGION).write_bytes(fixture(buf.getvalue(), x, z))
        actual = render(cmd, name, control, scope)
        assert np.array_equal(actual, expected), (name, "unexplained differences")
    mismatch = np.any(images[0] != images[1], axis=2)
    assert mismatch.sum() == 117
    print("117 custom-height pixels differ. All three biome controls match all 256 pixels.")


def check_missing_biomes(src, raw, damaged, x, z, rust):
    # Keep WORLD_SURFACE as evidence of the original bottom. The missing
    # ocean floor must be rebuilt with the same origin and packing width.
    root = src.parent
    source = root / "missing-biomes"
    (source / REGION).parent.mkdir(parents=True)
    chunk = nbt.File.parse(io.BytesIO(damaged))
    del chunk["Level"]["Biomes"]
    buf = io.BytesIO()
    chunk.write(buf)
    before = fixture(buf.getvalue(), x, z)
    (source / REGION).write_bytes(before)
    expected = nbt.File.parse(io.BytesIO(raw))
    level = expected["Level"]
    size = len(level.pop("Biomes"))
    assert "yPos" not in level and size == 64 * len(level["PostProcessing"])
    # Bedrock at the bottom of each of these samples has no biome tint.
    # Check the actual rendered layer, including Y=-128 on both shifted copies.
    bottom = 16 * min(int(s["Y"]) for s in level["Sections"] if "Palette" in s)
    scope = root / "floor.csv"
    scope.write_text(f"0;0;{x};{z}\n", encoding="ascii")
    control = render(rust, "floor-control", src, scope, layer=bottom)
    floor = render(rust, "floor-no-grid", source, scope, layer=bottom)
    assert np.all(control[..., 3] == 255) and np.array_equal(control, floor)
    assert (source / REGION).read_bytes() == before
    print(f"Matched 256 floor pixels at Y={bottom} without biome data")
    for force in (False, True):
        dest = root / ("created-grid" if force else "kept-absent")
        args = [*rust, "-m", "change", "-w", source, "-o", dest, "--fields", "Biome=desert,FixHeightmaps=true"]
        if force:
            args.append("--force")
            level["Biomes"] = nbt.IntArray(np.full(size, 2, dtype=np.int32))
        run(*args)
        (slot, stamp, saved), = records(dest / REGION)
        assert slot == x + 32 * z and int.from_bytes(stamp, "big") == 1700000000
        assert canonical(parse(saved)) == canonical(expected), (size, force)
        assert (source / REGION).read_bytes() == before
    print(f"Restored heightmaps with {size} biome cells missing and with forced creation")


def check_heightmaps(src, raw, x, z, rust, *, shifted=False):
    expected = nbt.File.parse(io.BytesIO(raw))
    level = expected.get("Level", expected)
    root = src.parent
    pristine = root / "pristine"
    run(*rust, "-m", "change", "-w", src, "-o", pristine, "--fields", "FixHeightmaps=true")
    assert list(records(src / REGION)) == list(records(pristine / REGION))
    damaged = root / "damaged"
    (damaged / REGION).parent.mkdir(parents=True)
    damaged_root = nbt.File.parse(io.BytesIO(raw))
    changed = damaged_root.get("Level", damaged_root)
    field = changed["Heightmaps"]["OCEAN_FLOOR"] if "Heightmaps" in changed else changed["HeightMap"]
    assert np.any(np.asarray(field))
    if "Heightmaps" in changed:
        changed["Heightmaps"]["OCEAN_FLOOR"] = nbt.LongArray(np.zeros(len(field), np.int64))
    else:
        changed["HeightMap"] = nbt.IntArray(np.zeros(len(field), np.int32))
    buf = io.BytesIO()
    damaged_root.write(buf)
    (damaged / REGION).write_bytes(fixture(buf.getvalue(), x, z))
    repaired = root / "repaired"
    run(*rust, "-m", "change", "-w", damaged, "-o", repaired, "--fields", "FixHeightmaps=true")
    (slot, timestamp, payload), = records(repaired / REGION)
    assert slot == x + 32 * z and int.from_bytes(timestamp, "big") == 1700000000
    assert canonical(parse(payload)) == canonical(expected), "height repair changed unrelated tags"
    print("Verified pristine chunk record and restored a damaged heightmap")
    if expected["DataVersion"] in (2724, 2730):
        check_missing_biomes(src, raw, buf.getvalue(), x, z, rust)
    if not shifted and len(level.get("Biomes", [])) != 2560:
        return
    # One conflicting column must prevent guessing a grid offset, even
    # though all the remaining columns agree on section -8.
    surface = np.asarray(changed["Heightmaps"]["WORLD_SURFACE"]).copy()
    bits = 9 if shifted else 10
    surface[-1] = int(surface[-1]) ^ (1 << (bits * (255 % (64 // bits))))
    changed["Heightmaps"]["WORLD_SURFACE"] = nbt.LongArray(surface)
    buf = io.BytesIO()
    damaged_root.write(buf)
    before = fixture(buf.getvalue(), x, z)
    (damaged / REGION).write_bytes(before)
    refused = root / "ambiguous"
    try:
        run(*rust, "-m", "change", "-w", damaged, "-o", refused, "--fields", "FixHeightmaps=true")
    except RuntimeError as exc:
        assert "custom biome grid origin" in str(exc), exc
    else:
        raise AssertionError("contradictory origin was accepted")
    assert not refused.exists() and (damaged / REGION).read_bytes() == before


def shifted_grid(raw):
    # The 1.17.1 sample has no terrain above section 5. Keep the bottom
    # 16 sections (-8..7) and the original origin. The resulting grid has
    # the same length as an ordinary overworld but starts at Y=-128.
    chunk = nbt.File.parse(io.BytesIO(raw))
    level = chunk["Level"]
    assert "yPos" not in level and max(s["Y"] for s in level["Sections"]) < 8
    del level["PostProcessing"][16:]
    level["Biomes"] = nbt.IntArray(np.asarray(level["Biomes"])[:1024].copy())
    for key, words in level["Heightmaps"].items():
        # Repack all 256 relative heights from 10 to 9 bits without
        # changing a single value. Neither layout straddles a long.
        packed = [0] * 37
        for i in range(256):
            height = (int(words[i // 6]) >> (10 * (i % 6))) & 1023
            assert height <= 256
            packed[i // 7] |= height << (9 * (i % 7))
        level["Heightmaps"][key] = nbt.LongArray(packed)
    return chunk


def check_bounded_grid(src, raw, x, z, scope, rust):
    """Both ends of a custom dimension are known, even without WORLD_SURFACE."""
    original = nbt.File.parse(io.BytesIO(raw))["Level"]
    for layers in (16, 40):
        for biomes in (True, False):
            root = src.parent / f"bounded-{layers}-{biomes}"
            source = root / "input"
            (source / REGION).parent.mkdir(parents=True)
            chunk = shifted_grid(raw) if layers == 16 else nbt.File.parse(io.BytesIO(raw))
            level = chunk["Level"]
            top = layers - 9
            assert max(s["Y"] for s in level["Sections"]) < top
            level["Sections"].append(nbt.Compound({
                "Y": nbt.Byte(top),
                "Palette": nbt.List[nbt.Compound]([nbt.Compound({"Name": nbt.String("minecraft:stone")})]),
                "BlockStates": nbt.LongArray(np.zeros(256, np.int64)),
            }))
            level.pop("Heightmaps")
            if not biomes:
                del level["Biomes"]
            buf = io.BytesIO()
            chunk.write(buf)
            before = fixture(buf.getvalue(), x, z)
            (source / REGION).write_bytes(before)
            fixed = root / "repaired"
            run(*rust, "-m", "change", "-w", source, "-o", fixed, "--fields", "FixHeightmaps=true")
            (idx, stamp, record), = records(fixed / REGION)
            assert idx == x + z * 32 and int.from_bytes(stamp, "big") == 1700000000
            rebuilt = parse(record)
            maps = rebuilt["Level"].pop("Heightmaps")
            assert canonical(rebuilt) == canonical(chunk)
            assert maps.keys() == original["Heightmaps"].keys()
            bits = 9 if layers == 16 else 10
            per = 64 // bits
            expected = [0] * ((256 + per - 1) // per)
            for i in range(256):
                expected[i // per] |= (16 * layers) << (bits * (i % per))
            for name, values in maps.items():
                assert list(values) == expected, (layers, biomes, name)

            for height in (-128, 16 * (top + 1) - 1):
                direct = render(rust, f"direct-{height}", source, scope, layer=height)
                restored = render(rust, f"fixed-{height}", fixed, scope, layer=height)
                assert np.all(direct[..., 3] == 255) and np.array_equal(direct, restored)
            # Clearing the upper bound must leave the remaining sparse
            # terrain locatable at the original height, even on a second edit.
            trimmed = root / "trimmed"
            run(*rust, "-m", "change", "-w", source, "-o", trimmed, "--fields", f"DeleteSections={top}")
            (_, _, payload), = records(trimmed / REGION)
            result = parse(payload)["Level"]
            old = shifted_grid(raw)["Level"] if layers == 16 else original
            assert canonical(result["Heightmaps"]) == canonical(old["Heightmaps"])
            assert "yPos" not in result and ("Biomes" in result) == biomes
            if biomes:
                assert np.array_equal(result["Biomes"], old["Biomes"])
            repeat = root / "repeat"
            run(*rust, "-m", "change", "-w", trimmed, "-o", repeat, "--fields", "FixHeightmaps=true")
            assert list(records(trimmed / REGION)) == list(records(repeat / REGION))
            assert (source / REGION).read_bytes() == before
            print(f"Matched both boundaries and repaired all four maps across {layers} layers, biomes={biomes}")


def check_shifted_grid(src, raw, x, z, scope, rust, expected):
    chunk = shifted_grid(raw)
    # Sampling from Y=0 would use the wrong biome at the surface.
    chunk["Level"]["Biomes"][:512] = 0
    buf = io.BytesIO()
    chunk.write(buf)
    sample = src.parent / "shifted" / "sample"
    sample.parent.mkdir()
    run(*rust, "-m", "fixture", "--side", "1", "-o", sample)
    original = fixture(buf.getvalue(), x, z)
    (sample / REGION).write_bytes(original)
    pixels = render(rust, "shifted", sample, scope)
    mismatch = np.any(pixels != expected, axis=2).sum()
    assert not mismatch, (int(mismatch), "pixels changed after trimming empty top sections")
    check_heightmaps(sample, buf.getvalue(), x, z, rust, shifted=True)
    assert (sample / REGION).read_bytes() == original
    print("Shifted 1024-cell grid preserved all 256 pixels and all four heightmaps")


def check_lilac(src, raw, rust, java):
    # FastAnvil's 1.12 chunk has a single lilac at local X=5, Z=9. Its
    # upper metadata is 10 even though the lower variant is 1, not 2.
    expected = nbt.File.parse(io.BytesIO(raw))
    body = expected["Level"]
    sections = {int(sec["Y"]): sec for sec in body["Sections"]}
    sec = sections[3]
    for name in ("Blocks", "Data"):
        sec[name] = sec[name].copy()
    slots = [(y % 16) * 256 + 9 * 16 + 5 for y in (58, 59)]
    for i, meta in zip(slots, [1, 10], strict=True):
        assert int(sec["Blocks"][i]) & 255 == 175
        assert int(sec["Data"][i // 2]) >> 4 & 15 == meta
        sec["Blocks"][i] = 0
        sec["Data"][i // 2] = int(sec["Data"][i // 2]) & 15
    body.pop("LightPopulated")
    for layer in sections.values():
        layer.pop("BlockLight")
        layer.pop("SkyLight")
    for name, count in (("lilac", 2), ("tall_grass", 0)):
        total = subprocess.check_output([*rust, "-m", "sum", "-w", src, "--overlay-type",
                                         "#Blocks", "--overlay-data", name], timeout=60)
        assert int(total) == count, (name, total)
    dst = src.parent / "lilac"
    change = ["-m", "change", "--fields", 'ReplaceBlocks="lilac=air"']
    run(*rust, "-w", src, *change, "-o", dst)
    (idx, stamp, record), = records(dst / REGION)
    assert idx == 224 and int.from_bytes(stamp, "big") == 1700000000
    assert canonical(parse(record)) == canonical(expected)
    print("Counted and removed both lilac halves and checked all remaining 1.12 data")
    if java:
        copy = src.parent / "java-lilac"
        shutil.copytree(src, copy)
        run(*java, "-w", copy, *change)
        (_, _, record), = records(copy / REGION)
        layer = next(s for s in parse(record)["Level"]["Sections"] if s["Y"] == 3)
        print("Java lilac block IDs after removal", [int(layer["Blocks"][i]) & 255 for i in slots])


def validate(src, raw, rust, java):
    expected = nbt.File.parse(io.BytesIO(raw))
    data = expected.get("Level", expected)
    x, z = int(data["xPos"]), int(data["zPos"])
    version = int(expected["DataVersion"])
    root = src.parent
    run(*rust, "-m", "fixture", "--side", "1", "-o", src)
    original = fixture(raw, x, z)
    (src / REGION).write_bytes(original)
    check_heightmaps(src, raw, x, z, rust)
    if version == 1139:
        check_lilac(src, raw, rust, java)
    scope = root / "scope.csv"
    row = f"0;0;{x};{z}"
    scope.write_text(row + "\n", encoding="ascii")
    dst = root / "changed"
    run(*rust, "-m", "change", "-s", scope, "-w", src, "-o", dst, "--fields", "InhabitedTime=424242")
    (idx, timestamp, edited), = records(dst / REGION)
    assert idx == z * 32 + x and int.from_bytes(timestamp, "big") == 1700000000
    data["InhabitedTime"] = nbt.Long(424242)
    actual = parse(edited)
    assert canonical(actual) == canonical(expected), "Unexpected tag changes"
    print("Verified one-field change at", x, z, "DataVersion", version, flush=True)
    if len(data.get("Biomes", [])) == 2560:
        matches = root / "taiga.csv"
        run(*rust, "-m", "select", "-w", src, "-q", "Biome contains taiga_hills", "-o", matches)
        assert matches.read_text().splitlines() == [row]
    images = []
    for name, cmd in (("rust", rust), ("java", java)):
        if not cmd:
            continue
        out = root / (name + ".csv")
        query = f"DataVersion = {version} AND InhabitedTime = 424242"
        run(*cmd, "-m", "select", "-w", dst, "-q", query, "--process-threads", "1", "-o", out)
        assert out.read_text().splitlines() == [row], (name, query, out.read_text()[:100])
        images.append(render(cmd, name, src, scope))
    assert (src / REGION).read_bytes() == original
    if len(data.get("Biomes", [])) == 2560:
        check_shifted_grid(src, raw, x, z, scope, rust, images[0])
        check_bounded_grid(src, raw, x, z, scope, rust)
    if len(images) == 2:
        if len(data.get("Biomes", [])) == 2560:
            verify_tints(src, raw, x, z, scope, rust, java, images)
            return
        mismatch = np.any(images[0] != images[1], axis=2)
        if mismatch.any():
            a = tuple(np.argwhere(mismatch)[0])
            raise AssertionError((int(mismatch.sum()), "different pixels", images[0][a], images[1][a]))
        print("Selection and all 256 RGBA pixels match Java")


def check_columns(root, rust, java):
    # 1.14.4 stores a biome per column as 256 ints. Adjacent X positions
    # in each group of four must not inherit the same sampled tint.
    scope = root / "scope.csv"
    scope.write_text("0;0;0;0\n", encoding="ascii")
    src = root / "columns"
    run(*rust, "-m", "fixture", "--side", "1", "-o", src)
    section = nbt.Compound({
        "Y": nbt.Byte(4),
        "BlockStates": nbt.LongArray(np.zeros(256, np.int64)),
        "Palette": nbt.List[nbt.Compound]([nbt.Compound({"Name": nbt.String("minecraft:grass_block")})]),
    })
    ids = np.tile([4, 19], 128).astype(np.int32)
    level = nbt.Compound({
        "Biomes": nbt.IntArray(ids), "xPos": nbt.Int(0), "zPos": nbt.Int(0),
        "Status": nbt.String("full"), "Sections": nbt.List[nbt.Compound]([section]),
    })
    buf = io.BytesIO()
    nbt.File({"DataVersion": nbt.Int(1976), "Level": level}).write(buf)
    (src / REGION).write_bytes(fixture(buf.getvalue(), 0, 0))
    result = render(rust, "columns-rust", src, scope)
    if java:
        reference = render(java, "columns-java", src, scope)
        count = np.any(result != reference, axis=2).sum()
        assert count == 0, f"1.14.4 biome columns differ in {count} pixels"
    assert not np.array_equal(result[5, 4], result[5, 5])
    print("Verified alternating 1.14.4 column tints")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("fixtures", type=Path)
    parser.add_argument("--jar", type=Path)
    parser.add_argument("--javafx")
    args = parser.parse_args()
    rust = [args.exe.resolve()]
    java = []
    if args.jar:
        java.append("java")
        if args.javafx:
            java.extend(["--module-path", args.javafx, "--add-modules", "javafx.controls,javafx.swing"])
        java.extend(["-jar", args.jar.resolve()])
    failed = []
    for relative, blob in BLOBS.items():
        path = args.fixtures / relative
        if not path.is_file():
            path = args.fixtures / path.name
        raw = path.read_bytes()
        assert hashlib.sha1(f"blob {len(raw)}\0".encode() + raw).hexdigest() == blob, path
        print(path.name)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            os.environ.update(APPDATA=tmp, LOCALAPPDATA=tmp)
            try:
                validate(root / "sample", raw, rust, java)
            except Exception as exc:
                print(type(exc).__name__, str(exc)[-500:])
                failed.append(path.name)
        assert raw == path.read_bytes()
    with tempfile.TemporaryDirectory() as tmp:
        os.environ.update(APPDATA=tmp, LOCALAPPDATA=tmp)
        check_columns(Path(tmp), rust, java)
    if failed:
        raise SystemExit(f"Failed checks for {failed}")


if __name__ == "__main__":
    main()
