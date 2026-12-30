"""Compare maps, selected coordinates and edited records on two public regions.

Use Python 3.10+, NumPy, nbtlib 2.0.4 and Pillow. Pass the assets directory
from Wurstmineberg/rust-anvil (MIT) at the revision below. All CLI and Java
inputs are temporary copies. No test saves are distributed with the app.
https://github.com/wurstmineberg/rust-anvil/tree/8e76a37d0bf1e804b7d1cd1ef5ebca0abc56daba/assets
"""

import argparse
import hashlib
import os
from pathlib import Path
import tempfile

import nbtlib

from validate_anvil import parse, records
from validate_scripts import canonical, run

# rx, rz, minimum ticks, expected matches, SHA-256 of the entire source file
SAMPLES = [
    (11, -5, 900, 82, "f573c042356f686a6fab84a7d709dd0b8b4beb1bfd6403cd3f117ac38f598048"),
    (8, -9, 120000, 814, "4677fd69ca37c27a2f226ccd6bf9f3f372ae79cb7c4ca63727eebc7416c92c6e"),
]


def stage_sample(assets, src, rx, rz, threshold, count, digest):
    """Verify a pinned region, copy it and calculate exact matches independently."""
    relative = Path("region") / f"r.{rx}.{rz}.mca"
    data = (assets / relative.name).read_bytes()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"Expected the pinned rust-anvil sample for {relative.name}")
    (src / relative).parent.mkdir(parents=True, exist_ok=True)
    (src / relative).write_bytes(data)
    coords = set()
    total = 0
    for i, _, raw in records(src / relative):
        total += 1
        chunk = parse(raw)
        level = chunk.get("Level", chunk)
        x, z = rx * 32 + i % 32, rz * 32 + i // 32
        if (level["xPos"], level["zPos"]) != (x, z):
            raise ValueError(f"Unexpected coordinates in {relative} at {i}")
        if level["InhabitedTime"] >= threshold:
            coords.add((x, z))
    if total != 1024 or len(coords) != count:
        raise ValueError(f"Unexpected chunk or match count in {relative}")
    return relative, coords


def check_map(root, src, scope, tool, name, threshold, expected):
    from PIL import Image

    cache = root / f"{name}-cache"
    cache.mkdir()
    os.environ.update(APPDATA=str(cache), LOCALAPPDATA=str(cache))
    csv = root / f"{name}.csv"
    png = root / f"{name}.png"
    common = ["-w", src, "--process-threads", "1"]
    run(*tool, *common, "-m", "select", "-q", f"InhabitedTime >= {threshold}", "-o", csv)
    assert sorted(csv.read_text(encoding="utf-8").splitlines()) == sorted(expected), name
    run(*tool, *common, "-m", "image", "-s", scope, "-o", png)
    with Image.open(png) as image:
        assert image.size == (512, 512)
        pixels = image.convert("RGBA")
        assert pixels.getbbox()
        return pixels.tobytes()


def check_script_overlay(root, src, scope, rust, threshold, plain):
    """Compare a native script with the built-in metric on both storage layouts."""
    from PIL import Image

    script = root / "activity.rhai"
    script.write_text('def root = region.getCompoundOrDefault("Level", region);\n'
                      'return root.getLong("InhabitedTime");\n', encoding="utf-8")
    image = [*rust, "-m", "image", "-w", src, "-s", scope, "--process-threads", "1",
             "--overlay-min-value", "0", "--overlay-max-value", str(2 * threshold)]
    actual, expected = root / "script.png", root / "metric.png"
    run(*image, "--overlay-type", "Script", "--overlay-script", script, "-o", actual)
    run(*image, "--overlay-type", "InhabitedTime", "-o", expected)
    with Image.open(actual) as a, Image.open(expected) as b:
        assert a.size == b.size == (512, 512)
        pixels = a.convert("RGBA").tobytes()
        assert pixels != plain and pixels == b.convert("RGBA").tobytes()
    print("Script matched all 262144 activity overlay pixels")


def check_entity_filters(root, src, relative, rx, rz, rust, java):
    """Distinguish the 1.16 spawn placeholders from ordinary zero-length lists."""
    empty, live, placeholders, no_tiles = set(), set(), set(), set()
    for i, _, raw in records(src / relative):
        tag = parse(raw)
        assert "entities" not in tag
        level = tag["Level"]
        row = f"{rx};{rz};{rx * 32 + i % 32};{rz * 32 + i // 32}"
        if not level.get("TileEntities"):
            no_tiles.add(row)
        entries = level["Entities"]
        if isinstance(entries, nbtlib.LongArray):
            assert not len(entries) and level["Status"] == "spawn"
            placeholders.add(row)
        else:
            assert isinstance(entries, nbtlib.List)
            (live if entries else empty).add(row)
    assert (len(empty), len(live), len(placeholders), len(no_tiles)) == (313, 76, 635, 1004)
    queries = [
        ("#Entities = 0", empty),
        ("!(#Entities = 0)", live),
        ("#Entities >= 0", empty | live),
        ("#TileEntities = 0", no_tiles),
        ("#ProtoEntities = 0", set()),
    ]
    for name, tool in [("rust", rust), ("java", java)]:
        if not tool:
            continue
        for n, (query, expected) in enumerate(queries):
            out = root / f"{name}-entities-{n}.csv"
            run(*tool, "-w", src, "-m", "select", "-q", query, "-o", out, "--process-threads", "1")
            assert sorted(out.read_text(encoding="utf-8").splitlines()) == sorted(expected), (name, query)
        print(name, "verified 313 empty lists, 76 populated lists and 635 spawn placeholders")
    check_spawn_edits(root, src, relative, rust, placeholders)


def check_spawn_edits(root, src, relative, rust, placeholders):
    """Legacy spawn chunks have an empty long array in place of the entity list."""
    selection = root / "spawn.csv"
    selection.write_text("".join(row + "\n" for row in sorted(placeholders)), encoding="ascii")
    cleared = root / "clear-spawn"
    run(*rust, "-m", "change", "-w", src, "-s", selection, "--fields", "DeleteSections=0", "-o", cleared)
    empty = root / "empty"
    (empty / "region").mkdir(parents=True)
    copied = root / "copy-spawn"
    run(*rust, "-m", "import", "-w", empty, "--source-world", src, "--source-selection", selection,
        "--sections", "0", "--x-offset", "32", "--z-offset", "-32", "-o", copied)
    moved = {i: parse(raw) for i, _, raw in records(copied / "region/r.12.-6.mca")}
    assert len(moved) == len(placeholders)
    for before, after in zip(records(src / relative), records(cleared / relative), strict=True):
        i, _, raw = before
        expected = parse(raw)
        level = expected["Level"]
        if not isinstance(level["Entities"], nbtlib.LongArray):
            assert before == after, i
            continue
        assert before[:2] == after[:2], i
        assert [s["Y"] for s in level["Sections"]] == [0, 1, 2, 3], i
        for section in level["Sections"]:
            del section["SkyLight"], section["BlockLight"]
        bottom = level["Sections"].pop(0)
        del level["LightPopulated"], level["HeightMap"]
        assert canonical(parse(after[2])) == canonical(expected), i
        target = moved.pop(i)["Level"]
        assert (target["xPos"], target["zPos"]) == (level["xPos"] + 32, level["zPos"] - 32), i
        assert canonical(target["Entities"]) == canonical(level["Entities"]), i
        assert len(target["Sections"]) == 1 and canonical(target["Sections"][0]) == canonical(bottom), i
        assert all(not target.get(k) for k in ("TileEntities", "TileTicks")), i
        assert canonical(target["Biomes"][:64]) == canonical(level["Biomes"][:64]), i
        assert len(target["Biomes"]) == 1024 and not any(target["Biomes"][64:]), i
    assert not moved
    print("Verified section deletion and shifted import for all 635 spawn placeholders")


def check_writes(root, src, relative, rust, slots):
    compact = root / "compact"
    edited = root / "edited"
    run(*rust, "-m", "compact", "-w", src, "-o", compact)
    run(*rust, "-m", "change", "-w", src, "-s", root / "rust.csv",
        "--fields", "InhabitedTime=424242", "-o", edited)
    old = list(records(src / relative))
    assert len(old) == 1024 and list(records(compact / relative)) == old
    # The older region still stores a single HeightMap in 700 palette
    # chunks. The newer region has dry ladders above its motion surfaces.
    repaired = root / "heights"
    run(*rust, "-m", "change", "-w", src, "--fields", "FixHeightmaps=1", "-o", repaired)
    assert list(records(repaired / relative)) == old
    for before, after in zip(old, records(edited / relative), strict=True):
        i, _, raw = before
        if i not in slots:
            assert before == after, i
            continue
        assert before[:2] == after[:2], i
        expected = parse(raw)
        level = expected.get("Level", expected)
        level["InhabitedTime"] = nbtlib.Long(424242)
        assert canonical(parse(after[2])) == canonical(expected), i


def check_dimension(root, rust, src, relative, slots, dim, threshold):
    """Restore deleted chunks from the same numbered dimension in a separate save."""
    world, edited, restored = root / "world", root / "trimmed", root / "restored"
    run(*rust, "-m", "fixture", "--side", "1", "-o", world)
    siblings = {p.relative_to(world): p.read_bytes() for p in world.rglob("*") if p.is_file()}
    path = Path(dim) / relative
    (world / path).parent.mkdir(parents=True)
    (world / path).write_bytes((src / relative).read_bytes())
    old = list(records(src / relative))
    selection = root / "numbered.csv"
    run(*rust, "-m", "select", "-w", world, "--dimension", dim, "-q", f"InhabitedTime >= {threshold}",
        "-o", selection)
    assert selection.read_bytes() == (root / "rust.csv").read_bytes()
    run(*rust, "-m", "delete", "-w", world, "--dimension", dim, "-s", selection, "-o", edited)
    assert list(records(edited / path)) == [r for r in old if r[0] not in slots]
    run(*rust, "-m", "import", "-w", edited, "--dimension", dim, "--source-world", world,
        "--source-dimension", dim, "--source-selection", selection, "-o", restored)
    assert list(records(restored / path)) == old
    assert (world / path).read_bytes() == (src / relative).read_bytes()
    for folder in (world, edited, restored):
        for name, data in siblings.items():
            assert (folder / name).read_bytes() == data, (folder, name)
    print(dim, len(slots), "chunks deleted and restored, all records and sibling files verified")


def verify(args, root, rust, java, dim, rx, rz, threshold, count, digest):
    src = root / "input"
    relative, coords = stage_sample(args.assets, src, rx, rz, threshold, count, digest)
    scope = root / "all.csv"
    scope.write_text(f"{rx};{rz}\n", encoding="ascii")
    expected = {f"{rx};{rz};{x};{z}" for x, z in coords}
    slots = {(z % 32) * 32 + x % 32 for x, z in coords}
    pixels = check_map(root, src, scope, rust, "rust", threshold, expected)
    check_script_overlay(root, src, scope, rust, threshold, pixels)
    if java:
        reference = check_map(root, src, scope, java, "java", threshold, expected)
        assert reference == pixels, f"{relative} differs from Java"
    if (rx, rz) == (11, -5):
        check_entity_filters(root, src, relative, rx, rz, rust, java)
    check_writes(root, src, relative, rust, slots)
    check_dimension(root, rust, src, relative, slots, dim, threshold)
    data = (src / relative).read_bytes()
    assert (args.assets / relative.name).read_bytes() == data and hashlib.sha256(data).hexdigest() == digest
    print(relative.name, count, "edits,", 1024 - count, "untouched, 1024 verified after compaction and repair,",
          "262144 matching RGBA pixels" if java else "rendered without Java comparison")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("assets", type=Path)
    parser.add_argument("--jar", type=Path)
    parser.add_argument("--javafx")
    args = parser.parse_args()
    java = []
    if args.jar:
        java = ["java"]
        if args.javafx:
            java.extend(["--module-path", args.javafx, "--add-modules", "javafx.controls,javafx.swing"])
        java.extend(["-jar", args.jar.resolve()])
    for dim, sample in zip(("DIM-42", "DIM7"), SAMPLES, strict=True):
        with tempfile.TemporaryDirectory() as tmp:
            verify(args, Path(tmp), [args.exe.resolve()], java, dim, *sample)


if __name__ == "__main__":
    main()
