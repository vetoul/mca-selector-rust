"""Exercise shulker box color changes with independent, generated NBT records."""

import argparse
import io
from pathlib import Path
import tempfile

import nbtlib as n

from validate_anvil import REGION, parse, records
from validate_scripts import canonical, run
from validate_versions import fixture

COLORS = "white orange magenta light_blue yellow lime pink gray light_gray cyan purple blue brown green red black".split()
DYED = [color + "_shulker_box" for color in COLORS]
FACINGS = "down up north south west east".split()


def source(version, names):
    """One section per dye, with the uncolored variant next to white where available."""
    sections = n.List[n.Compound]()
    entities = n.List[n.Compound]()
    for y in range(16):
        section = n.Compound(Y=n.Byte(y))
        palette = n.List[n.Compound]([n.Compound(Name=n.String("minecraft:air"))])
        data = [0] * 256
        for z, name in enumerate(names[y::16]):
            for x, direction in enumerate(FACINGS):
                item = n.Compound(id=n.String("minecraft:diamond"), Slot=n.Byte(2), Count=n.Byte(1 + x + y),
                                  tag=n.Compound(note=n.String(f"地図 {x},{y},{z}")))
                entities.append(n.Compound(id=n.String("minecraft:shulker_box"), x=n.Int(x),
                                           y=n.Int(y * 16), z=n.Int(z), Items=n.List([item]),
                                           Lock=n.String("钥匙"), history=n.List[n.Long]()))
                data[z] |= len(palette) << (4 * x)
                palette.append(n.Compound(Name=n.String("minecraft:" + name),
                                          Properties=n.Compound(facing=n.String(direction))))
        if version == 1343:
            section.update(Blocks=n.ByteArray([219 + y - 256] * 6 + [0] * 4090),
                           Data=n.ByteArray([0x10, 0x32, 0x54] + [0] * 2045))
        elif version < 2800:
            section.update(Palette=palette, BlockStates=n.LongArray(data))
        else:
            section["block_states"] = n.Compound(palette=palette, data=n.LongArray(data))
        sections.append(section)
    body = n.Compound(xPos=n.Int(0), zPos=n.Int(0), Status=n.String("full"))
    if version < 2800:
        body.update(Sections=sections, TileEntities=entities)
        body = n.Compound(Level=body)
    else:
        body.update(sections=sections, block_entities=entities, yPos=n.Int(-4))
    buf = io.BytesIO()
    n.File(dict(body, DataVersion=n.Int(version))).write(buf)
    return bytes(fixture(buf.getvalue(), 0, 0))


def inspect(folder):
    record, = records(folder / REGION)
    doc = parse(record[2])
    body = doc.get("Level", doc)
    sections = {int(s["Y"]): s for s in body.get("Sections", body.get("sections"))}
    tiles = body.get("TileEntities", body.get("block_entities", []))
    entities = {(int(t["x"]), int(t["y"]), int(t["z"])): t for t in tiles}
    assert len(entities) == len(tiles)
    return record[:2], sections, entities


def state(section, x, z):
    if "Blocks" in section:
        color = (int(section["Blocks"][x]) & 255) - 219
        assert 0 <= color < 16 and z == 0
        facing = (int(section["Data"][x // 2]) >> ((x % 2) * 4)) & 15
        return DYED[color], FACINGS[facing]
    states = section.get("block_states", section)
    palette = states.get("Palette", states.get("palette"))
    assert len(palette) <= 16
    word = states.get("BlockStates", states.get("data"))[z]
    block = palette[(int(word) >> (4 * x)) & 15]
    return block["Name"].removeprefix("minecraft:"), block.get("Properties", {}).get("facing")


def verify(exe, root, version, jar):
    names = DYED if version == 1343 else DYED + ["shulker_box"]
    original = source(version, names)
    world = root / "world"
    (world / REGION).parent.mkdir(parents=True)
    (world / REGION).write_bytes(original)
    before, sections, entities = inspect(world)
    assert len(entities) == len(names) * 6
    swap = dict(zip(names, names[1:] + names[:1], strict=True))
    rules = ",".join(f"{a}={b}" for a, b in swap.items())
    output = root / "recolored"
    run(exe, "-m", "change", "-w", world, "-o", output, "--fields", f'ReplaceBlocks="{rules}"')
    after, changed, saved = inspect(output)
    assert before == after and (world / REGION).read_bytes() == original
    assert saved.keys() == entities.keys(), (version, len(saved), len(entities))
    for pos, tile in entities.items():
        x, y, z = pos
        old = names[y // 16 + 16 * z]
        assert state(sections[y // 16], x, z) == (old, FACINGS[x])
        assert state(changed[y // 16], x, z) == (swap[old], FACINGS[x])
        assert canonical(saved[pos]) == canonical(tile) and saved[pos]["history"].subtype == n.Long
    print(f"Rust {version} kept {len(saved)} complete inventories and facings across {len(names)} colors")

    if jar:
        # Use a single rule for the reference to avoid differences in rule ordering.
        rule = 'ReplaceBlocks="red_shulker_box=blue_shulker_box"'
        for name in ("Java", "Rust"):
            dst = root / name
            if name == "Java":
                (dst / REGION).parent.mkdir(parents=True)
                (dst / REGION).write_bytes(original)
                run("java", "-jar", jar, "-m", "change", "-w", dst, "--fields", rule)
            else:
                run(exe, "-m", "change", "-w", world, "-o", dst, "--fields", rule)
            _, result, kept = inspect(dst)
            red = COLORS.index("red")
            targets = [state(result[red], x, 0) for x in range(6)]
            assert all(box == "blue_shulker_box" for box, _ in targets)
            facings = sum(f == FACINGS[x] for x, (_, f) in enumerate(targets))
            inventories = sum(
                canonical(kept.get(pos, {}).get("Items")) == canonical(tile["Items"])
                for pos, tile in entities.items() if pos[1] == red * 16
            )
            if name == "Rust":
                assert facings == inventories == 6
            print(f"{name} {version} red to blue kept {inventories}/6 inventories and {facings}/6 facings")
            assert (world / REGION).read_bytes() == original


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--jar", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        for version in (1343, 2230, 2730, 3465):
            verify(args.exe.resolve(), Path(tmp) / str(version), version, args.jar)
