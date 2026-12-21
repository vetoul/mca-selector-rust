"""Verify standing and wall signs using a temporary numeric Anvil world."""

import argparse
import io
from pathlib import Path
import tempfile
import zlib

import nbtlib as n

from validate_anvil import REGION, records
from validate_scripts import canonical, run
from validate_versions import fixture


# Known rotations 0, 4, 8, 12 face S, W, N, E. Exact diagonals round
# clockwise. Invalid wall directions are controls, not repair targets.
WALL = [3, 3, 4, 4, 4, 4, 2, 2, 2, 2, 5, 5, 5, 5, 3, 3]
STANDING = {2: 8, 3: 0, 4: 4, 5: 12}


# Java writes U+1F5FA as two surrogate code units. nbtlib expects UTF-8.
# Check the six actual bytes before substituting an equal-length marker.
MAP = "\ud83d\uddfa".encode("utf-8", errors="surrogatepass")
MARKER = b"[map!]"


def parse(record, expected=64):
    data = zlib.decompress(record[5:])
    assert data.count(MAP) == expected and MARKER not in data
    return n.File.parse(io.BytesIO(data.replace(MAP, MARKER)))


def source(version):
    name = "minecraft:sign" if version >= 704 else "Sign"
    signs = n.List[n.Compound]()
    for z in range(4):
        for x in range(16):
            signs.append(n.Compound(id=n.String(name), x=n.Int(x), y=n.Int(0), z=n.Int(z),
                                    Text1=n.String(f'{{"text":"Map {x},{z} [map!]"}}'),
                                    Text2=n.String('{"text":"世界"}'), Text3=n.String('""'),
                                    Text4=n.String('""'), custom=n.List[n.Long]()))
    # Same low bytes on two more rows with nonzero Add nibbles. Cover
    # modded IDs with stone so height repair can resolve their columns.
    blocks = ([63] * 16 + [68] * 16) * 2 + [0] * 224 + [1] * 32 + [0] * 3776
    pairs = [16, 50, 84, 118, -104, -70, -36, -2]
    section = n.Compound(Y=n.Byte(0), Blocks=n.ByteArray(blocks),
                         Data=n.ByteArray(pairs * 4 + [0] * 2016),
                         Add=n.ByteArray([0] * 16 + [17] * 16 + [0] * 2016))
    body = n.Compound(xPos=n.Int(0), zPos=n.Int(0), Sections=n.List([section]), TileEntities=signs)
    buf = io.BytesIO()
    n.File({"Level": body, "DataVersion": n.Int(version)}).write(buf)
    assert len(MAP) == len(MARKER) and buf.getvalue().count(MARKER) == 64
    return bytes(fixture(buf.getvalue().replace(MARKER, MAP), 0, 0))


def verify(exe, root, version, jar):
    world = root / "world"
    (world / REGION).parent.mkdir(parents=True)
    original = source(version)
    (world / REGION).write_bytes(original)
    before, = records(world / REGION)
    old = parse(before[2])["Level"]
    section, = old["Sections"]

    def change(label, rules):
        dst = root / label
        run(exe, "-m", "change", "-w", world, "-o", dst, "--fields", f'ReplaceBlocks="{rules}"')
        after, = records(dst / REGION)
        assert after[:2] == before[:2] and (world / REGION).read_bytes() == original
        return after

    assert change("same", "sign=oak_sign,oak_wall_sign=wall_sign") == before
    changed = change("mounted", "standing_sign=oak_wall_sign,wall_sign=oak_sign")
    level = parse(changed[2])["Level"]
    assert len(level["TileEntities"]) == 64
    for a, b in zip(old["TileEntities"], level["TileEntities"], strict=True):
        assert canonical(a) == canonical(b) and b["custom"].subtype == n.Long
    updated, = level["Sections"]
    assert bytes(updated["Add"]) == bytes(section["Add"])
    for i, actual in enumerate(updated["Blocks"]):
        expected = int(section["Blocks"][i])
        meta = (int(section["Data"][i // 2]) >> (i % 2 * 4)) & 15
        if i < 16:
            expected, meta = 68, WALL[i]
        elif i < 32 and i - 16 in STANDING:
            expected, meta = 63, STANDING[i - 16]
        saved = (int(updated["Data"][i // 2]) >> (i % 2 * 4)) & 15
        assert (actual, saved) == (expected, meta), (i, actual, saved)

    if jar:
        # Java modifies files in place. Give it a separate generated input.
        reference = root / "java"
        (reference / REGION).parent.mkdir(parents=True)
        (reference / REGION).write_bytes(original)
        rules = "sign=wall_sign"
        run("java", "-jar", jar, "-m", "change", "-w", reference, "--fields",
            f'ReplaceBlocks="{rules}"')
        java, = records(reference / REGION)
        rust = change("rust", rules)
        assert canonical(parse(rust[2])["Level"]["TileEntities"]) == canonical(old["TileEntities"])
        for name, record in (("Java", java), ("Rust", rust)):
            raw = zlib.decompress(record[2][5:])
            result = n.File.parse(io.BytesIO(raw.replace(MAP, MARKER)))["Level"]
            saved, = result["Sections"]
            assert bytes(saved["Blocks"][:16]) == bytes([68] * 16)
            targets = sum(t["z"] == 0 for t in result["TileEntities"])
            directions = [(int(saved["Data"][i // 2]) >> (i % 2 * 4)) & 15 for i in range(16)]
            valid = sum(d in STANDING for d in directions)
            if name == "Rust":
                assert directions == WALL and targets == 16
                assert bytes(saved["Blocks"][16:]) == bytes(section["Blocks"][16:])
                assert bytes(saved["Data"][8:]) == bytes(section["Data"][8:])
                assert bytes(saved["Add"]) == bytes(section["Add"])
            print(f"{name} {version} kept {targets}/16 sign records and wrote {valid}/16 valid facings")

    replaced = change("new text", "sign=wall_sign;{id:'minecraft:sign',Text1:'New'}")
    entities = parse(replaced[2], expected=48)["Level"]["TileEntities"]
    assert len(entities) == 64
    for i, item in enumerate(sorted(entities, key=lambda t: (t["z"], t["x"]))):
        if i < 16:
            assert item["Text1"] == "New" and "custom" not in item
        else:
            assert canonical(item) == canonical(old["TileEntities"][i])
    print(f"DataVersion {version} verified 20 rotations, 44 controls and 16 replacement templates")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--jar", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        for version in (512, 1343):
            verify(args.exe.resolve(), Path(tmp) / str(version), version, args.jar)
