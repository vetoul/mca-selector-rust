"""Check a disposable copy of Minestom's vanilla sample against Java 2.9 and nbtlib.

Use Minestom/Minestom (Apache-2.0) at f3059ab8d8e52835b39e0dbc39aa0882a6aee9a0.
The files are under src/test/resources/net/minestom/server/instance/
anvil_vanilla_sample/dimensions/minecraft/overworld/region. No game data is included.
"""

import argparse
from collections import Counter
from dataclasses import dataclass
from hashlib import sha1, sha256
import io
import os
from pathlib import Path
import struct
import subprocess
from tempfile import TemporaryDirectory
from uuid import UUID
import zlib

import nbtlib
import numpy as np

from validate_anvil import parse, records
from validate_scripts import canonical, run
from verify_optional import JAVA_SHA256


BLOBS = {
    "r.-1.-1.mca": "cc3d12f9da59ba9e0f3790aac321f28dfe11bbf7",
    "r.-1.0.mca": "5b18a04941469dd32aa86fd934425398a4ac0309",
    "r.-1.1.mca": "ee575b9bb02110d9e0eaac50a1eba08995d3bea1",
    "r.0.-1.mca": "784002b95818cb58127b5338d6a9608303c67f04",
    "r.0.0.mca": "ffc645da5ee35a36d3ef2f563fb20b6c4a9c7e4f",
    "r.0.1.mca": "41fbcc50110a730f6a40bfb4af5780db6cd19512",
    "r.1.-1.mca": "a8f0bc3ced16149275cc964f8e731cac75860d7e",
    "r.1.0.mca": "35222d813886072ea99c20b6080ba9e646b0ad40",
    "r.1.1.mca": "57143bc352b156164a6a16ed9f7e19df5e3916dc",
    "r.2.-1.mca": "83597a888da1a1cfba69b6a3c655b62c73e64be0",
    "r.2.0.mca": "d49ed543fa2ed5c6e6106a26e308d5bb3c30ec3f",
    "r.2.1.mca": "66d56a86a1f4d3125f0b60fa6f5636f30bd3cce3",
}


def read_pinned(path):
    data = path.read_bytes()
    blob = sha1(f"blob {len(data)}\0".encode() + data).hexdigest()
    if blob != BLOBS[path.name]:
        raise ValueError(f"Expected the Minestom sample at {path}")
    return data


def coord(name, slot):
    rx, rz = map(int, name.split(".")[1:3])
    return 32 * rx + slot % 32, 32 * rz + slot // 32


@dataclass(frozen=True)
class Chunk:
    status: str
    activity: int
    last_update: int
    timestamp: int
    clay: bool
    block_entities: int


def inventory(world):
    chunks = {}
    for name in BLOBS:
        for slot, stamp, raw in records(world / "region" / name):
            data = parse(raw)
            key = coord(name, slot)
            assert key == (data["xPos"], data["zPos"]) and key not in chunks
            assert data["DataVersion"] == 5023
            clay = any(entry["id"] == "minecraft:clay"
                       for section in data["sections"]
                       for entry in section.get("block_states", {}).get("palette", ()))
            chunks[key] = Chunk(str(data["Status"]), int(data["InhabitedTime"]),
                                int(data["LastUpdate"]), int.from_bytes(stamp, "big", signed=True),
                                clay, len(data["block_entities"]))
    assert len(chunks) == 6275
    print(len(chunks), "chunks", sorted(Counter(c.status for c in chunks.values()).items()))
    return chunks


def coordinates(csv):
    result = set()
    for row in csv.read_text(encoding="utf8").splitlines():
        rx, rz, *point = map(int, row.split(";"))
        if point:
            x, z = point
            assert (x // 32, z // 32) == (rx, rz)
            assert (x, z) not in result
            result.add((x, z))
        else:
            region = {(rx * 32 + i % 32, rz * 32 + i // 32) for i in range(1024)}
            assert not result & region
            result.update(region)
    return result


def check_queries(root, src, cli, jar, chunks):
    programs = {"rust": [cli], "java": ["java", "-Xmx512m", "-jar", jar]}
    full = {k for k, c in chunks.items() if c.status == "minecraft:full"}
    active = {k for k, c in chunks.items() if c.activity > 0}
    recent = {k for k, c in chunks.items() if c.last_update >= 1700}
    early = {k for k, c in chunks.items() if c.timestamp < 1796664000}
    clay = {k for k, c in chunks.items() if c.clay}
    tiles = {k for k, c in chunks.items() if c.block_entities}
    checks = [
        ("full", "Status = full", full),
        ("active", "InhabitedTime > 0", active),
        ("recent", "LastUpdate >= 1700", recent),
        ("partial", "LastUpdate >= 1700 AND Status != full", recent - full),
        ("early", "Timestamp < 1796664000", early),
        ("clay", "Timestamp < 1796664000 AND Palette contains clay", early & clay),
        ("tiles", "#TileEntities > 0 AND Timestamp < 1796664000", tiles & early),
        ("mixed", "Timestamp < 1796664000 OR (Status = full AND #TileEntities > 0)",
         early | (full & tiles)),
    ]
    for label, query, expected in checks:
        for name, tool in programs.items():
            csv = root / f"{name}-{label}.csv"
            run(*tool, "-m", "select", "-w", src, "-q", query, "-o", csv, "--process-threads", "1")
            found = coordinates(csv)
            assert found == expected, (name, query, len(found), len(expected), sorted(found ^ expected)[:5])
        print(query, len(expected), "coordinates matched Java and nbtlib")
    return active, recent


def check_changes(root, src, cli, active):
    edited = root / "edited"
    run(cli, "-m", "change", "-w", src, "-s", root / "rust-active.csv",
        "--fields", "InhabitedTime=424242", "-o", edited)
    changed = same = 0
    for name in BLOBS:
        before = records(src / "region" / name)
        after = records(edited / "region" / name)
        for a, b in zip(before, after, strict=True):
            assert a[:2] == b[:2]
            if coord(name, a[0]) not in active:
                assert a == b
                same += 1
                continue
            expected = parse(a[2])
            expected["InhabitedTime"] = nbtlib.Long(424242)
            assert canonical(parse(b[2])) == canonical(expected), (name, a[0])
            changed += 1
    assert changed == len(active) == 988 and same == 5287
    print(changed, "typed changes and", same, "byte-identical controls")


def identity(entity):
    assert entity["id"] == "minecraft:chest_minecart"
    words = entity["UUID"]
    assert isinstance(words, nbtlib.IntArray) and len(words) == 4
    return UUID(bytes=b"".join(int(n).to_bytes(4, "big", signed=True) for n in words))


def check_roundtrip(root, src, cli, recent):
    compact, trimmed, restored = root / "compact", root / "trimmed", root / "restored"
    selection = root / "rust-recent.csv"
    run(cli, "-m", "compact", "-w", src, "-o", compact)
    run(cli, "-m", "delete", "-w", src, "-s", selection, "-o", trimmed)
    run(cli, "-m", "import", "-w", trimmed, "--source-world", src,
        "--source-selection", selection, "-o", restored)
    for copy in compact, restored:
        assert {p.name for p in (copy / "region").glob("*.mca")} == set(BLOBS)
    assert {p.name for p in (trimmed / "region").glob("*.mca")} <= set(BLOBS)
    # A separate source world is a copy. Four chest minecarts in three
    # unfinished chunks must get fresh IDs even at zero offset.
    minecarts = {(37, 37): 1, (38, 37): 1, (74, 13): 2}
    assert minecarts.keys() <= recent
    origins, copies = set(), set()
    unchanged = 0
    for name in BLOBS:
        old = list(records(src / "region" / name))
        assert list(records(compact / "region" / name)) == old, name
        kept = [r for r in old if coord(name, r[0]) not in recent]
        path = trimmed / "region" / name
        assert (list(records(path)) if path.exists() else []) == kept, name
        for a, b in zip(old, records(restored / "region" / name), strict=True):
            assert a[:2] == b[:2], name
            key = coord(name, a[0])
            if key not in minecarts:
                assert a == b, key
                unchanged += 1
                continue
            before, after = parse(a[2]), parse(b[2])
            assert len(before["entities"]) == minecarts[key]
            for src_entity, dst_entity in zip(before["entities"], after["entities"], strict=True):
                origins.add(identity(src_entity))
                new = identity(dst_entity)
                assert new.version == 4
                copies.add(new)
                src_entity["UUID"] = dst_entity["UUID"]
            assert canonical(before) == canonical(after), key
    assert len(origins) == len(copies) == 4 and origins.isdisjoint(copies)
    assert unchanged == 6272
    print(len(recent), "chunks deleted and restored, 6272 unchanged records and four fresh minecart IDs")
    print("All 6275 timestamps and all other NBT fields preserved")


LIVE_MAPS = ("WORLD_SURFACE", "OCEAN_FLOOR", "MOTION_BLOCKING", "MOTION_BLOCKING_NO_LEAVES")
# Seven nine-bit entries per word, four in the final word. Keep padding.
HEIGHT_BITS = np.array([sum(1 << (9 * i) for i in range(n)) for n in [7] * 36 + [4]], dtype=np.int64)


def corrupt_heights(path, target):
    """Flip one bit in each stored nine-bit height, leaving generation maps alone."""
    data = bytearray(8192)
    changed = set()
    for slot, stamp, raw in records(path):
        chunk = parse(raw)
        maps = chunk.get("Heightmaps", {})
        if "WORLD_SURFACE" in maps:
            assert set(maps) == set(LIVE_MAPS)
            for key in LIVE_MAPS:
                values = maps[key]
                assert isinstance(values, nbtlib.LongArray) and len(values) == 37
                maps[key] = nbtlib.LongArray(np.asarray(values) ^ HEIGHT_BITS)
            buffer = io.BytesIO()
            chunk.write(buffer)
            payload = b"\x02" + zlib.compress(buffer.getvalue(), level=1)
            raw = struct.pack(">I", len(payload)) + payload
            changed.add(slot)
        sectors = (len(raw) + 4095) // 4096
        assert 0 < sectors <= 255
        struct.pack_into(">I", data, slot * 4, ((len(data) // 4096) << 8) | sectors)
        data[4096 + 4 * slot:4100 + 4 * slot] = stamp
        data.extend(raw.ljust(4096 * sectors, b"\0"))
    target.write_bytes(data)
    return changed


def check_heights(root, src, cli):
    damaged, fixed, repeat = root / "damaged", root / "fixed", root / "repeat"
    (damaged / "region").mkdir(parents=True)
    changed = {name: corrupt_heights(src / "region" / name, damaged / "region" / name) for name in BLOBS}
    assert sum(map(len, changed.values())) == 3392
    digests = {name: sha256((damaged / "region" / name).read_bytes()).digest() for name in BLOBS}
    for source, target in [(damaged, fixed), (fixed, repeat)]:
        run(cli, "-m", "change", "-w", source, "--fields", "FixHeightmaps=1", "-o", target)
    controls = 0
    for name in BLOBS:
        assert sha256((damaged / "region" / name).read_bytes()).digest() == digests[name]
        streams = [records(folder / "region" / name) for folder in (src, damaged, fixed, repeat)]
        for original, broken, repaired, again in zip(*streams, strict=True):
            slot = original[0]
            assert original[:2] == broken[:2] == repaired[:2] and repaired == again, (name, slot)
            if slot not in changed[name]:
                assert original == broken == repaired, (name, slot)
                controls += 1
                continue
            expected = parse(original[2])
            before = parse(broken[2])
            for key in LIVE_MAPS:
                delta = np.asarray(before["Heightmaps"][key]) ^ np.asarray(expected["Heightmaps"][key])
                assert np.array_equal(delta, HEIGHT_BITS)
            assert canonical(parse(repaired[2])) == canonical(expected), (name, slot)
    assert controls == 2883
    print("Restored four heightmaps on 3,392 chunks, 2,883 unchanged controls, byte-identical repeat repair")


def check_maps(root, src, cli, jar, javafx):
    from PIL import Image

    scope = root / "all.csv"
    scope.write_text("".join(f"{x};{z}\n" for x in range(-1, 3) for z in range(-1, 2)), encoding="ascii")
    modes = {
        "surface": [],
        "unshaded": ["--render-shade", "false"],
        "opaque": ["--render-water-shade", "false"],
        "layer": ["--render-layer-only", "--render-height", "61"],
        "below": ["--render-height", "62"],
        "caves": ["--render-caves", "--render-height", "96"],
        "average": ["--overlay-type", "AverageHeight", "--overlay-min-value", "0", "--overlay-max-value", "128"],
    }
    surface = None
    for mode, flags in modes.items():
        images = []
        for app in ("rust", "java"):
            home = root / f"{app}-{mode}"
            home.mkdir()
            output = home / "map.png"
            env = dict(os.environ, APPDATA=str(home), LOCALAPPDATA=str(home), XDG_CACHE_HOME=str(home))
            tool = [cli] if app == "rust" else [
                "java", f"-Duser.home={home}", f"-DlogDir={home}", "--module-path", javafx,
                "--add-modules", "javafx.controls,javafx.swing", "-jar", jar]
            if mode == "average" and app == "java":
                # Java 2.9 tints the whole sample at zero on a cold export.
                # Preload terrain so its overlay reads the typed block arrays.
                subprocess.run([*tool, "-m", "cache", "-w", src, "-o", home / "cache-out",
                                "--zoom-level", "1", "--process-threads", "3"],
                               env=env, check=True, capture_output=True, timeout=180)
                assert len(list(home.rglob("1/r.*.png"))) == len(BLOBS)
            result = subprocess.run([*tool, "-m", "image", "-w", src, "-s", scope, "-o", output,
                                     "--process-threads", "3", *flags], env=env, capture_output=True, timeout=180)
            if result.returncode:
                raise RuntimeError((mode, app, result.returncode, result.stderr[-1000:]))
            with Image.open(output) as image:
                assert image.size == (2048, 1536)
                images.append(np.asarray(image.convert("RGBA")))
        rust, java = images
        if mode == "surface":
            surface = rust
        elif mode == "average":
            # A constant blue overlay can agree pixel for pixel while both
            # readers miss the terrain. Check the nonzero area independently.
            assert surface is not None
            zero = (surface.astype(np.uint16) * 127 + 127) // 255
            zero[:, :, 2:] += 128
            assert np.count_nonzero(np.any(rust != zero, axis=2)) == 929381
        y, x = np.nonzero(np.any(rust != java, axis=2))
        if mode == "caves":
            # Occupied=false sends Java 2.9 to red_bed's default color. The
            # renderer resolves the head using just the mapped facing and part.
            assert list(zip(x - 512, y - 512)) == [(659, 119), (707, 515)]
            assert (rust[y, x] == [248, 192, 190, 255]).all()
            assert (java[y, x] == [242, 111, 104, 255]).all()
        else:
            assert len(x) == 0, (mode, len(x))
        print(mode, f"{rust.shape[0] * rust.shape[1] - len(x):,} matching pixels")


def main(cli, assets, jar, *, heights=False, javafx=None):
    if not __debug__ or sha256(jar.read_bytes()).hexdigest() != JAVA_SHA256:
        raise ValueError("Enable Python assertions and provide the MCA Selector 2.9 JAR")
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        src = root / "input"
        (src / "region").mkdir(parents=True)
        for name in BLOBS:
            (src / "region" / name).write_bytes(read_pinned(assets / name))
        chunks = inventory(src)
        active, recent = check_queries(root, src, cli, jar, chunks)
        check_changes(root, src, cli, active)
        check_roundtrip(root, src, cli, recent)
        if heights:
            check_heights(root, src, cli)
        if javafx:
            check_maps(root, src, cli, jar, javafx)
        for name in BLOBS:
            assert read_pinned(assets / name) == read_pinned(src / "region" / name)
        print("All 12 original and staged region digests verified")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("region", type=Path, help="Pinned Minestom sample region directory")
    parser.add_argument("jar", type=Path, help="MCA Selector 2.9 reference JAR")
    parser.add_argument("--heights", action="store_true", help="Damage and restore all live heightmaps on a copy")
    parser.add_argument("--javafx", help="Supply the JavaFX module path to compare seven map modes")
    args = parser.parse_args()
    main(args.cli.resolve(strict=True), args.region.resolve(strict=True), args.jar.resolve(strict=True),
         heights=args.heights, javafx=args.javafx)
