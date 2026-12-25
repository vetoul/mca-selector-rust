"""Check the Java 2.9 filter fields on a fully populated, synthetic Anvil region.

Uses nbtlib 2.0.4 to build independent terrain, entity and player records.
No user world or ambient player data is read. The reference JAR is optional.
"""
import argparse
import gzip
import hashlib
import io
import os
from pathlib import Path
import random
import struct
import subprocess
import tempfile
import zlib

import nbtlib as nbt


def entities(name, count):
    return nbt.List[nbt.Compound]([nbt.Compound({"id": nbt.String("minecraft:" + name)})
                                   for _ in range(count)])


def chunk(x, z, sidecar):
    version = nbt.Int(3465 if x < 16 else 3463)
    if sidecar:
        return nbt.File({
            "DataVersion": version,
            "Position": nbt.IntArray([x, z]),
            "Entities": entities("pig" if z < 16 else "cow", x % 3),
        })
    block = "minecraft:sand" if x % 4 == 0 else "minecraft:stone"
    biome = "minecraft:desert" if z % 5 == 0 else "minecraft:plains"
    section = nbt.Compound({
        "Y": nbt.Byte(3),
        "block_states": nbt.Compound({"palette": nbt.List[nbt.Compound]([
            nbt.Compound({"Name": nbt.String(block)})])}),
        "biomes": nbt.Compound({"palette": nbt.List[nbt.String]([nbt.String(biome)])}),
    })
    refs = nbt.Compound()
    if x == z:
        refs["minecraft:mineshaft"] = nbt.LongArray([(z << 32) | x])
    return nbt.File({
        "DataVersion": version,
        "xPos": nbt.Int(x), "zPos": nbt.Int(z), "yPos": nbt.Int(-4 if x < 8 else 0),
        "InhabitedTime": nbt.Long(x * 100 + z),
        "LastUpdate": nbt.Long(5000 + z * 32 + x),
        "Status": nbt.String("empty" if x == 2 else "full"),
        "isLightOn": nbt.Byte(z % 2),
        "sections": nbt.List[nbt.Compound]([section]),
        "block_entities": entities("chest", x % 2),
        "entities": entities("sheep", z % 3),
        "structures": nbt.Compound({"References": refs, "starts": nbt.Compound()}),
    })


SIGNED_TIMES = (-2147483648, -2147483647, -1, 0, 1, 2147483647)


def make_world(path, record_for=chunk):
    for layer in ("region", "entities"):
        data = bytearray(8192)
        for i in range(1024):
            stream = io.BytesIO()
            record_for(i % 32, i // 32, layer == "entities").write(stream)
            raw = stream.getvalue()
            record = b"\1" + gzip.compress(raw, mtime=0) if i % 7 == 0 else b"\2" + zlib.compress(raw)
            assert len(record) <= 4092
            struct.pack_into(">I", data, i * 4, ((2 + i) << 8) | 1)
            stamp = SIGNED_TIMES[i] if i < len(SIGNED_TIMES) else 1700000000 + i
            struct.pack_into(">i", data, 4096 + i * 4, stamp)
            data += (struct.pack(">I", len(record)) + record).ljust(4096, b"\0")
        (path / layer).mkdir(parents=True)
        (path / layer / "r.0.0.mca").write_bytes(data)
    players = path / "playerdata"
    players.mkdir()
    player = nbt.File({
        "Dimension": nbt.String("minecraft:overworld"),
        "SpawnDimension": nbt.String("minecraft:overworld"),
        "Pos": nbt.List[nbt.Double]([nbt.Double(v) for v in (31.9, 63.0, 65.4)]),
        "SpawnX": nbt.Int(65), "SpawnZ": nbt.Int(131),
    })
    player.save(players / "00000001-0000-0000-0000-000000000000.dat", gzipped=True)
    csv = path / "test selection.csv"
    csv.write_text("0;0;0;0\n0;0;31;31\n", encoding="utf-8")
    return players.as_posix() + os.pathsep + "minecraft:overworld", csv.as_posix()


def cases(player, csv):
    return [
        ("DataVersion > 3463", lambda x, z: x < 16),
        ("InhabitedTime < 1200", lambda x, z: x < 12),
        ("xPos < 8", lambda x, z: x < 8),
        ("xPos >= 8", lambda x, z: x >= 8),
        ("yPos = -4", lambda x, z: x < 8),
        ("zPos != 3", lambda x, z: z != 3),
        ("Timestamp >= 1700001000", lambda x, z: z * 32 + x >= 1000 or (x, z) == (5, 0)),
        ("Timestamp < 0", lambda x, z: z == 0 and x < 3),
        ("Timestamp = -2147483648", lambda x, z: (x, z) == (0, 0)),
        ("Timestamp = -1", lambda x, z: (x, z) == (2, 0)),
        ("Timestamp = 0", lambda x, z: (x, z) == (3, 0)),
        ("Timestamp > 0", lambda x, z: z * 32 + x >= 4),
        ("Timestamp > 2147483646", lambda x, z: (x, z) == (5, 0)),
        ("Compression = GZIP", lambda x, z: (z * 32 + x) % 7 == 0),
        ("LastUpdate <= 5100", lambda x, z: z * 32 + x <= 100),
        ("Palette contains sand", lambda x, z: x % 4 == 0),
        ("Biome contains desert", lambda x, z: z % 5 == 0),
        ("Status = full", lambda x, z: x != 2),
        (f'PlayerLocation contains "{player}"', lambda x, z: (x, z) == (1, 4)),
        (f'PlayerSpawn contains "{player}"', lambda x, z: (x, z) == (4, 8)),
        (f'Selection = "{csv}"', lambda x, z: (x, z) in ((0, 0), (31, 31))),
        (f'Selection != "{csv}"', lambda x, z: (x, z) not in ((0, 0), (31, 31))),
        ("LightPopulated = 1", lambda x, z: z % 2 == 1),
        ("Entities contains pig", lambda x, z: z < 16 and x % 3 != 0),
        ("Structures contains mineshaft", lambda x, z: x == z),
        ("#Entities > 1", lambda x, z: x % 3 == 2),
        ("#ProtoEntities = 1", lambda x, z: z % 3 == 1),
        ("#TileEntities = 1", lambda x, z: x % 2 == 1),
        ('Circle contains "8;9;7"', lambda x, z: (x - 8)**2 + (z - 9)**2 <= 7.3**2),
        ("Border > 0", lambda x, z: x in (0, 2, 31) or z in (0, 31)),
        (r'Custom = "return region.getInt(\"xPos\") == 17"', lambda x, z: x == 17),
        ("!(xPos = 3 OR zPos = 4) AND (Biome contains desert OR #Entities > 1)",
         lambda x, z: x != 3 and z != 4 and (z % 5 == 0 or x % 3 == 2)),
    ]


def mixed_metadata(x, z, sidecar):
    if sidecar or x >= 12:
        return chunk(x, z, sidecar)
    coords = nbt.Compound({"xPos": nbt.Int(x), "zPos": nbt.Int(z), "yPos": nbt.Int(0)})
    modern = nbt.Int(2844)
    if x == 0:
        return nbt.File({"DataVersion": modern, **coords})
    if x == 1:
        return nbt.File({"DataVersion": modern})
    if x == 2:
        return nbt.File({"DataVersion": nbt.Int(2843), "Level": coords})
    if x == 3:
        return nbt.File({"Level": coords})
    if x == 4:
        coords["DataVersion"] = nbt.Int(100)
        return nbt.File({"Level": coords})
    if x == 5:
        return nbt.File({"DataVersion": modern, **coords, "xPos": nbt.Short(x), "yPos": nbt.Byte(0)})
    if x == 6:
        return nbt.File({"DataVersion": modern, **coords, "xPos": nbt.Int(0), "zPos": nbt.Int(0)})
    if x == 7:
        return nbt.File({"DataVersion": modern, **coords, "xPos": nbt.String("7")})
    if x == 8:
        return nbt.File({"DataVersion": modern, **coords, "Level": nbt.Compound({"xPos": nbt.Int(31)})})
    if x == 9:
        return nbt.File({"DataVersion": modern, "Level": coords})
    if x == 10:
        return nbt.File({"DataVersion": nbt.Short(2844), **coords})
    return nbt.File({"DataVersion": nbt.Int(0), "Level": coords})


def metadata_cases():
    return [
        ("xPos < 12", lambda x, z: x in (0, 2, 3, 4, 6, 8, 10)),
        ("xPos = 0", lambda x, z: x in (0, 6)),
        ("xPos != 12", lambda x, z: x not in (1, 5, 7, 9, 11, 12)),
        ("zPos < 8", lambda x, z: x == 6 or (z < 8 and x not in (1, 9, 11))),
        ("yPos = 0", lambda x, z: x in (0, 6, 7, 8, 10) or x >= 12),
        ("yPos != -4", lambda x, z: x in (0, 6, 7, 8, 10) or x >= 12),
        ("DataVersion = 0", lambda x, z: x == 11),
        ("DataVersion = 100", lambda x, z: x == 4),
        ("DataVersion != 2844", lambda x, z: x in (2, 4, 11) or x >= 12),
    ]


def invalid_exclusions():
    return [
        "Status != )", "Status != AND", "Status != =", "Status != ful",
        "Status != minecraft:ful", 'Status != "full,empty"', "Palette !contains (",
        'Palette !contains "stone)"', "Palette !contains minecraft:stoen",
        "Biome !contains plians", "Entities !contains piig", "Structures !contains vilage",
        "LightPopulated != 2", "DataVersion != -1", "DataVersion != 2147483648",
        "xPos != 2147483648", "yPos != -2147483649", "zPos != -2147483649",
        "#Entities != -1", "#ProtoEntities != -1", "#TileEntities != -1", "Border != 10",
        "Compression != 7", "Compression != ZLIB_EXT_EXT", 'InhabitedTime != "2 minutess"',
    ]


def assert_rejected(result, expr):
    assert result.returncode and any(message in result.stderr for message in (
        b"Unknown filter", b"Enter a value", b"Compare one status",
        b"Expected a filter value", b"unknown codec", b"invalid time unit",
    )), (expr, result)


def check_exclusions(tools, world, path):
    invalid = invalid_exclusions()
    for index, expr in enumerate(invalid):
        for label, cmd in tools.items():
            output = path / f"invalid-{label}-{index}.csv"
            result = subprocess.run([*cmd, "-m", "select", "-w", world, "--process-threads", "1",
                                     "-q", expr, "-o", output], capture_output=True, timeout=45)
            assert not output.exists(), (label, expr, "published an invalid selection")
            if label == "Java":
                # The 2.9 CLI can report a parser error with exit code zero.
                assert b"failed to parse query" in result.stdout, (label, expr, result)
            else:
                assert_rejected(result, expr)
    print(f"{len(invalid)} invalid exclusions rejected by {', '.join(tools)}")


def fingerprint(world):
    return {file: hashlib.sha256(file.read_bytes()).digest()
            for file in world.rglob("*") if file.is_file()}


def mixed_activity_cases(filters, slots):
    """Combine independent sets of expected coordinates, including negative predicates."""
    rng = random.Random(279)
    fields = [(expr, {p for p in slots if check(*p)}) for expr, check in filters
              if "Custom" not in expr and "InhabitedTime" not in expr]
    activity = [(f"InhabitedTime < {n}", {(x, z) for x, z in slots if x * 100 + z < n})
                for n in (1, 207, 1200, 1690, 2830, 3130)]

    def combine(left, right, op):
        expected = left[1] & right[1] if op == "AND" else left[1] | right[1]
        return f"({left[0]} {op} {right[0]})", expected

    def negate(case):
        return f"!({case[0]})", slots - case[1]

    # Start with an empty cache and exercise the block palette scan.
    sand = next(field for field in fields if field[0] == "Palette contains sand")
    yield combine(activity[1], sand, "AND")
    for field in fields:
        threshold = rng.choice(activity)
        for op in ("AND", "OR"):
            yield combine(threshold, field, op)
            yield negate(combine(field, threshold, op))
        for _ in range(8):
            terms = [field, rng.choice(activity), rng.choice(activity), rng.choice(fields)]
            order = rng.sample(terms, len(terms))
            case = order.pop()
            while order:
                case = combine(case, order.pop(), rng.choice(("AND", "OR")))
                if rng.random() < 0.5:
                    case = negate(case)
            yield case


def check_mixed_activity(exe, world, filters, root):
    slots = {(x, z) for x in range(32) for z in range(32)}
    env = dict(os.environ, LOCALAPPDATA=str(root), APPDATA=str(root))
    output = root / "mixed.csv"
    log = root / "MCA Selector" / "cli.log"
    skipped = 0
    total = 0
    for expr, expected in mixed_activity_cases(filters, slots):
        result = subprocess.run([exe, "-m", "select", "-w", world, "-d", "--process-threads", "1",
                                 "--write-threads", "1", "-q", expr, "-o", output],
                                env=env, capture_output=True, timeout=45)
        assert result.returncode == 0, (expr, result.stderr[-240:])
        rows = output.read_text(encoding="utf-8-sig").splitlines()
        output.unlink()
        # The fixture fills one region, so its complete selection has a short form.
        if rows == ["0;0"]:
            assert expected == slots, expr
        else:
            assert sorted(rows) == sorted(f"0;0;{x};{z}" for x, z in expected), expr
        stats = next(line for line in reversed(log.read_text(encoding="utf8").splitlines())
                     if "verified_coordinate_regions=" in line)
        skipped += stats.endswith("verified_coordinate_regions=1")
        total += 1
    assert skipped, "No cached searches detected. Use a temporary folder on NTFS."
    print(f"Matched {total} mixed filters. {skipped} avoided at least one chunk read.")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path, nargs="?")
    parser.add_argument("--javafx", help="JavaFX module path for the reference JAR")
    parser.add_argument("--mixed", action="store_true",
                        help="Also check mixed activity filters across Rust launches on NTFS")
    args = parser.parse_args()
    tools = {"Rust": [args.exe.resolve()]}
    if args.jar:
        modules = ["--module-path", args.javafx, "--add-modules", "javafx.controls,javafx.swing"] if args.javafx else []
        tools["Java"] = ["java", *modules, "-jar", args.jar.resolve()]
    with tempfile.TemporaryDirectory() as tmp:
        path = Path(tmp)
        world = path / "Generated World"
        filters = cases(*make_world(world))
        checks = [(world, *case) for case in filters]
        mixed = path / "Mixed metadata"
        make_world(mixed, mixed_metadata)
        checks.extend((mixed, *case) for case in metadata_cases())
        before = {folder: fingerprint(folder) for folder in (world, mixed)}
        if args.mixed:
            with tempfile.TemporaryDirectory(dir=path) as cache:
                check_mixed_activity(tools["Rust"][0], world, filters, Path(cache))
        check_exclusions(tools, world, path)
        failures = []
        exceptions = 0
        for index, (world, expr, wanted) in enumerate(checks):
            expected = sorted(f"0;0;{x};{z}" for x in range(32) for z in range(32) if wanted(x, z))
            for label, cmd in tools.items():
                output = path / f"{label}{index}.csv"
                result = subprocess.run([*cmd, "-m", "select", "-w", world, "--process-threads", "1",
                                         "-q", expr, "-o", output], capture_output=True, timeout=45)
                if result.returncode or not output.exists():
                    failures.append((label, expr, result.stdout[-240:], result.stderr[-240:]))
                    continue
                found = sorted(output.read_text(encoding="utf-8").splitlines())
                # Java 2.9 stops testing region columns at the first miss.
                # The current upstream source checks all 32 columns.
                if label == "Java" and expr == "xPos >= 8" and not found:
                    print("Recorded Java 2.9 region skip for xPos >= 8 (0 of 768 rows)")
                    exceptions += 1
                    continue
                if expected != found:
                    failures.append((label, expr, len(expected), len(found),
                                     sorted(set(expected) ^ set(found))[:4]))
            print(index + 1, expr.split()[0], len(expected), "expected", flush=True)
        assert all(fingerprint(folder) == hashes for folder, hashes in before.items()), 'input changed'
        assert not failures, failures
        print(f"Rust matched all {len(checks)} CSVs")
        if args.jar:
            print(f"Java matched {len(checks) - exceptions} of {len(checks)} CSVs")


if __name__ == "__main__":
    main()
