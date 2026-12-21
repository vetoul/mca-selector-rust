"""Check mounted block conversions and bed recoloring on temporary named palettes."""

import argparse
import io
from pathlib import Path
import tempfile

import nbtlib as n

from validate_anvil import REGION, parse, records
from validate_scripts import canonical, run
from validate_versions import fixture

# Rotation numbers increase clockwise from south, with clockwise ties.
WALL = "south south west west west west north north north north east east east east south south".split()
STANDING = {"north": "8", "east": "12", "south": "0", "west": "4"}


def pairs(version, y):
    """Original name, new name, entity ID, original properties, expected properties."""
    sign, wall = ("sign", "wall_sign") if version == 1631 else ("oak_sign", "birch_wall_sign")
    facing = list(STANDING)[y % 4]
    wet = "true" if y % 2 else "false"
    forward = dict(rotation=str(y)), dict(facing=WALL[y])
    reverse = dict(facing=facing), dict(rotation=STANDING[facing])
    yield sign, wall, "sign", (dict(s, waterlogged=wet) for s in forward)
    yield wall, sign, "sign", (dict(s, waterlogged=wet) for s in reverse)
    yield "white_banner", "red_wall_banner", "banner", forward
    yield "red_wall_banner", "white_banner", "banner", reverse
    yield "player_head", "player_wall_head", "skull", forward
    yield "player_wall_head", "player_head", "skull", reverse
    for part in ("foot", "head"):
        bed = dict(facing="east", part=part, occupied=wet)
        yield "red_bed", "blue_bed", "bed", (bed, bed)
    if version >= 3465:
        yield "oak_hanging_sign", "cherry_wall_hanging_sign", "hanging_sign", (
            dict(forward[0], attached="true", waterlogged=wet), dict(forward[1], waterlogged=wet))
        yield "cherry_wall_hanging_sign", "oak_hanging_sign", "hanging_sign", (
            dict(reverse[0], waterlogged=wet), dict(reverse[1], attached="false", waterlogged=wet))
        normal = dict(rotation=str(y), waterlogged=wet)
        yield "spruce_sign", "cherry_sign", "sign", (normal, normal)
        yield "red_banner", "black_banner", "banner", (forward[0], forward[0])


def entity(version, x, y, kind):
    tag = n.Compound(id=n.String("minecraft:" + kind), x=n.Int(x), y=n.Int(16*y), z=n.Int(0),
                     custom=n.List[n.Int]())
    if kind in ("sign", "hanging_sign"):
        line = n.String(f'{{"text":"世界 {x},{y}"}}')
        if version < 3465:
            tag.update(Text1=line, Text2=n.String('""'), Text3=n.String('""'), Text4=n.String('""'))
        else:
            for side in ("front_text", "back_text"):
                tag[side] = n.Compound(messages=n.List([line, n.String(f'"{side}"'), n.String('""'), n.String('""')]),
                                       color=n.String("blue"), has_glowing_text=n.Byte(1))
            tag["is_waxed"] = n.Byte(1)
    if kind == "banner":
        tag["Patterns"] = n.List([n.Compound(Color=n.Int(y), Pattern=n.String("br"))])
    if kind == "skull":
        tag["SkullOwner"] = n.Compound(Name=n.String("Player"), Properties=n.Compound(textures=n.List[n.Compound]()))
    return tag


def source(version):
    sections = n.List[n.Compound]()
    tiles = n.List[n.Compound]()
    expected, rules = {}, {}
    for y in range(16):
        palette = n.List[n.Compound]([n.Compound(Name=n.String("minecraft:air"))])
        word = 0
        for x, (old, new, kind, (before, after)) in enumerate(pairs(version, y)):
            tiles.append(entity(version, x, y, kind))
            word |= len(palette) << (x * 4)
            props = n.Compound({k: n.String(v) for k, v in before.items()})
            palette.append(n.Compound(Name=n.String("minecraft:" + old), Properties=props))
            expected[y, x] = {"Name": "minecraft:" + new, "Properties": after}
            rules[old] = new
        data = n.LongArray([word] + [0] * 255)
        section = n.Compound(Y=n.Byte(y))
        if version < 2800:
            section.update(Palette=palette, BlockStates=data)
        else:
            section["block_states"] = n.Compound(palette=palette, data=data)
        sections.append(section)
    body = n.Compound(xPos=n.Int(0), zPos=n.Int(0), Status=n.String("full"))
    if version < 2800:
        body.update(Sections=sections, TileEntities=tiles)
        body = n.Compound(Level=body)
    else:
        body.update(sections=sections, block_entities=tiles, yPos=n.Int(-4))
    output = io.BytesIO()
    n.File(dict(body, DataVersion=n.Int(version))).write(output)
    return bytes(fixture(output.getvalue(), 0, 0)), tiles, expected, rules


def verify(exe, root, version, jar):
    original, entities, expected, rules = source(version)
    world = root / "world"
    (world / REGION).parent.mkdir(parents=True)
    (world / REGION).write_bytes(original)
    before, = records(world / REGION)
    fields = ",".join(f"{old}={new}" for old, new in rules.items())
    dst = root / "copy"
    run(exe, "-m", "change", "-w", world, "-o", dst, "--fields", f'ReplaceBlocks="{fields}"')
    after, = records(dst / REGION)
    assert before[:2] == after[:2]
    doc = parse(after[2])
    body = doc.get("Level", doc)
    sections = {int(s["Y"]): s for s in body.get("Sections", body.get("sections"))}
    saved = body.get("TileEntities", body.get("block_entities", []))
    assert len(saved) == len(entities), (version, len(saved), len(entities))
    assert canonical(saved) == canonical(entities)
    for (y, x), state in expected.items():
        states = sections[y].get("block_states", sections[y])
        palette = states.get("Palette", states.get("palette"))
        data = states.get("BlockStates", states.get("data"))
        assert len(palette) <= 16
        entry = palette[(int(data[0]) >> (4 * x)) & 15]
        assert entry.unpack() == state, (version, x, y, entry, state)
    print(f"Rust {version} preserved {len(saved)} complete block entities and wrote all expected states")

    if jar:
        # The reference changes its input in place. Supply its own disposable copy.
        ref = root / "java"
        (ref / REGION).parent.mkdir(parents=True)
        (ref / REGION).write_bytes(original)
        old, new = next(iter(rules.items()))
        run("java", "-jar", jar, "-m", "change", "-w", ref, "--fields", f'ReplaceBlocks="{old}={new}"')
        java, = records(ref / REGION)
        doc = parse(java[2])
        body = doc.get("Level", doc)
        converted = 0
        for section in body.get("Sections", body.get("sections")):
            states = section.get("block_states", section)
            palette = states.get("Palette", states.get("palette"))
            data = states.get("BlockStates", states.get("data"))
            converted += palette[int(data[0]) & 15]["Name"] == "minecraft:" + new
        tags = body.get("TileEntities", body.get("block_entities", []))
        kept = sum(tag["x"] == 0 for tag in tags)
        print(f"Java {version} converted {converted}/16 signs and retained {kept}/16 records")
        assert converted == 16
    assert (world / REGION).read_bytes() == original


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--jar", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        for version in (1631, 2230, 2730, 3465):
            verify(args.exe.resolve(), Path(tmp) / str(version), version, args.jar)
