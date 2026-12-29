"""Verify numeric skull filtering and edits against a pinned independent registry."""
import argparse
from collections import defaultdict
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


def cases(registry):
    names = [registry["items"][f"397:{i}"].removeprefix("minecraft:") for i in range(6)]
    for version in (169, 1343):
        for kind, name in enumerate(names):
            for meta in range(16):
                block = registry["blocks"].get(f"144:{meta}")
                if block is None:
                    continue
                wall = "_wall_" in block
                def variant(s):
                    base, suffix = s.rsplit("_", 1)
                    return base + ("_wall_" if wall else "_") + suffix

                yield version, kind, meta, variant(name), variant(names[(kind + 1) % 6])


def source_world(test):
    data = bytearray(8192)
    # Repeat every state with an extended ID and add four controls.
    cases = test * 2 + [(1343, 3, 1, s, None) for s in ("custom", "invalid", "unknown", "missing")]
    for i, (version, kind, meta, name, _) in enumerate(cases):
        x, z = i % 32, i // 32
        blocks = nbt.ByteArray([1] * 4096)
        blocks[1] = -112  # low byte of 144
        bits = nbt.ByteArray([0] * 2048)
        bits[0] = (meta * 16 + 5 + 128) % 256 - 128
        section = nbt.Compound(Y=nbt.Byte(3), Blocks=blocks, Data=bits)
        if len(test) <= i < 2 * len(test):
            section["Add"] = nbt.ByteArray([16] + [0] * 2047)
        entity = nbt.Compound(id=nbt.String("Skull" if version == 169 else "minecraft:skull"),
                              x=nbt.Int(x * 16 + 1), y=nbt.Int(48), z=nbt.Int(z * 16),
                              SkullType=nbt.Byte(kind), Rot=nbt.Byte(i % 16))
        if kind == 3:
            texture = nbt.Compound(Value=nbt.String(f"skin-{i}"), Signature=nbt.String("signed"))
            entity["Owner"] = nbt.Compound(Name=nbt.String("Test"), Score=nbt.Long(i),
                                            Properties=nbt.Compound(textures=nbt.List([texture])))
        if name == "custom":
            entity["id"] = nbt.String("mod:skull")
        elif name == "invalid":
            entity["SkullType"] = nbt.Float(3.1)
        elif name == "unknown":
            entity["SkullType"] = nbt.Byte(17)
        tiles = nbt.List[nbt.Compound]([] if name == "missing" else [entity])
        level = nbt.Compound(xPos=nbt.Int(x), zPos=nbt.Int(z), Sections=nbt.List([section]),
                             TileEntities=tiles, HeightMap=nbt.IntArray([64] * 256))
        if "_wall_" not in name:
            entity["Rot"] = (nbt.Byte, nbt.Short, nbt.Int, nbt.Long)[(i // 2) % 4](i % 16)
            level["LightPopulated"] = nbt.Byte(1)
            level["TileTicks"] = nbt.List([nbt.Compound(
                x=entity["x"], y=entity["y"], z=entity["z"], i=nbt.String("minecraft:skull"),
                t=nbt.Int(8), p=nbt.Int(1))])
        buf = io.BytesIO()
        nbt.File({"Level": level, "DataVersion": nbt.Int(version)}).write(buf)
        record = fixture(buf.getvalue(), x, z)
        assert len(record) == 12288
        struct.pack_into(">I", data, 4 * i, ((2 + i) << 8) + 1)
        struct.pack_into(">I", data, 4096 + 4 * i, 1700000000 + i)
        data.extend(record[8192:])
    return data


def orientations(exe, root, test, original):
    # Exercise all rotations and wall directions on each type. The low bit
    # of the floor mount and the no-drop flag must survive a turn in place.
    directions = ("north", "south", "west", "east")
    for turn in range(16):
        rules = {}
        for _, _, _, name, _ in test:
            prop = "facing:" + directions[turn % 4] if "_wall_" in name else f"rotation:'{turn}'"
            rules[name] = f"{name}={{Name:{name},Properties:{{{prop}}}}}"
        fields = 'ReplaceBlocks="' + ",".join(rules.values()) + '"'
        output = root / f"turn-{turn}"
        repeat = root / f"repeat-{turn}"
        for src, dst in ((root / "source", output), (output, repeat)):
            run(exe, "-w", src, "-m", "change", "--fields", fields, "-o", dst)
        actual = list(records(output / REGION))
        assert actual == list(records(repeat / REGION)), turn
        for old, new in zip(original, actual, strict=True):
            i = old[0]
            assert old[:2] == new[:2]
            if i >= len(test):
                assert old == new, (i, turn)
                continue
            _, _, meta, name, _ = test[i]
            expected = parse(old[2])
            level = expected["Level"]
            if "_wall_" in name:
                section, = level["Sections"]
                next_meta = (meta & 8) | (2 + turn % 4)
                section["Data"] = section["Data"].copy()
                section["Data"][0] = (next_meta * 16 + 5 + 128) % 256 - 128
                unchanged = meta == next_meta
            else:
                entity, = level["TileEntities"]
                unchanged = entity["Rot"] == turn
                entity["Rot"] = type(entity["Rot"])(turn)
            if unchanged:
                assert old == new, (i, turn)
            else:
                assert canonical(expected) == canonical(parse(new[2])), (i, turn)
    print("Verified 2,304 orientations and byte-identical repeat edits with both skull record formats")


def verify(args, root):
    registry = json.loads(checked(args.mapping, "ec4c09040d3554643962e57b851ba6dc19d9aca2"))
    test = list(cases(registry))
    assert len(test) == 144
    world = root / "source"
    (world / REGION).parent.mkdir(parents=True)
    data = source_world(test)
    (world / REGION).write_bytes(data)
    cmd = [args.exe, "-w", world]
    expected = defaultdict(set)
    change = {}
    for i, (_, kind, meta, name, target) in enumerate(test):
        expected[name].add(i)
        change[name] = target
    expected["skull"] = set(range(len(test))) | {2 * len(test) + 3}
    for name, group in expected.items():
        csv = root / (name + ".csv")
        run(*cmd, "-m", "select", "-q", "Palette contains " + name, "-o", csv)
        assert rows(csv) == group, (name, sorted(rows(csv) ^ group)[:8])
        count = subprocess.check_output([*cmd, "-m", "sum", "--overlay-type", "#Blocks",
                                         "--overlay-data", name], timeout=60)
        assert int(count) == len(group), (name, count)
    print("Verified 12 exact names and the broad skull alias across two save formats")

    def edit(rules, folder):
        return [*cmd, "-m", "change", "--fields", 'ReplaceBlocks="' + rules + '"', "-o", root / folder]

    run(*edit(",".join(f"{n}={n}" for n in change), "same"))
    original = list(records(world / REGION))
    assert list(records(root / "same" / REGION)) == original
    run(*edit(",".join(f"{a}={b}" for a, b in change.items()), "new"))
    run(*edit("player_head=player_wall_head,player_wall_head=player_head", "turn"))
    for old, new, turned in zip(original, records(root / "new" / REGION),
                                records(root / "turn" / REGION), strict=True):
        i = old[0]
        assert old[:2] == new[:2] == turned[:2]
        if i >= len(test):
            assert old == new == turned, i
            continue
        version, kind, meta, name, _ = test[i]
        before = parse(old[2])["Level"]
        after = parse(new[2])["Level"]
        assert canonical(before["Sections"]) == canonical(after["Sections"]), i
        entity, = before["TileEntities"]
        if kind == 3:
            actual = parse(turned[2])["Level"]
            assert canonical(before["TileEntities"]) == canonical(actual["TileEntities"]), i
            next_meta = (meta & 8) | (1 if "_wall_" in name else 2)
            section, = before["Sections"]
            section["Data"] = section["Data"].copy()
            section["Data"][0] = (next_meta * 16 + 5 + 128) % 256 - 128
            assert canonical(before["Sections"]) == canonical(actual["Sections"]), i
        else:
            assert old == turned, i
        entity.pop("Owner", None)
        entity["SkullType"] = nbt.Byte((kind + 1) % 6)
        entity["Rot"] = nbt.Byte(entity["Rot"])  # a different type creates a new record
        assert canonical(before["TileEntities"]) == canonical(after["TileEntities"]), i
    print("Verified 144 type changes, 24 owner-preserving turns, extended IDs and unknown records")
    bad = subprocess.run(edit("skull=air,player_head=stone", "bad"), timeout=60, capture_output=True)
    assert bad.returncode and b"overlapping numeric" in bad.stderr and not (root / "bad").exists()
    orientations(args.exe, root, test, original)
    assert data == (world / REGION).read_bytes()


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Enable assertions for validation")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("mapping", type=Path)
    with tempfile.TemporaryDirectory() as temp:
        verify(parser.parse_args(), Path(temp))
