"""Disposable, inert command records for the vanilla block entity round trip."""

import io

import nbtlib as n

from validate_scripts import canonical
from validate_shulkers import FACINGS, inspect
from validate_versions import fixture

VERSIONS = (1343, 1631, 2230, 2730, 3465, 4189)
MODES = {"command_block": 137, "repeating_command_block": 210, "chain_command_block": 211}


def commands(version):
    sections = n.List[n.Compound]()
    entities = n.List[n.Compound]()
    before, after = {}, {}
    names = list(MODES)
    rules = dict(zip(names, names[1:] + names[:1], strict=True))
    for y, (name, block) in enumerate(MODES.items()):
        section = n.Compound(Y=n.Byte(y))
        palette = n.List[n.Compound]([n.Compound(Name=n.String("minecraft:air"))])
        data = [0] * 256
        metadata = [0] * 2048
        for x in range(12):
            # This is deliberately invalid command text. Only deserialize it.
            entities.append(n.Compound(
                id=n.String("minecraft:command_block"), x=n.Int(x), y=n.Int(y * 16), z=n.Int(0),
                Command=n.String(f"fixture-{x}-{y}-雪"), SuccessCount=n.Int(x + 1),
                auto=n.Byte(0), powered=n.Byte(0), conditionMet=n.Byte(x % 2),
                TrackOutput=n.Byte(1), LastExecution=n.Long((1 << 34) + x),
                history=n.List[n.Long]()))
            props = {"facing": FACINGS[x % 6], "conditional": str(x >= 6).lower()}
            before[x, y * 16, 0] = ("minecraft:" + name, props)
            after[x, y * 16, 0] = ("minecraft:" + rules[name], props)
            metadata[x // 2] |= (x % 6 + 8 * (x // 6)) << (4 * (x % 2))
            data[0] |= len(palette) << (4 * x)
            palette.append(n.Compound(Name=n.String("minecraft:" + name),
                                      Properties=n.Compound({k: n.String(v) for k, v in props.items()})))
        if version == 1343:
            section.update(Blocks=n.ByteArray([block - 256] * 12 + [0] * 4084),
                           Data=n.ByteArray([v if v < 128 else v - 256 for v in metadata]))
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
    return bytes(fixture(buf.getvalue(), 0, 0)), rules, before, after


def check_records(case):
    original, _, tiles = inspect(case / "input")
    result, _, edited = inspect(case / "edited")
    assert original == result and len(tiles) == 36
    assert edited.keys() == tiles.keys(), (case.name, len(edited), len(tiles))
    for pos, tile in tiles.items():
        assert canonical(edited[pos]) == canonical(tile), (case.name, pos)
        assert edited[pos]["history"].subtype == n.Long
    print(f"{case.name} kept all 36 typed command records")
