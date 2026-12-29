"""Compare numeric banner reads and edits to the pinned PrismarineJS item registry."""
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
    for version in [169, 1343]:
        for base in range(16):
            name = registry["items"][f"425:{base}"].removeprefix("minecraft:")
            for block in (176, 177):
                for meta in range(16):
                    if f"{block}:{meta}" in registry["blocks"]:
                        exact = name if block == 176 else name.replace("_banner", "_wall_banner")
                        yield version, base, block, meta, exact


def section_data(meta):
    return (16 * meta + 5 + 128) % 256 - 128


def generate(cases):
    data = bytearray(8192)
    # A subset of extended IDs, then invalid, custom and missing records.
    rows = cases + cases[::4] + [cases[0]] * 4
    for i, (version, base, block, meta, _) in enumerate(rows):
        x, z = i % 32, i // 32
        ids = nbt.ByteArray([0] * 4096)
        ids[1] = block - 256
        bits = nbt.ByteArray([0] * 2048)
        bits[0] = section_data(meta)
        section = nbt.Compound(Y=nbt.Byte(3), Blocks=ids, Data=bits)
        if len(cases) <= i < len(rows) - 4:
            section["Add"] = nbt.ByteArray([16] + [0] * 2047)
        record = nbt.Compound(
            id=nbt.String("Banner" if version == 169 else "minecraft:banner"),
            x=nbt.Int(x * 16 + 1), y=nbt.Int(48), z=nbt.Int(z * 16),
            Base=(nbt.Byte, nbt.Short, nbt.Int, nbt.Long)[i % 4](base),
            Patterns=nbt.List([nbt.Compound(Color=nbt.Int(7), Pattern=nbt.String("bo")),
                               nbt.Compound(Color=nbt.Int(1), Pattern=nbt.String("cr"))]),
            CustomName=nbt.String("旗 №" + str(i)), CustomList=nbt.List[nbt.Short]())
        if i == len(rows) - 4:
            record["Base"] = nbt.Float(0.5)
        if i == len(rows) - 3:
            record["Base"] = nbt.Int(16)
        if i == len(rows) - 2:
            record["id"] = nbt.String("mod:banner")
        tiles = nbt.List[nbt.Compound]([] if i == len(rows) - 1 else [record])
        level = nbt.Compound(xPos=nbt.Int(x), zPos=nbt.Int(z), Sections=nbt.List([section]),
                             TileEntities=tiles, HeightMap=nbt.IntArray([64] * 256))
        tick_id = "minecraft:standing_banner" if block == 176 else "minecraft:wall_banner"
        level["LightPopulated"] = nbt.Byte(1)
        level["TileTicks"] = nbt.List([nbt.Compound(
            x=record["x"], y=record["y"], z=record["z"], i=nbt.String(tick_id),
            t=nbt.Int(8), p=nbt.Int(1))])
        buf = io.BytesIO()
        nbt.File({"Level": level, "DataVersion": nbt.Int(version)}).write(buf)
        chunk = fixture(buf.getvalue(), x, z)
        assert len(chunk) == 12288
        struct.pack_into(">I", data, 4*i, ((2+i) << 8) + 1)
        struct.pack_into(">I", data, 4096+4*i, 1700000000+i)
        data.extend(chunk[8192:])
    return data, len(rows)


def verify(args, root):
    registry = json.loads(checked(args.mapping, "ec4c09040d3554643962e57b851ba6dc19d9aca2"))
    valid = list(cases(registry))
    assert len(valid) == 640
    world = root / "source"
    (world / REGION).parent.mkdir(parents=True)
    original, count = generate(valid)
    (world / REGION).write_bytes(original)
    cmd = [args.exe, "-w", world]
    expected = defaultdict(set)
    colors = {}
    for i, (_, base, block, meta, name) in enumerate(valid):
        expected[name].add(i)
        expected["standing_banner" if block == 176 else "wall_banner"].add(i)
        colors[base, block] = name
    expected["standing_banner"].add(count-1)  # no block entity
    for name, matches in expected.items():
        csv = root / (name + ".csv")
        run(*cmd, "-m", "select", "-q", "Palette contains " + name, "-o", csv)
        actual = rows(csv)
        assert actual == matches, (name, sorted(actual ^ matches)[:12])
        total = subprocess.check_output([*cmd, "-m", "sum", "--overlay-type", "#Blocks",
                                         "--overlay-data", name], timeout=60)
        assert int(total) == len(matches), (name, total)
    print("Verified 32 colors and mounts plus both aliases on 804 slots")

    def edit(rules, destination):
        return [*cmd, "-m", "change", "--fields", 'ReplaceBlocks="' + rules + '"', "-o", root / destination]

    rules = ",".join(f"{name}={colors[(base+1)%16,block]}" for (base, block), name in colors.items())
    run(*edit(rules, "dye"))
    run(*edit("standing_banner=wall_banner,wall_banner=standing_banner", "mount"))
    source, dyed, moved = (records(root / path / REGION) for path in ["source", "dye", "mount"])
    for old, new, turned in zip(source, dyed, moved, strict=True):
        i = old[0]
        assert old[:2] == new[:2] == turned[:2]
        if i >= len(valid):
            assert old == new
            if i != count-1:
                assert old == turned
            continue
        _, base, block, meta, name = valid[i]
        before, after, changed = (parse(item[2])["Level"] for item in (old, new, turned))
        assert not changed.get("TileTicks"), i
        assert canonical(before["TileEntities"]) == canonical(changed["TileEntities"]), i
        tile, = before["TileEntities"]
        tile["Base"] = type(tile["Base"])((base + 1) % 16)
        assert canonical(before) == canonical(after), i
        section, = before["Sections"]
        section["Blocks"] = section["Blocks"].copy()
        section["Data"] = section["Data"].copy()
        section["Blocks"][1] = (177 if block == 176 else 176) - 256
        section["Data"][0] = section_data(2 if block == 176 else 0)
        assert canonical(before["Sections"]) == canonical(changed["Sections"]), i
    for j, alias in enumerate(("standing_banner", "wall_banner")):
        specific = colors[0, 176+j]
        dest = f"overlap-{j}"
        result = subprocess.run(edit(f"{alias}=air,{specific}=stone", dest), capture_output=True, timeout=60)
        assert result.returncode and b"overlapping numeric" in result.stderr and not (root / dest).exists()
    assert original == (world / REGION).read_bytes()
    print("Verified 640 recolors and 640 remounts, including patterns, custom names and empty list types")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Enable assertions for validation")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("mapping", type=Path)
    with tempfile.TemporaryDirectory() as temp:
        verify(parser.parse_args(), Path(temp))
