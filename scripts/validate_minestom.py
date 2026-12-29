"""Check a disposable copy of Minestom's vanilla sample against Java 2.9 and nbtlib.

Use Minestom/Minestom (Apache-2.0) at f3059ab8d8e52835b39e0dbc39aa0882a6aee9a0.
The files are under src/test/resources/net/minestom/server/instance/
anvil_vanilla_sample/dimensions/minecraft/overworld/region. No game data is included.
"""

import argparse
from collections import Counter
from hashlib import sha1, sha256
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import UUID

import nbtlib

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


def inventory(world):
    chunks = {}
    for name in BLOBS:
        for slot, _, raw in records(world / "region" / name):
            data = parse(raw)
            key = coord(name, slot)
            assert key == (data["xPos"], data["zPos"]) and key not in chunks
            assert data["DataVersion"] == 5023
            chunks[key] = str(data["Status"]), int(data["InhabitedTime"]), int(data["LastUpdate"])
    assert len(chunks) == 6275
    print(len(chunks), "chunks", sorted(Counter(s for s, _, _ in chunks.values()).items()))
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
    checks = [
        ("full", "Status = full", {k for k, (s, _, _) in chunks.items() if s == "minecraft:full"}),
        ("active", "InhabitedTime > 0", {k for k, (_, t, _) in chunks.items() if t > 0}),
        ("recent", "LastUpdate >= 1700", {k for k, (_, _, t) in chunks.items() if t >= 1700}),
        ("partial", "LastUpdate >= 1700 AND Status != full",
         {k for k, (s, _, t) in chunks.items() if t >= 1700 and s != "minecraft:full"}),
    ]
    for label, query, expected in checks:
        for name, tool in programs.items():
            csv = root / f"{name}-{label}.csv"
            run(*tool, "-m", "select", "-w", src, "-q", query, "-o", csv, "--process-threads", "1")
            found = coordinates(csv)
            assert found == expected, (name, query, len(found), len(expected), sorted(found ^ expected)[:5])
        print(query, len(expected), "coordinates matched Java and nbtlib")
    return checks[1][2], checks[2][2]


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


def main(cli, assets, jar):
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
        for name in BLOBS:
            assert read_pinned(assets / name) == read_pinned(src / "region" / name)
        print("All 12 original and staged region digests verified")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cli", type=Path)
    parser.add_argument("region", type=Path, help="Pinned Minestom sample region directory")
    parser.add_argument("jar", type=Path, help="MCA Selector 2.9 reference JAR")
    args = parser.parse_args()
    main(args.cli.resolve(strict=True), args.region.resolve(strict=True), args.jar.resolve(strict=True))
