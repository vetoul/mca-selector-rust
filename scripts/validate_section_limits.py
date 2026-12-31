"""Exercise vertical pastes between two generated regions of different chunk heights."""

import argparse
from pathlib import Path
from tempfile import TemporaryDirectory

import nbtlib as n

from validate_anvil import REGION, parse, records
from validate_biomes import add_chunk
from validate_scripts import canonical, run

DESTINATION = Path("region/r.1.0.mca")


def chunk(slot, source):
    # Adjacent chunks deliberately disagree about their limits. A single
    # height per region would erase edge sections for some of these columns.
    start, stop = -(slot % 8 + 1), 2 + slot // 8 % 8
    version = (2834, 2844, 3465, 5141)[slot // 64 % 4]
    origin = (n.Byte, n.Short, n.Int, n.Long)[slot // 256]
    label, biome = ("source", "desert") if source else ("destination", "plains")

    def row(y):
        value = n.Compound(Y=n.Byte(y))
        if start <= y < stop:
            value["biomes"] = n.Compound(palette=n.List([n.String("minecraft:" + biome)]))
            value["id"] = n.String(f"{label} {slot} {y}")
        else:
            value["BlockLight"] = n.ByteArray([5] * 2048)
        return value

    marker = 100 if source else 200
    level = n.Compound(xPos=n.Int(slot % 32 + (0 if source else 32)), zPos=n.Int(slot // 32),
                       yPos=origin(start), PostProcessing=n.List([
                           n.List([n.Short(marker + y)]) for y in range(start, stop)]))
    level["Sections" if version < 2844 else "sections"] = n.List([row(y) for y in range(start - 1, stop + 1)])
    root = n.File({"Level": level} if version < 2844 else level)
    root["DataVersion"] = n.Int(version)
    return root


def expected(raw, slot, shift):
    control = parse(raw)
    level = control.get("Level", control)
    rows = level["PostProcessing"]
    start = int(level["yPos"])
    # Copy from the bottom through zero, or from zero to the top. The
    # destination outside that shifted interval retains its original data.
    selected = range(start, 1) if shift == 1 else range(0, start + len(rows))
    for row in level["Sections" if "Level" in control else "sections"]:
        y = int(row["Y"])
        old = y - shift
        row.pop("BlockLight", None)
        if old in selected:
            row["biomes"]["palette"][0] = n.String("minecraft:desert")
            row["id"] = n.String(f"source {slot} {old}")
            rows[y - start][0] = n.Short(100 + old)
    return control


def legacy_chunk(rows, village=None, neighbor=False):
    """1.16.5 terrain, embedded mobs and POI. Each row is (section Y, imported)."""
    sections, tiles, mobs, blocks, fluids = [], [], [], [], []
    biomes = [1] * 1024
    processing = [n.List[n.Short]() for _ in range(16)]
    sites = n.Compound()
    for y, imported in rows:
        base = y * 16
        names = ["gold_block" if imported else "stone", "chest", "blast_furnace", "water", "redstone_lamp"]
        palette = n.List([n.Compound(Name=n.String("minecraft:" + name)) for name in names])
        words = [0] * 256
        # X=1..4, Z=1, Y=5 within the section, four bits per block.
        words[5 * 16 + 1] = 0x43210
        sections.append(n.Compound(Y=n.Byte(y), Palette=palette, BlockStates=n.LongArray(words)))
        if imported:
            biomes[64 * y:64 * (y + 1)] = [4] * 64
        item = n.Compound(id=n.String("minecraft:gold_ingot" if imported else "minecraft:diamond"),
                          Slot=n.Byte(0), Count=n.Byte(1))
        for x, items in [(1, [item]), (2, [])]:
            tiles.append(n.Compound(x=n.Int(x), y=n.Int(base + 5), z=n.Int(1),
                                    id=palette[x]["Name"], Items=n.List[n.Compound](items)))
        mobs.append(n.Compound(id=n.String("minecraft:sheep" if imported else "minecraft:pig"),
                              Pos=n.List([n.Double(1.5), n.Double(base + 6), n.Double(1.5)]),
                              UUID=n.IntArray([22, 23, 24 + int(imported), 901 + y])))
        for x, ticks in [(3, fluids), (4, blocks)]:
            ticks.append(n.Compound(i=palette[x]["Name"], x=n.Int(x), y=n.Int(base + 5), z=n.Int(1),
                                    t=n.Int(19 if imported else 31), p=n.Int(0)))
        processing[y].append(n.Short(0x158 if imported else 0x157))
        site = n.Compound(pos=n.IntArray([2, base + 5, 1]), type=n.String("minecraft:armorer"),
                          free_tickets=n.Int(int(imported)))
        sites[str(y)] = n.Compound(Valid=n.Byte(1), Records=n.List([site]))

    starts, refs = n.Compound(), n.Compound()
    if village is not None:
        refs["Village"] = n.LongArray([0])
        if not neighbor:
            box = n.IntArray([3, village * 16 + 3, 0, 18, village * 16 + 12, 9])
            piece = n.Compound(id=n.String("minecraft:jigsaw"), BB=box)
            starts["Village"] = n.Compound(id=n.String("Village"), ChunkX=n.Int(0), ChunkZ=n.Int(0),
                                           BB=box, Children=n.List([piece]))
    level = n.Compound(xPos=n.Int(neighbor), zPos=n.Int(0), Status=n.String("full"),
                       Biomes=n.IntArray(biomes), Sections=n.List[n.Compound](sorted(sections, key=lambda s: s["Y"])),
                       TileEntities=n.List[n.Compound](tiles), Entities=n.List[n.Compound](mobs),
                       TileTicks=n.List[n.Compound](blocks), LiquidTicks=n.List[n.Compound](fluids),
                       PostProcessing=n.List[n.List](processing), Structures=n.Compound(Starts=starts, References=refs))
    return n.File(dict(DataVersion=n.Int(2586), Level=level)), n.File(dict(DataVersion=n.Int(2586), Sections=sites))


def verify_legacy(exe, root):
    poi = Path("poi") / REGION.name
    for edge, shift, scope in [(15, -1, "15:"), (0, 1, ":0")]:
        target = edge + shift
        source, incoming = legacy_chunk([(edge, True)])
        dst_rows = [(edge, False), (7, False)]
        destination, sites = legacy_chunk([*dst_rows, (target, False)], edge)
        neighbor, _ = legacy_chunk([], edge, neighbor=True)
        for has_poi in (False, True):
            base = root / f"legacy-{edge}-{has_poi}"
            src, dst, out = base / "src", base / "dst", base / "out"
            inputs = {src / REGION: [source], dst / REGION: [destination, neighbor], dst / poi: [sites]}
            if has_poi:
                inputs[src / poi] = [incoming]
            before = {}
            for path, chunks in inputs.items():
                path.parent.mkdir(parents=True)
                data = bytearray(8192)
                for slot, tag in enumerate(chunks):
                    add_chunk(data, slot, tag)
                path.write_bytes(data)
                before[path] = data
            run(exe, "-m", "import", "-w", dst, "--source-world", src, "--overwrite",
                "--move-structure-references", "--sections", scope, "--y-offset", str(shift), "-o", out)
            assert all(path.read_bytes() == data for path, data in before.items())
            expected_chunk, expected_poi = legacy_chunk([*dst_rows, (target, True)], edge)
            if not has_poi:
                del expected_poi["Sections"][str(target)]
            for layer, wanted in [(REGION, [expected_chunk, neighbor]), (poi, [expected_poi])]:
                for (slot, stamp, raw), (old_slot, old_stamp, _), control in zip(
                        records(out / layer), records(dst / layer), wanted, strict=True):
                    assert (slot, stamp) == (old_slot, old_stamp)
                    actual = parse(raw)
                    if control is expected_chunk:
                        # Only the imported sheep gets a newly allocated UUID.
                        copied = actual["Level"]["Entities"][-1]["UUID"]
                        assert list(copied) != list(source["Level"]["Entities"][0]["UUID"])
                        control["Level"]["Entities"][-1]["UUID"] = copied
                    assert canonical(actual) == canonical(control), (edge, has_poi, layer, slot)
    print("Verified 1.16.5 terrain, inventories, mobs, ticks, biomes and village links with and without source POI")


def verify(exe, root):
    src, dst = root / "src", root / "dst"
    originals = {}
    for path in (src / REGION, dst / DESTINATION):
        data = bytearray(8192)
        for slot in range(1024):
            add_chunk(data, slot, chunk(slot, path == src / REGION))
        path.parent.mkdir(parents=True)
        path.write_bytes(data)
        originals[path] = data

    for scope, shift in [("0:", -1), (":0", 1)]:
        out = root / f"out{shift}"
        run(exe, "-m", "import", "--overwrite", "-w", dst, "--source-world", src,
            "--x-offset", "32", "--sections=" + scope, "--y-offset", str(shift), "-o", out)
        count = 0
        for prior, after in zip(records(dst / DESTINATION), records(out / DESTINATION), strict=True):
            slot, stamp, raw = prior
            assert after[:2] == (slot, stamp)
            assert canonical(parse(after[2])) == canonical(expected(raw, slot, shift)), (slot, shift)
            count += 1
        assert count == 1024
        assert all(path.read_bytes() == data for path, data in originals.items())
        print(f"Verified {count} pastes across 64 height ranges and four versions at Y offset {shift}")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run without Python optimization to enable verification")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    with TemporaryDirectory(prefix="mca-vertical-") as temp:
        exe = parser.parse_args().exe.resolve()
        verify_legacy(exe, Path(temp))
        verify(exe, Path(temp))
