"""Verify bed colors and occupancy, including pairs across region borders."""
import argparse
import io
import json
from pathlib import Path
import struct
import subprocess
import tempfile

import nbtlib as nbt

from validate_anvil import REGION, parse, records
from validate_legacy_states import checked
from validate_scripts import canonical, rows, run
from validate_versions import fixture


def generate():
    data = bytearray(8192)
    # Two complete sets of (wool color, metadata), extended ID controls
    # and four unreadable colors. Slots 0 and 1 form a bed facing east.
    for slot in range(580):
        x, z = slot % 32, slot // 32
        color, meta = divmod(slot % 256, 16)
        offset = 15 if slot == 0 else 0
        meta = {0: 3, 1: 11, 3: 0, 11: 1}.get(slot, meta)
        version = 1125 if slot < 256 else 1343
        ids = nbt.ByteArray([0] * 4096)
        ids[offset] = 26
        bits = nbt.ByteArray([0] * 2048)
        byte = meta << (4 * (offset % 2))
        bits[offset // 2] = byte if byte < 128 else byte - 256
        section = nbt.Compound(Y=nbt.Byte(2), Blocks=ids, Data=bits)
        if 512 <= slot < 576:
            section["Add"] = nbt.ByteArray([1] + [0] * 2047)
        record = nbt.Compound(
            id=nbt.String("minecraft:bed"), x=nbt.Int(x * 16 + offset), y=nbt.Int(32), z=nbt.Int(z * 16),
            color=(nbt.Int, nbt.Byte, nbt.Short, nbt.Long)[slot % 4](color),
            extra=nbt.Compound(label=nbt.String("床"), ids=nbt.List[nbt.Long]()))
        if slot == 576:
            record["id"] = nbt.String("custom:bed")
        if slot == 577:
            record["color"] = nbt.Int(16)
        if slot == 578:
            record["color"] = nbt.Float(0.5)
        if slot == 579:
            del record["color"]
        level = nbt.Compound(xPos=nbt.Int(x), zPos=nbt.Int(z), Sections=nbt.List([section]),
                             TileEntities=nbt.List([record]), HeightMap=nbt.IntArray([64] * 256))
        level["LightPopulated"] = nbt.Byte(1)
        level["TileTicks"] = nbt.List([nbt.Compound(
            x=record["x"], y=record["y"], z=record["z"], i=nbt.String("minecraft:bed"),
            t=nbt.Int(8), p=nbt.Int(1))])
        buf = io.BytesIO()
        nbt.File({"DataVersion": nbt.Int(version), "Level": level}).write(buf)
        packed = fixture(buf.getvalue(), x, z)
        assert len(packed) == 12288
        struct.pack_into(">I", data, 4 * slot, ((slot + 2) << 8) + 1)
        struct.pack_into(">I", data, 4096 + 4 * slot, slot + 1700000000)
        data.extend(packed[8192:])
    return data


def verify(args, root):
    registry = json.loads(checked(args.mapping, "ec4c09040d3554643962e57b851ba6dc19d9aca2"))
    names = [registry["items"][f"355:{i}"].removeprefix("minecraft:") for i in range(16)]
    src = root / "world"
    (src / REGION).parent.mkdir(parents=True)
    original = generate()
    (src / REGION).write_bytes(original)
    cmd = [args.exe, "-w", src]
    for i, name in enumerate([*names, "bed"]):
        expected = {j for j in range(512) if name == "bed" or j % 256 // 16 == i}
        csv = root / (name + ".csv")
        run(*cmd, "-m", "select", "-q", "Palette contains " + name, "-o", csv)
        assert rows(csv) == expected, name
        count = subprocess.check_output([*cmd, "-m", "sum", "--overlay-type", "#Blocks",
                                         "--overlay-data", name], timeout=60)
        assert int(count) == len(expected), (name, count)

    rules = ",".join(f"{name}={names[15-i]}" for i, name in enumerate(names))
    seed = root / "one.csv"
    seed.write_text("0;0;0;0\n", encoding="utf-8")
    for mode, selected in [("first", {0}), ("all", set(range(512)))]:
        dst = root / mode
        run(*cmd, "-m", "change", "--fields", f'ReplaceBlocks="{rules}"', "-o", dst,
            *(["-s", seed] if mode == "first" else []))
        seen = set()
        for old, new in zip(records(src / REGION), records(dst / REGION), strict=True):
            slot = old[0]
            assert old[:2] == new[:2]
            seen.add(slot)
            if slot not in selected:
                assert old == new, slot
                continue
            before = parse(old[2])["Level"]
            after = parse(new[2])["Level"]
            tile, = before["TileEntities"]
            tile["color"] = type(tile["color"])(15 - int(tile["color"]))
            assert canonical(before) == canonical(after), slot
        assert seen == set(range(580))
    assert original == (src / REGION).read_bytes()
    print("Verified 512 bed halves, 68 controls and a one-sided selection at a chunk border")
    verify_numeric_occupancy(cmd, src, root, names)
    assert original == (src / REGION).read_bytes()


def verify_numeric_occupancy(cmd, src, root, names):
    """Only bit 2 of a bed head changes. Check every other byte and typed tag."""
    invert = ",".join(f"{name}={{Name:{names[15-i]},Properties:{{occupied:'true'}}}}"
                      for i, name in enumerate(names))
    seed = root / "head-only.csv"
    seed.write_text("0;0;1;0\n", encoding="ascii")
    for case, rules in [
        ("head", "bed={Name:bed,Properties:{occupied:'true'}}"),
        ("free", "bed={Name:bed,Properties:{occupied:'false'}}"),
        ("colored", invert),
    ]:
        dst = root / case
        run(*cmd, "-m", "change", "--fields", f'ReplaceBlocks="{rules}"', "-o", dst,
            *(["-s", seed] if case == "head" else []))
        changed = 0
        count = 0
        for old, new in zip(records(src / REGION), records(dst / REGION), strict=True):
            count += 1
            slot = old[0]
            assert old[:2] == new[:2]
            if slot >= 512 or (case == "head" and slot != 1):
                assert old == new, (case, slot)
                continue
            expected = parse(old[2])
            level = expected["Level"]
            section = level["Sections"][0]
            bits = section["Data"] = section["Data"].copy()
            index = 15 if slot == 0 else 0
            pos, high = divmod(index, 2)
            value = int(bits[pos]) & 255
            mask = 4 << (4 * high)
            if value & (mask << 1) and bool(value & mask) != (case != "free"):
                value ^= mask
                bits[pos] = value if value < 128 else value - 256
                changed += 1
            elif case != "colored":
                assert old == new, (case, slot, "unexpected rewrite")
            if case == "colored":
                tile, = level["TileEntities"]
                tile["color"] = type(tile["color"])(15 - int(tile["color"]))
            assert canonical(expected) == canonical(parse(new[2])), (case, slot)
        assert count == 580 and changed == (1 if case == "head" else 128)
        print("Verified numeric occupancy", case, changed, "head changes across", count, "slots")


def verify_occupancy(exe, root, version):
    """Two adjacent regions, one bed across the boundary, one claimed home."""
    world = root / "input"
    originals = {}

    def write(layer, chunk, **tags):
        buf = io.BytesIO()
        nbt.File(dict(tags, DataVersion=nbt.Int(version))).write(buf)
        rel = Path(layer) / f"r.{chunk // 32}.0.mca"
        (world / layer).mkdir(parents=True, exist_ok=True)
        originals[rel] = fixture(buf.getvalue(), chunk % 32, 0)
        (world / rel).write_bytes(originals[rel])
        return rel

    modern = version >= 5141
    name, props = ("id", "properties") if modern else ("Name", "Properties")
    halves = {}
    for chunk, x, part in ((31, 15, "foot"), (32, 0, "head")):
        bed = nbt.Compound({name: nbt.String("minecraft:red_bed"), props: nbt.Compound(
            facing=nbt.String("east"), part=nbt.String(part), occupied=nbt.String("true"))})
        air = nbt.Compound({"" if modern else "Name": nbt.String("minecraft:air")})
        palette = nbt.List([air, bed])
        words = nbt.LongArray([1 << (4 * x)] + [0] * 255)
        section = nbt.Compound(Y=nbt.Byte(2))
        tile = nbt.Compound(id=nbt.String("minecraft:bed"), x=nbt.Int(16 * chunk + x), y=nbt.Int(32),
                            z=nbt.Int(0), extra=nbt.List[nbt.Long]())
        tags = nbt.Compound(xPos=nbt.Int(chunk), zPos=nbt.Int(0), Status=nbt.String("full"))
        if version < 2800:
            section.update(Palette=palette, BlockStates=words)
            tags.update(Sections=nbt.List([section]), TileEntities=nbt.List([tile]))
            tags = {"Level": tags}
        else:
            section["block_states"] = nbt.Compound(palette=palette, data=words)
            tags.update(sections=nbt.List([section]), block_entities=nbt.List([tile]), yPos=nbt.Int(-4))
        halves[part] = (write("region", chunk, **tags), x, tile)
    home = nbt.Compound(type=nbt.String("minecraft:home"), pos=nbt.IntArray([512, 32, 0]),
                        free_tickets=nbt.Int(0))
    sites = write("poi", 32, Sections=nbt.Compound({"2": nbt.Compound(
        Valid=nbt.Byte(1), Records=nbt.List([home]))}))
    seed = root / "head.csv"
    seed.write_text("1;0;32;0\n", encoding="ascii")
    for case, color in (("clear", "red"), ("recolor", "blue"), ("selected", "red")):
        dst = root / case
        rule = "red_bed={Name:" + color + "_bed,Properties:{occupied:'false'}}"
        run(exe, "-m", "change", "-w", world, "-o", dst, "--fields", f'ReplaceBlocks="{rule}"',
            *(["-s", seed] if case == "selected" else []))
        for part, (rel, x, tile) in halves.items():
            old, = records(world / rel)
            new, = records(dst / rel)
            assert old[:2] == new[:2]
            if case == "selected" and part == "foot":
                assert old == new
                continue
            doc = parse(new[2])
            body = doc.get("Level", doc)
            saved, = body.get("TileEntities", body.get("block_entities"))
            assert canonical(saved) == canonical(tile)
            section, = body.get("Sections", body.get("sections"))
            states = section.get("block_states", section)
            palette = states.get("palette", states.get("Palette"))
            words = states.get("data", states.get("BlockStates"))
            entry = palette[(int(words[0]) >> (4 * x)) & 15]
            assert entry[name] == f"minecraft:{color}_bed"
            assert entry[props].unpack() == dict(facing="east", part=part, occupied="false"), (
                version, case, part, entry)
        assert list(records(dst / sites)) == list(records(world / sites))
        assert all((world / path).read_bytes() == data for path, data in originals.items())
    print(version, "verified both halves, a color change, head-only selection and the claimed home")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Enable assertions for validation")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("mapping", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as temp:
        verify(args, Path(temp))
        for version in (2230, 3465, 5141):
            verify_occupancy(args.exe, Path(temp) / str(version), version)
