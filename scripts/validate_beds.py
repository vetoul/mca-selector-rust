"""Verify per-half bed colors, including pairs across selected chunk borders."""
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
            assert canonical(before["Sections"]) == canonical(after["Sections"]), slot
            tile, = before["TileEntities"]
            tile["color"] = type(tile["color"])(15 - int(tile["color"]))
            assert canonical(before["TileEntities"]) == canonical(after["TileEntities"]), slot
        assert seen == set(range(580))
    assert original == (src / REGION).read_bytes()
    print("Verified 512 bed halves, 68 controls and a one-sided selection at a chunk border")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Enable assertions for validation")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("mapping", type=Path)
    with tempfile.TemporaryDirectory() as temp:
        verify(parser.parse_args(), Path(temp))
