"""Verify partial redstone edits on generated saves through validate_vanilla.py."""

import io

import nbtlib as n

from validate_anvil import REGION, parse, records
from validate_scripts import canonical
from validate_versions import fixture


VERSIONS = (1343, 1631, 2230, 2730, 3465, 4189, 5141)
NAMES = {93: "unpowered_repeater", 94: "powered_repeater",
         149: "unpowered_comparator", 150: "powered_comparator"}


def diodes(version):
    sections, tiles, ticks = (n.List[n.Compound]() for _ in range(3))
    before, after = {}, {}
    rules = {"repeater": "{Name:repeater,Properties:{delay:'3'}}",
             "comparator": "{Name:comparator,Properties:{powered:'true'}}"}
    modern = version >= 5141
    for row, number in enumerate(NAMES):
        comparator, powered = number >= 149, number in (94, 150)
        block = "minecraft:" + ("comparator" if comparator else "repeater")
        # Split the sixteen metadata values into two sections to leave
        # room for air in a four-bit palette, including in 1.13 chunks.
        for half in range(2):
            y = 1 + row * 2 + half
            section = n.Compound(Y=n.Byte(y))
            air = n.String("minecraft:air")
            palette = n.List([n.Compound({"": air}) if modern else n.Compound(Name=air)])
            metadata = bytearray(2048)
            for x in range(8):
                # Avoid the zero packed position, which the pre-1.13
                # upgrade drops from the pending tick list in each section.
                pos = x, y * 16, 1
                bits = x + 8 * half
                metadata[8 + x // 2] |= bits << (4 * (x % 2))
                coords = dict(zip(("x", "y", "z"), map(n.Int, pos), strict=True))
                props = dict(facing=("south", "west", "north", "east")[x % 4],
                             powered=str(powered).lower())
                if comparator:
                    props["mode"] = "subtract" if x >= 4 else "compare"
                    # The high metadata bit can disagree with the numeric ID.
                    # Check both IDs with either value through the game upgrade.
                    if version == 1343:
                        props["powered"] = str(bool(bits & 8)).lower()
                    target = dict(props, powered="true")
                    tiles.append(n.Compound(**coords, id=n.String(block), OutputSignal=n.Int(bits),
                                            marker=n.Long((1 << 40) + y * 16 + x)))
                else:
                    props.update(delay=str(bits // 4 + 1), locked=str(version != 1343 and x % 2 == 1).lower())
                    target = dict(props, delay="3")
                before[pos], after[pos] = (block, props), (block, target)
                name = "minecraft:" + NAMES[number] if version == 1343 else block
                ticks.append(n.Compound(**coords, i=n.String(name), t=n.Int(4 + y + x), p=n.Int(x % 3 - 1)))
                attrs = n.Compound({key: n.String(value) for key, value in props.items()})
                key = n.String(block)
                palette.append(n.Compound(id=key, properties=attrs) if modern
                               else n.Compound(Name=key, Properties=attrs))
            if version == 1343:
                ids = bytearray(4096)
                ids[16:24] = bytes([number]) * 8
                # Also exercise the zero-position edge separately. The
                # editor must keep the tick even if the upgrade drops it.
                ids[0] = 93
                pos = 0, y * 16, 0
                props = dict(facing="south", powered="false", locked="false", delay="1")
                before[pos] = "minecraft:repeater", props
                after[pos] = "minecraft:repeater", dict(props, delay="3")
                ticks.append(n.Compound(x=n.Int(0), y=n.Int(y * 16), z=n.Int(0),
                                        i=n.String("minecraft:unpowered_repeater"), t=n.Int(20), p=n.Int(0)))
                section.update(Blocks=n.ByteArray(memoryview(ids).cast("b")),
                               Data=n.ByteArray(memoryview(metadata).cast("b")))
            else:
                data = n.LongArray([0, 0x87654321] + [0] * 254)
                if version < 2800:
                    section.update(Palette=palette, BlockStates=data)
                else:
                    section["block_states"] = n.Compound(palette=palette, data=data)
            sections.append(section)
    body = n.Compound(xPos=n.Int(0), zPos=n.Int(0))
    if version < 2800:
        body.update(Status=n.String("full"), Sections=sections, TileEntities=tiles, TileTicks=ticks)
        body = n.Compound(Level=body)
    else:
        body.update(sections=sections, block_entities=tiles, block_ticks=ticks, yPos=n.Int(-4))
        body["status" if modern else "Status"] = n.String("minecraft:full")
    buf = io.BytesIO()
    n.File(dict(body, DataVersion=n.Int(version))).write(buf)
    return bytes(fixture(buf.getvalue(), 0, 0)), rules, before, after


def check_records(case):
    def read(folder):
        [(slot, stamp, data)] = records(case / folder / REGION)
        assert slot == 0 and int.from_bytes(stamp, "big") == 1700000000
        root = parse(data)
        return root.get("Level", root)

    before, after = read("input"), read("edited")
    tiles = "TileEntities" if "Sections" in before else "block_entities"
    ticks = "TileTicks" if "Sections" in before else "block_ticks"
    assert len(before[tiles]) == 32 and canonical(before[tiles]) == canonical(after[tiles])
    assert len(before[ticks]) == (72 if case.name == "diodes-1343" else 64)
    if case.name == "diodes-1343":
        for tick in before[ticks]:
            if tick["i"] == "minecraft:unpowered_comparator":
                tick["i"] = n.String("minecraft:powered_comparator")
        for section in after["Sections"]:
            y = int(section["Y"])
            number = (93, 94, 150, 150)[(y - 1) // 2]
            assert bytes(section["Blocks"]) == bytes([93]) + bytes(15) + bytes([number] * 8) + bytes(4072)
            bits = [8 + (x if y > 4 else x % 4) for x in range(8)]
            packed = bytes(bits[i] | bits[i + 1] << 4 for i in range(0, 8, 2))
            assert bytes(section["Data"]) == bytes([8]) + bytes(7) + packed + bytes(2036)
    assert canonical(before[ticks]) == canonical(after[ticks]), case.name
    print(f"{case.name} retained all 32 comparator records and {len(before[ticks])} scheduled updates")
