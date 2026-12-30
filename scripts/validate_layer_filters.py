"""Compare sparse three-layer CSVs to independent coordinates and Java 2.9."""
import argparse
import gzip
import io
import os
from pathlib import Path
import struct
from tempfile import TemporaryDirectory
import zlib

import nbtlib as nbt

from validate_filters import chunk
from validate_scripts import run


# Terrain, entities and POI. The second region has only the latter two.
SLOTS = (
    (1, None, None), (2, None, None), (1, 2, None), (2, None, 1),
    (2, 2, 2), (1, 1, 1), (None, 1, None), (None, None, 1),
    (None, 1, 2), (None, None, None), (1, 1, 2), (2, 1, 1),
)


def create(world, *, mixed_names=False, unnamed=False):
    originals = {}
    for region in range(2):
        for ix, layer in enumerate(("region", "entities", "poi")):
            if region and not ix:
                continue
            data = bytearray(8192)
            for i, combo in enumerate(SLOTS):
                codec = combo[ix]
                if not codec:
                    continue
                stream = io.BytesIO()
                if ix == 2:
                    value = nbt.File({"DataVersion": nbt.Int(3465), "Sections": nbt.Compound()})
                else:
                    value = chunk(i, 0, ix == 1)
                    if mixed_names and ix == 0:
                        biomes = value["sections"][0]["biomes"]["palette"]
                        if i == 2:
                            biomes[0] = nbt.String("desert")
                        elif i == 5:
                            biomes.append(nbt.String("desert"))
                        # One bare name at 3, both spellings at 5.
                        if i == 3:
                            value["sections"][0]["block_states"]["palette"][0]["Name"] = nbt.String("stone")
                        elif i == 4:
                            value["Status"] = nbt.String("minecraft:full")
                        elif i == 5:
                            value["Status"] = nbt.String("mod:phase")
                            value["sections"][0]["block_states"]["palette"].append(
                                nbt.Compound(Name=nbt.String("stone")))
                        elif i == 11:
                            del value["Status"]
                            # Two distinct block names expose false positives for
                            # an exact query that accidentally lists stone twice.
                            clay = nbt.Compound(Name=nbt.String("minecraft:clay"))
                            value["sections"].append(nbt.Compound(
                                Y=nbt.Byte(4), block_states=nbt.Compound(palette=nbt.List([clay]))))
                    if ix == 1:
                        value["Position"] = nbt.IntArray([region * 32 + i, 0])
                        if mixed_names and i in (5, 10):
                            # Two IDs at 5, only the bare one at 10.
                            value["Entities"][-1]["id"] = nbt.String("pig")
                        if mixed_names and i in (4, 10, 11):
                            # Nested IDs do not participate in name or count filters.
                            cow = nbt.Compound(id=nbt.String("minecraft:cow"))
                            value["Entities"][0]["Passengers"] = nbt.List([cow])
                        if mixed_names and i == 11:
                            extra = nbt.Compound()
                            if not unnamed:
                                extra["id"] = nbt.String("minecraft:sheep")
                            value["Entities"].append(extra)
                value.write(stream)
                raw = stream.getvalue()
                packed = gzip.compress(raw, mtime=0) if codec == 1 else zlib.compress(raw)
                record = bytes([codec]) + packed
                assert len(record) <= 4092
                struct.pack_into(">I", data, i * 4, ((len(data) // 4096) << 8) | 1)
                data += (struct.pack(">I", len(record)) + record).ljust(4096, b"\0")
            file = world / layer / f"r.{region}.0.mca"
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(data)
            originals[file] = data
    return originals


def coordinates(file):
    result = set()
    for line in file.read_text(encoding="utf-8").splitlines():
        rx, rz, *location = map(int, line.split(";"))
        before = len(result)
        if location:
            x, z = location
            if (rx, rz) != (x // 32, z // 32):
                raise ValueError(f"Wrong region in {file.name}: {line}")
            result.add((x, z))
        else:
            result.update((rx * 32 + x, rz * 32 + z) for x in range(32) for z in range(32))
        if len(result) - before != (1 if location else 1024):
            raise ValueError(f"Duplicate or overlapping selection in {file.name}: {line}")
    return result


def player_cases(world, originals):
    # Two players are on terrain, one on an entities-only slot and one
    # in an entities-only region. The last two have no selectable terrain.
    folder = world / "playerdata"
    folder.mkdir()
    for x, spawn in [(1, 0), (6, 9), (10, 5), (36, 37)]:
        player = nbt.File({
            "Dimension": nbt.String("minecraft:overworld"),
            "Pos": nbt.List[nbt.Double]([x * 16.0 + 0.5, 65.0, 0.0]),
            "SpawnDimension": nbt.String("minecraft:overworld"),
            "SpawnX": nbt.Int(spawn * 16), "SpawnY": nbt.Int(65), "SpawnZ": nbt.Int(0),
        })
        file = folder / f"00000000-0000-0000-0000-{x:012d}.dat"
        player.save(file, gzipped=True)
        originals[file] = file.read_bytes()
    return folder.as_posix() + os.pathsep + "minecraft:overworld"


def cases(player):
    def row(*xs):
        return {(x, 0) for x in xs}

    all_slots = {(x, z) for x in range(64) for z in range(32)}
    terrain = row(0, 1, 2, 3, 4, 5, 10, 11)
    entities = row(*(offset + i for offset in (0, 32) for i in (2, 4, 5, 6, 8, 10, 11)))
    poi = row(*(offset + i for offset in (0, 32) for i in (3, 4, 5, 7, 8, 10, 11)))
    gzip_slots = row(0, 5, 6, 7, 35, 37, 38, 39, 43)
    zlib_slots = row(1, 4, 34, 36)
    # At x = 36, the entity chunk has one pig, ZLIB and no terrain.
    center = row(36)
    live = row(*(offset + i for offset in (0, 32) for i in (2, 4, 5, 8, 10, 11)))
    pigs = live - row(10, 42)
    bare_pigs = row(5, 10, 37, 42)
    stone = terrain - row(0, 3, 4)
    desert = terrain - row(2)
    return {
        'Palette = "stone,stone"': set(),
        'Palette != "stone,minecraft:stone"': all_slots,
        'Palette = "stone,clay"': row(11),
        'Palette contains "stone,stone"': stone,
        'Palette contains "\'minecraft:stone\'"': stone,
        'Palette contains "\'stone\'"': row(3, 5),
        'Palette !contains "\'stone\'"': all_slots - row(3, 5),
        'Palette = "\'stone\'"': row(3),
        'Palette = "stone,\'stone\'"': row(5),
        'Palette !contains "stone,clay"': all_slots - row(11),
        'Biome contains desert AND Palette intersects "sand,clay"': row(0, 4, 11),
        'Biome contains desert': desert,
        'Biome contains 2': desert,
        'Biome contains "\'minecraft:desert\'"': desert,
        'Biome contains "\'desert\'"': row(2, 5),
        'Biome !contains "\'desert\'"': all_slots - row(2, 5),
        'Biome contains "desert,\'desert\'"': row(5),
        'Biome intersects "\'desert\',plains" AND Entities contains pig': row(2, 5),
        'Custom = "return region == null"': all_slots - terrain,
        'Custom != "return region != null"': all_slots - terrain,
        'Biome !contains desert AND Custom = "return true"': all_slots - desert,
        'Custom = "return region == null && entities != null && poi == null"': entities - terrain - poi,
        'Custom = "return region == null && entities == null && poi != null"': poi - terrain - entities,
        'Entities contains pig AND Custom = "return region == null && poi != null"': (pigs & poi) - terrain,
        'Custom = "return region == null && poi == null && entities == null"': all_slots - terrain - poi - entities,
        f'PlayerLocation contains "{player}"': row(1, 10),
        f'PlayerLocation !contains "{player}"': all_slots - row(1, 10),
        f'PlayerSpawn contains "{player}"': row(0, 5),
        f'PlayerSpawn !contains "{player}"': all_slots - row(0, 5),
        "Status = full": row(0, 1, 3, 4, 10),
        'Status = "minecraft:full"': row(0, 1, 3, 4, 10),
        "Status != full": all_slots - row(0, 1, 3, 4, 10),
        "Status = \"'full'\"": row(0, 1, 3, 10),
        "Status = \"'minecraft:full'\"": row(4),
        "Status != \"'mod:phase'\"": all_slots - row(5),
        "Compression = GZIP": gzip_slots,
        "Compression = ZLIB": zlib_slots,
        "Compression != GZIP": all_slots - gzip_slots,
        "Compression = ZLIB OR InhabitedTime >= 1000": zlib_slots | row(10, 11),
        "InhabitedTime < 1200 AND Compression = GZIP": gzip_slots,
        "InhabitedTime < 1200": all_slots,
        "#Entities > 0": live,
        "#Entities = 2 AND Entities contains pig": row(2, 5, 8, 34, 37, 40),
        "#Entities = 3 AND Entities contains pig": row(11, 43),
        "Entities contains cow": set(),
        'Entities intersects "cow,pig" AND Palette contains stone': pigs & stone,
        "Entities contains pig": pigs,
        'Entities contains "\'minecraft:pig\'"': pigs,
        'Entities contains "\'pig\'"': bare_pigs,
        'Entities !contains "\'pig\'"': all_slots - bare_pigs,
        'Entities contains "pig,\'pig\'"': row(5, 37),
        'Entities intersects "cat,\'pig\'" AND Palette contains stone': row(5, 10),
        "Compression = GZIP AND Entities contains pig": gzip_slots & pigs,
        "Entities contains pig AND Compression = ZLIB": pigs & zlib_slots,
        "#Entities > 0 OR Compression = GZIP": live | gzip_slots,
        "!(Compression = GZIP OR #Entities = 0)": live - gzip_slots,
        "#Entities > 0 AND Circle contains \"36;0;0\"": live & center,
        "Circle contains \"36;0;0\" OR Compression = GZIP": center | gzip_slots,
        "InhabitedTime > 0 AND Entities contains pig": row(2, 4, 5, 11),
    }


def searches(player, scope):
    expected = cases(player)
    for query, hits in expected.items():
        yield query, hits, []

    # Force short read-ahead windows on all three layers. Include a vacant
    # slot and some entity and POI records with no corresponding terrain.
    included = {(x, 0) for x in (1, 2, 4, 5, 6, 7, 8, 10, 11, 32, 35, 36, 37, 38, 39, 40, 43, 54)}
    scope.write_text("".join(f"{x // 32};0;{x};0\n" for x, _ in sorted(included)), encoding="utf-8")
    # Limit the direct getter to a few missing records. Java logs a script
    # exception on each and treats the equality test as false.
    getter = r'Custom = "return region.getInt(\"DataVersion\") == 3465"'
    yield getter, included - expected['Custom = "return region == null"'], ["--selection", scope]
    yield getter.replace("Custom =", "Custom !="), included & expected['Custom = "return region == null"'], ["--selection", scope]
    for query in (
        'Palette != "stone,minecraft:stone"',
        'Palette = "stone,clay"',
        'Palette = "stone,\'stone\'"',
        'Palette !contains "\'stone\'"',
        'Entities contains "\'pig\'"',
        'Entities contains "pig,\'pig\'"',
        'Biome contains 2',
        'Biome contains "\'desert\'"',
        'Biome !contains "\'desert\'"',
        'Biome contains "desert,\'desert\'"',
        'Custom = "return region == null"',
        'Entities contains pig AND Custom = "return region == null && poi != null"',
        "Compression = GZIP",
        "Compression = ZLIB",
        "Compression = ZLIB OR InhabitedTime >= 1000",
        "#Entities > 0",
        "#Entities = 3 AND Entities contains pig",
        "Entities contains cow",
        'Entities intersects "cow,pig" AND Palette contains stone',
        "Entities contains pig",
        "Compression = GZIP AND Entities contains pig",
        "!(Compression = GZIP OR #Entities = 0)",
        "InhabitedTime > 0 AND Entities contains pig",
    ):
        yield query, expected[query] & included, ["--selection", scope]


def check_unnamed(root, tools):
    # Java 2.9 drops a chunk if it reaches a missing id before finding
    # a match. Rust counts the record and skips it for name lookups.
    world = root / "unnamed"
    originals = create(world, mixed_names=True, unnamed=True)
    for i, names in enumerate(("cow,pig", "pig,cow")):
        query = f'#Entities = 3 AND Entities intersects "{names}"'
        for name, cmd in tools.items():
            output = root / f"{name}-unnamed-{i}.csv"
            run(*cmd, "-m", "select", "-w", world, "-q", query, "-o", output)
            expected = set() if name == "Java" and names == "cow,pig" else {(11, 0), (43, 0)}
            assert coordinates(output) == expected, (name, query)
            print("Unnamed", name, query, len(expected), "coordinates verified", flush=True)
    for path, data in originals.items():
        assert path.read_bytes() == data, path


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path, nargs="?")
    args = parser.parse_args()
    # Keep the reference deterministic. The 2.9 JAR predates the concurrent
    # merge fix in Querz/mcaselector#636. Exercise parallel Rust separately.
    tools = {
        "Rust": [args.exe.resolve(), "--process-threads", "1"],
        "Rust-12": [args.exe.resolve(), "--process-threads", "12"],
    }
    if args.jar:
        tools["Java"] = ["java", "-jar", args.jar.resolve(), "--process-threads", "1"]
    with TemporaryDirectory() as directory:
        root = Path(directory)
        check_unnamed(root, tools)
        world = root / "sparse"
        originals = create(world, mixed_names=True)
        player = player_cases(world, originals)
        for i, (query, expected, limit) in enumerate(searches(player, root / "scope.csv")):
            for name, cmd in tools.items():
                output = root / f"{name}{i}.csv"
                expr = query.replace(player, "@world") if name == "Rust-12" else query
                run(*cmd, "-m", "select", "-w", world, "-q", expr, *limit, "-o", output)
                assert output.is_file(), (name, query, "missing CSV")
                actual = coordinates(output)
                assert expected == actual, (name, query, len(actual), sorted(expected ^ actual)[:10])
            print("Scoped" if limit else "All", query, len(expected), "coordinates matched", flush=True)
        for path, data in originals.items():
            assert path.read_bytes() == data, path


if __name__ == "__main__":
    main()
