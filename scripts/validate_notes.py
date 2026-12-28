"""Verify note block edits before and after flattening through validate_vanilla.py."""

import io

import nbtlib as n

from validate_anvil import REGION, parse, records
from validate_scripts import canonical
from validate_versions import fixture


def settings(version):
    if version < 704:
        return dict(powered="true")
    if version < 1343:
        return dict(note="17", powered="false")
    return dict(note="17")


def notes(version):
    sections, tiles = n.List[n.Compound](), n.List[n.Compound]()
    before, after = {}, {}
    modern = version >= 5141
    patch = settings(version)
    tile = "Music" if version < 704 else "minecraft:noteblock"
    block = "minecraft:note_block"
    # All pitches and both power states. Keep each palette within four bits
    # and leave air below the numeric blocks for a predictable upgrade.
    for row in range(5):
        section = n.Compound(Y=n.Byte(row + 1))
        air = n.String("minecraft:air")
        palette = n.List([n.Compound({"": air}) if modern else n.Compound(Name=air)])
        for x in range(10):
            pos = x, (row + 1) * 16, 1
            pitch, powered = row * 5 + x // 2, x % 2
            instrument = "harp" if version <= 1343 or x < 5 else "flute"
            props = dict(note=str(pitch), powered=str(bool(powered)).lower(), instrument=instrument)
            before[pos], after[pos] = (block, props), (block, dict(props, **patch))
            if version <= 1343:
                tiles.append(n.Compound(id=n.String(tile), x=n.Int(x), y=n.Int(pos[1]),
                                        z=n.Int(1), note=n.Byte(pitch), powered=n.Byte(powered),
                                        marker=n.Long((1 << 40) + x + 10 * row)))
            else:
                attrs = n.Compound({k: n.String(v) for k, v in props.items()})
                palette.append(n.Compound(id=n.String(block), properties=attrs) if modern
                               else n.Compound(Name=n.String(block), Properties=attrs))
        if version <= 1343:
            ids = bytes(16) + bytes([25]) * 10 + bytes(4070)
            section.update(Blocks=n.ByteArray(memoryview(ids).cast("b")), Data=n.ByteArray([0] * 2048))
        else:
            data = n.LongArray([0, 0xA987654321] + [0] * 254)
            if version < 2800:
                section.update(Palette=palette, BlockStates=data)
            else:
                section["block_states"] = n.Compound(palette=palette, data=data)
        sections.append(section)
    body = n.Compound(xPos=n.Int(0), zPos=n.Int(0))
    if version < 2800:
        body.update(Status=n.String("full"), Sections=sections, TileEntities=tiles)
        body = n.Compound(Level=body)
    else:
        body.update(sections=sections, block_entities=tiles, yPos=n.Int(-4))
        body["status" if modern else "Status"] = n.String("minecraft:full")
    buf = io.BytesIO()
    n.File(dict(body, DataVersion=n.Int(version))).write(buf)
    fields = ",".join(f"{k}:'{v}'" for k, v in patch.items())
    rules = {"note_block": "{Name:note_block,Properties:{" + fields + "}}"}
    return bytes(fixture(buf.getvalue(), 0, 0)), rules, before, after


def check_numeric_notes(case, version):
    def read(folder):
        [(slot, stamp, data)] = records(case / folder / REGION)
        assert slot == 0 and int.from_bytes(stamp, "big") == 1700000000
        return parse(data)

    before, after = read("input"), read("edited")
    tiles = before["Level"]["TileEntities"]
    assert len(tiles) == 50
    for record in tiles:
        if version >= 704:
            record["note"] = n.Byte(17)
        if version < 1343:
            record["powered"] = n.Byte(int(version < 704))
    assert canonical(before) == canonical(after)
