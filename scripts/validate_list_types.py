"""Verify empty NBT list types in partial imports and block edits with nbtlib."""
import struct
from pathlib import Path
from tempfile import TemporaryDirectory
import nbtlib as nbt
from validate_anvil import parse, records
from validate_scripts import canonical, run
from validate_transfers import START, VERSION, put, terrain


def layer_docs(x, z, rows, name):
    chunk = terrain(x, z)
    chunk.root_name = name
    actors = nbt.File({"DataVersion": nbt.Int(VERSION), "Position": nbt.IntArray([x, z])},
                      root_name=name)
    poi = nbt.File({"DataVersion": nbt.Int(VERSION), "Sections": nbt.Compound()}, root_name=name)

    def fields(y, kind):
        return nbt.Compound({"marker": nbt.String(f"{name}/{y}"),
                             "nested": nbt.List([nbt.Compound({"empty": nbt.List[kind]()})])})

    chunk["sections"] = nbt.List([nbt.Compound(Y=nbt.Byte(y), **fields(y, kind))
                                  for y, kind in rows])
    indexed = [nbt.List[nbt.Short]() for _ in range(24)]
    for y, kind in rows:
        indexed[y + 4] = nbt.List[kind]()
    chunk["PostProcessing"] = nbt.List[nbt.List](indexed)
    # The two starts represent the same family under different spellings.
    key = "minecraft:mineshaft" if name == "source" else "Mineshaft"
    pieces = nbt.List([nbt.Compound(
        id=nbt.String("mine"), BB=nbt.IntArray([x * 16, y * 16, z * 16, x * 16 + 4, y * 16 + 7, z * 16 + 4]),
        **fields(y, kind)) for y, kind in rows])
    start = nbt.Compound(id=nbt.String("mineshaft"), ChunkX=nbt.Int(x), ChunkZ=nbt.Int(z),
                         Children=pieces)
    chunk["structures"] = nbt.Compound(starts=nbt.Compound({key: start}))
    actors["Entities"] = nbt.List([nbt.Compound(
        id=nbt.String("minecraft:pig"), Pos=nbt.List[nbt.Double]([x * 16 + 1, y * 16 + 2, z * 16 + 3]),
        **fields(y, kind)) for y, kind in rows])
    for y, kind in rows:
        poi["Sections"][str(y)] = nbt.Compound(
            Records=nbt.List([nbt.Compound(pos=nbt.IntArray([x * 16 + 1, y * 16 + 2, z * 16 + 3]),
                                           **fields(y, kind))]))
    return {"region": chunk, "entities": actors, "poi": poi}


def check(root, exe, partial, sidecars=True):
    src, dst, out = root / "source", root / "destination", root / "out"
    before = []
    expected = {}
    for folder, name, location, rows in [
        (src, "source", START, [(5, nbt.Byte), (2, nbt.Double), (-1, nbt.List)]),
        (dst, "base", START if partial else (1, 1),
         [(6, nbt.String), (3, nbt.Int), (0, nbt.Compound)])]:
        for layer, doc in layer_docs(*location, rows, name).items():
            if sidecars or folder == dst or layer == "region":
                before.append(put(folder, layer, doc, location))
        for y, kind in rows:
            if (folder == src and y == 2) or (folder == dst and partial and y != 3):
                expected[f"{name}/{y}"] = (y + int(folder == src), kind.tag_id)
    run(exe, "-m", "import", "-w", dst, "--source-world", src, "--sections", "2",
        "--y-offset", "1", "--overwrite", "-o", out)
    for file, raw in before:
        assert file.read_bytes() == raw, file
    for layer in ("region", "entities", "poi"):
        row = next(record for slot, _, record in records(out / layer / "r.0.0.mca")
                   if slot == START[0] + 32 * START[1])
        result = parse(row)
        assert result.root_name == ("base" if partial else "source")
        if layer == "region":
            items = [(int(s["Y"]), s) for s in result["sections"]]
            post = result["PostProcessing"]
            assert len(post) == 24
            for y, kind in expected.values():
                assert post[y + 4].subtype.tag_id == kind, (y, post[y + 4])
            starts = result["structures"]["starts"]
            key = "Mineshaft" if partial else "minecraft:mineshaft"
            assert list(starts) == [key]
            children = starts[key]["Children"]
            pieces = {str(c["marker"]): (int(c["BB"][1]) // 16, c["nested"][0]["empty"].subtype.tag_id)
                      for c in children}
            assert pieces == expected and len(pieces) == len(children), (pieces, expected)
        elif layer == "entities":
            items = [(int(e["Pos"][1]) // 16, e) for e in result["Entities"]]
        else:
            items = [(int(y), s["Records"][0]) for y, s in result["Sections"].items()]
        want = dict(expected)
        if not sidecars and layer != "region":
            del want["source/2"]
        got = {str(item["marker"]): (y, item["nested"][0]["empty"].subtype.tag_id)
               for y, item in items}
        assert got == want and len(items) == len(want), (partial, sidecars, layer, got, want)


def check_replacement(root, exe):
    """Two filters remove different positions from the same list in succession."""
    src, out = root / "source", root / "result"
    doc = terrain(0, 0)
    palette = nbt.List([nbt.Compound(Name=nbt.String("minecraft:" + name))
                        for name in ("air", "barrel")])
    states = nbt.Compound(palette=palette, data=nbt.LongArray([1] + [0] * 255))
    doc["sections"] = nbt.List([nbt.Compound(Y=nbt.Byte(0), block_states=states)])

    def block(x, y, kind):
        return nbt.Compound(x=nbt.Int(x), y=nbt.Int(y), z=nbt.Int(0),
                            id=nbt.String("minecraft:barrel"), custom=nbt.List[kind]())

    for key in ("block_entities", "block_ticks"):
        doc[key] = nbt.List([block(0, 16, nbt.Float), block(0, 0, nbt.Int), block(1, 0, nbt.String)])
    doc["fluid_ticks"] = nbt.List([block(0, 0, nbt.Int), block(0, 16, nbt.String)])
    records_at_zero = nbt.List([nbt.Compound(pos=nbt.IntArray([x, 0, 0]), custom=nbt.List[kind]())
                                for x, kind in enumerate([nbt.Byte, nbt.Compound])])
    poi = nbt.File({"DataVersion": nbt.Int(VERSION), "Sections": nbt.Compound({
        "0": nbt.Compound(Records=records_at_zero)})})
    before = [put(src, "region", doc, (0, 0)), put(src, "poi", poi, (0, 0))]
    run(exe, "-m", "change", "-w", src, "--fields",
        "DeleteSections=1,ReplaceBlocks=barrel=stone", "-o", out)
    for file, raw in before:
        assert file.read_bytes() == raw, file
    (_, _, raw), = records(out / "region/r.0.0.mca")
    changed = parse(raw)
    for key in ("block_entities", "block_ticks"):
        item, = changed[key]
        assert item["x"] == 1 and item["custom"].subtype == nbt.String, (key, item)
    assert not changed["fluid_ticks"] and changed["fluid_ticks"].subtype == nbt.Compound
    (_, _, raw), = records(out / "poi/r.0.0.mca")
    item, = parse(raw)["Sections"]["0"]["Records"]
    assert item["pos"][0] == 1 and item["custom"].subtype == nbt.Compound, item


def check_palette(root, exe, version):
    """Track all 4,096 cells when 5-bit states shrink to 4-bit states."""
    src, out = root / "source", root / "out"
    modern = version >= 5009
    wrapped = version <= 2834
    nested = version >= 2834
    props = "properties" if modern else "Properties"

    def state(name, **extra):
        key = "Name" if not modern else "id" if props in extra else ""
        return nbt.Compound({key: nbt.String(name), **extra})

    def machine(kind, facing):
        queue = nbt.Compound(slots=nbt.List[kind]())
        return state("mod:machine", queues=nbt.List([queue]),
                     **{props: nbt.Compound(facing=nbt.String(facing))})

    def states(after):
        facing = "south" if after else "north"
        return [state("minecraft:dirt" if after else "minecraft:stone"),
                machine(nbt.Long, facing), machine(nbt.Int, facing),
                state("mod:sensor", offset=nbt.Double(0.0)),
                state("mod:sensor", offset=nbt.Double(-0.0)),
                state("mod:empty", jobs=nbt.List[nbt.Compound]())]

    initial = states(False)
    # Unused slots have the same keys as live states. Their types must not
    # leak into a new occupant after compaction.
    palette = nbt.List([machine(nbt.Byte, "up") for _ in range(12)] + initial)
    indices = [(4095 - i) % len(initial) for i in range(4096)]
    packed = 0
    for i, index in enumerate(indices):
        shift = i * 5 if version < 2529 else i // 12 * 64 + i % 12 * 5
        packed |= (index + 12) << shift
    count = 320 if version < 2529 else 342
    raw = packed.to_bytes(count * 8, "little")
    data = nbt.LongArray(struct.unpack(f"<{count}q", raw))
    section = nbt.Compound(Y=nbt.Byte(0))
    if nested:
        section["block_states"] = nbt.Compound(palette=palette, data=data)
    else:
        section.update(Palette=palette, BlockStates=data)
    doc = nbt.File({"DataVersion": nbt.Int(version)}, root_name="palette")
    if wrapped:
        doc["Level"] = nbt.Compound()
    body = doc.get("Level", doc)
    body.update(xPos=nbt.Int(0), zPos=nbt.Int(0), Status=nbt.String("full"))
    key = "Sections" if wrapped else "sections"
    removed = nbt.Compound(Y=nbt.Byte(1), marker=nbt.List[nbt.Float]())
    body[key] = nbt.List([removed, section])
    file, before = put(src, "region", doc, (0, 0))
    rule = "mod:machine={Name:'mod:machine',Properties:{facing:'south'}}"
    run(exe, "-m", "change", "-w", src, "--fields",
        f'DeleteSections=1,ReplaceBlocks="stone=dirt,{rule}"', "-o", out)
    assert file.read_bytes() == before
    (_, _, record), = records(out / "region/r.0.0.mca")
    result = parse(record)
    assert result.root_name == "palette"
    rows = result.get("Level", result)[key]
    # 21w37a already uses per-section storage under Level.Sections.
    # Clearing an extension-only row must not create a block palette or
    # discard the element type of the mod's empty list.
    assert len(rows) == (2 if nested else 1), version
    if nested:
        marker, = (item for item in rows if int(item["Y"]) == 1)
        assert canonical(marker) == canonical(removed), (version, marker)
        assert marker["marker"].subtype is nbt.Float
    row, = (item for item in rows if int(item["Y"]) == 0)
    storage = row.get("block_states", row)
    actual = storage["palette" if nested else "Palette"]
    words = storage["data" if nested else "BlockStates"]
    expected = states(True)
    assert len(words) == 256 and len(actual) == len(expected), (version, actual)
    # Compare exact types and signed zero as well as values. Compare every
    # cell separately so a correct palette with bad indices still fails.
    for i, old in enumerate(indices):
        slot = int(words[i // 16]) >> (i % 16 * 4) & 15
        want, got = expected[old], actual[slot]
        assert canonical(want) == canonical(got), (version, i, want, got)
        if "offset" in want:
            assert struct.pack(">d", want["offset"]) == struct.pack(">d", got["offset"]), (version, i)
    return len(indices)


def main():
    import argparse
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    exe = parser.parse_args().exe.resolve()
    for partial, sidecars in ((True, True), (False, True), (True, False)):
        with TemporaryDirectory() as tmp:
            check(Path(tmp), exe, partial, sidecars)
    with TemporaryDirectory() as tmp:
        check_replacement(Path(tmp), exe)
    checked = 0
    for version in (1631, 2230, 2730, 2834, 3465, 5141):
        with TemporaryDirectory() as tmp:
            checked += check_palette(Path(tmp), exe, version)
    print("Verified typed lists after three partial imports and a combined section and block edit")
    print(f"Verified {checked:,} block positions in six palettes with modded state data")


if __name__ == "__main__":
    main()
