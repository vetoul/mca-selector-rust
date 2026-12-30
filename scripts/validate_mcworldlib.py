"""Check copies of MCWorldLib's sample save with an independent NBT reader.

Test input only, from MestreLion/mcworldlib (GPL v3). Pass its data/New World
folder. No game data is bundled. Only pinned region and entity files are read.
https://github.com/MestreLion/mcworldlib/tree/f9d8970049e4894487d5711a94c29e63eabefbbc/data/New%20World
"""

import argparse
from collections import Counter
from hashlib import sha1
import json
import os
from pathlib import Path
from statistics import median
from time import perf_counter_ns
import subprocess
from tempfile import TemporaryDirectory

import nbtlib as nbt
import numpy as np

from validate_anvil import parse, records
from validate_scripts import canonical, run

BLOBS = {
    "entities/r.-1.-1.mca": "3ec2a72df95e1a6833d472b9a0fbee0959ed3b71",
    "entities/r.-1.0.mca": "056765f91188cb37e87efb8f79d93cd386759759",
    "entities/r.-2.-1.mca": "768d82fa44c188ddeba53134534de948b561d45b",
    "entities/r.-2.0.mca": "f51aae37ff250b22f433eb162aeab965233e390e",
    "entities/r.0.-1.mca": "7e5ce526c56df967cb28ff94a8ba4ae4ab3f2ee7",
    "entities/r.0.0.mca": "0120c39dc29655d54eec24fc5f4ccd8ce9a305b9",
    "region/r.-1.-1.mca": "25012649785d75b9a9a38dba81bf666feb01a955",
    "region/r.-1.0.mca": "c6e03c2b59d63e38252f6242fef22bbad16de460",
    "region/r.-2.-1.mca": "87455a87b3400594020f764e6cdcd3a18069290a",
    "region/r.-2.0.mca": "23e4698f6e4e5cce29998bf7f3176e3492652aa9",
    "region/r.0.-1.mca": "0379c36bb0e7b8981766f5cb09e58e4e06a422f3",
    "region/r.0.0.mca": "db40ab947a924024dc2df43205f7c387514e7f57",
}


def sample(path, destination=None):
    for name, expected in BLOBS.items():
        raw = (path / name).read_bytes()
        assert sha1(f"blob {len(raw)}\0".encode() + raw).hexdigest() == expected, name
        if destination:
            out = destination / name
            out.parent.mkdir(parents=True, exist_ok=True)
            out.write_bytes(raw)


def slots(path, layer):
    result = {}
    for file in sorted((path / layer).glob("*.mca")):
        rx, rz = map(int, file.name.split(".")[1:3])
        for i, stamp, raw in records(file):
            coord = (rx * 32 + i % 32, rz * 32 + i // 32)
            assert coord not in result
            result[coord] = stamp, raw
    return result


def check_entity_deletion(exe, src, root):
    """The sample has separate live entities and no terrain proto-entities."""
    out = root / "without-mobs"
    run(exe, "-m", "change", "-w", src, "-o", out, "--fields", "DeleteEntities=1")
    assert slots(src, "region") == slots(out, "region")
    before, after = slots(src, "entities"), slots(out, "entities")
    assert len(before) == 201 and before.keys() == after.keys()
    count = 0
    for coord, (stamp, raw) in before.items():
        saved, edited = after[coord]
        expected, actual = parse(raw), parse(edited)
        assert stamp == saved and expected.root_name == actual.root_name, coord
        count += len(expected.pop("Entities"))
        entities = actual.pop("Entities")
        assert isinstance(entities, nbt.List) and not entities, coord
        assert canonical(expected) == canonical(actual), coord
    assert count == 395
    sample(src)
    print("Removed 395 entities, preserved all 201 records and 1,967 terrain chunks")


def compare_scalar_scripts(exe, src, root):
    """Check direct getters with a nested Level and sparse entity files."""
    for layer in ("region", "entities"):
        values = {
            (x, z): int(parse(raw)["DataVersion"]) - 2602 + x + z
            for (x, z), (_, raw) in slots(src, layer).items()
        }
        # The pinned records all have version 2730. Offset by 128 so negative
        # coordinates yield distinct positive values in the sum.
        expr = f'{layer}.getInt("DataVersion") - 2602 + x + z'
        guard = "if entities == null {{ return {}; }} " if layer == "entities" else ""
        script = root / f"{layer}.rhai"
        script.write_text(guard.format("false") + expr + " >= 114", encoding="utf-8")
        expected = sorted(f"{x // 32};{z // 32};{x};{z}" for (x, z), n in values.items() if n >= 114)
        csv = root / f"scalar-{layer}.csv"
        run(exe, "-m", "select", "-w", src, "--script", script, "-o", csv)
        assert expected and sorted(csv.read_text(encoding="utf-8").splitlines()) == expected
        overlay = guard.format(0) + expr
        total = subprocess.check_output([exe, "-m", "sum", "-w", src, "--overlay-type", "Script",
                                         "--overlay-data", overlay], timeout=90)
        assert int(total) == sum(values.values())
        print(layer, "verified", len(expected), "script matches and sum", int(total))


def path_totals(src):
    # Compute expected values from the original records, including sparse
    # layers, out-of-range indices and sections with no stored block states.
    expected = Counter()
    for _, raw in slots(src, "region").values():
        level = parse(raw)["Level"]
        sections = level.get("Sections", [])
        expected["region/Level/InhabitedTime"] += int(level.get("InhabitedTime", 0))
        expected["region/Level/Sections.size"] += len(sections)
        if len(sections) > 1:
            expected["region/Level/Sections/[1]/Palette.size"] += len(sections[1].get("Palette", []))
        if len(sections) > 8:
            expected["region/Level/Sections/[8]/BlockStates.size"] += len(sections[8].get("BlockStates", []))
        if len(level.get("Biomes", [])) > 5:
            expected["region/Level/Biomes/[5]"] += int(level["Biomes"][5])
    # A bare number is a compound key, even when the parent is a list.
    expected["region/Level/Sections/1/Palette.size"] = 0
    expected["region/Level/Sections/[2048]/Y"] = 0
    for _, raw in slots(src, "entities").values():
        expected["entities/Entities.size"] += len(parse(raw)["Entities"])
    assert len(expected) == 8 and expected["entities/Entities.size"] == 395
    assert expected["region/Level/Sections/[1]/Palette.size"] > 0
    return expected


def compare_paths(exe, src):
    totals = path_totals(src)
    for path, total in totals.items():
        result = subprocess.check_output([exe, "-m", "sum", "-w", src, "--overlay-type", "Path",
                                          "--overlay-data", path], timeout=90)
        assert int(result) == total, (path, total, result)
    print(f"Verified {len(totals)} path totals across terrain and entity records")


def sample_filters(src):
    """Calculate matching coordinates from the pinned NBT, independently of either CLI."""
    side = {pos: parse(raw)["Entities"] for pos, (_, raw) in slots(src, "entities").items()}
    ore, pigs, blocks, ocean, deep = set(), set(), set(), set(), set()
    live, multiple, sheep, early = set(), set(), set(), set()
    cutoff = 1633981248
    for pos, (stamp, raw) in slots(src, "region").items():
        tag = parse(raw)
        level = tag["Level"]
        entities = side.get(pos, []) if int(tag["DataVersion"]) >= 2681 else level.get("Entities", [])
        if entities:
            live.add(pos)
            # The timestamp belongs to terrain. At this cutoff the entity
            # headers alone would select just 11 of the 201 live chunks.
            if int.from_bytes(stamp, "big", signed=True) <= cutoff:
                early.add(pos)
            if len(entities) > 1:
                multiple.add(pos)
            if any(e.get("id") == "minecraft:sheep" for e in entities):
                sheep.add(pos)
        palette = {str(block["Name"]) for section in level.get("Sections", [])
                   for block in section.get("Palette", [])}
        biomes = set(map(int, level.get("Biomes", [])))
        if "minecraft:diamond_ore" in palette and entities:
            ore.add(pos)
        if 1 in biomes or any(e.get("id") == "minecraft:pig" for e in entities):
            pigs.add(pos)
        if "minecraft:stone" in palette and level.get("TileEntities"):
            blocks.add(pos)
        if 24 in biomes:
            ocean.add(pos)
            if isinstance(tag.get("entities"), nbt.List) and not tag["entities"]:
                deep.add(pos)
    assert (len(ore), len(pigs), len(blocks)) == (100, 265, 81)
    # The four deep-ocean chunks have no root proto-entity list.
    assert ocean == {(0, -16), (1, -16), (2, -16), (2, -15)}
    assert not deep
    assert live == side.keys() and len(live) == 201
    entity_cases = [
        ("#Entities > 0", live),
        (f"Timestamp <= {cutoff} AND #Entities > 0", early),
        (f"Timestamp <= {cutoff} AND #Entities > 1", early & multiple),
        (f"Entities contains sheep AND Timestamp <= {cutoff}", early & sheep),
        (f"#Entities > 1 AND (Timestamp <= {cutoff} OR Entities contains sheep)", multiple & (early | sheep)),
    ]
    assert [len(matches) for _, matches in entity_cases] == [201, 126, 58, 24, 60]
    return entity_cases, [
        ('Palette contains "diamond_ore" AND #Entities > 0', ore),
        ("Biome contains plains OR Entities contains pig", pigs),
        ("Palette contains stone AND #TileEntities > 0", blocks),
        ('Biome contains "deep_ocean" AND #ProtoEntities = 0', deep),
        ('Biome contains "deep_ocean"', ocean),
    ]


def compare_filters(command, src, root, label, cases):
    for i, (query, positions) in enumerate(cases):
        expected = sorted(f"{x // 32};{z // 32};{x};{z}" for x, z in positions)
        csv = root / f"{label}-{i}.csv"
        run(*command, "-m", "select", "-w", src, "-q", query, "-o", csv, "--process-threads", "1")
        assert sorted(csv.read_text(encoding="utf-8").splitlines()) == expected, query
        print(label, query, "verified", len(positions), "chunks")


def compare_entities(src, out, dx, dz):
    before, after = slots(src, "entities"), slots(out, "entities")
    assert len(before) == len(after) == 201
    originals, copies = set(), set()
    count = 0
    for (x, z), (stamp, raw) in before.items():
        target = x + dx, z + dz
        saved, moved = after[target]
        assert saved == stamp
        a, b = parse(raw), parse(moved)
        assert tuple(a["Position"]) == (x, z) and a.root_name == b.root_name
        a["Position"] = nbt.IntArray(target)
        for old, new in zip(a["Entities"], b["Entities"], strict=True):
            originals.add(tuple(old["UUID"]))
            copies.add(tuple(new["UUID"]))
            assert type(new["UUID"]) == nbt.IntArray and len(new["UUID"]) == 4
            old["UUID"] = new["UUID"]
            for axis, index, delta in [("X", 0, dx * 16), ("Z", 2, dz * 16)]:
                old["Pos"][index] = nbt.Double(old["Pos"][index] + delta)
                for prefix in ("TravelPos", "TreasurePos", "HomePos"):
                    key = prefix + axis
                    if key in old:
                        old[key] = nbt.Int(old[key] + delta)
            count += 1
        assert canonical(a) == canonical(b), (x, z, "entity tags")
    assert count == len(originals) == len(copies) == 395
    assert copies.isdisjoint(originals)
    return copies


def compare_terrain(src, out, dx, dz):
    before, after = slots(src, "region"), slots(out, "region")
    assert len(before) == len(after) == 1967
    for (x, z), (stamp, raw) in before.items():
        saved, moved = after[x + dx, z + dz]
        assert saved == stamp
        if not (dx or dz):
            assert raw == moved
            continue
        a, b = parse(raw), parse(moved)
        assert a.root_name == b.root_name
        old, new = a["Level"], b["Level"]
        assert (old["xPos"], old["zPos"]) == (x, z)
        assert (new["xPos"], new["zPos"]) == (x + dx, z + dz)
        for key in ("Sections", "Biomes", "Heightmaps", "InhabitedTime", "LastUpdate", "Status"):
            assert canonical(old.get(key)) == canonical(new.get(key)), (x, z, key)


def indices(section):
    # The fixture has padded, pre-1.18 block states. Derive width from how
    # many indices fit per word, independently of the palette length.
    words = np.asarray(section["BlockStates"], dtype=np.uint64)
    per = (4096 + len(words) - 1) // len(words)
    bits = 64 // per
    assert 4 <= bits <= 10 and len(words) == (4096 + per - 1) // per
    shifts = np.arange(per, dtype=np.uint64) * bits
    ids = ((words[:, None] >> shifts) & (2**bits - 1)).flatten()[:4096]
    assert len(ids) == 4096 and int(ids.max()) < len(section["Palette"])
    return ids


def decode(section):
    palette = np.array([json.dumps(block.unpack(), sort_keys=True) for block in section["Palette"]], object)
    return palette[indices(section)]


def compare_replacements(exe, src, root, diamond_benchmark=None):
    before = slots(src, "region")
    selected = set()
    totals = {"stone": 0, "diamond_ore": 0}
    diamond_rows = set()
    wider = 0
    for point, (_, raw) in before.items():
        for section in parse(raw)["Level"].get("Sections", []):
            if "Palette" not in section:
                continue
            palette = section["Palette"]
            counts = np.bincount(indices(section).astype(np.intp), minlength=len(palette))
            for block, count in zip(palette, counts, strict=True):
                name = str(block["Name"]).removeprefix("minecraft:")
                if name in totals:
                    totals[name] += int(count)
                if name == "diamond_ore":
                    x, z = point
                    diamond_rows.add(f"{x // 32};{z // 32};{x};{z}")
            minimum = max(4, (len(palette) - 1).bit_length())
            if len(section["BlockStates"]) > 4095 // (64 // minimum) + 1:
                wider += 1
                selected.add(point)
    assert len(diamond_rows) == 964
    csv = root / "diamond.csv"
    run(exe, "-m", "select", "-w", src, "-q", 'Palette contains "diamond_ore"', "-o", csv)
    outputs = [csv]
    if diamond_benchmark:
        outputs.extend(diamond_benchmark / f"{tool}-{i}.csv" for i in range(7)
                       for tool in ("Rust", "Baseline", "Java"))
    for output in outputs:
        rows = output.read_text(encoding="utf-8").splitlines()
        assert len(rows) == len(diamond_rows) and set(rows) == diamond_rows, output
    print(f"Verified {len(outputs)} diamond ore selections of 964 chunks")
    assert totals == {"stone": 17_622_689, "diamond_ore": 3669}
    for name, total in totals.items():
        output = subprocess.check_output([exe, "-m", "sum", "-w", src, "--overlay-type", "#Blocks",
                                          "--overlay-data", name])
        assert int(output) == total, (name, total, output)
        print(f"Verified {total:,} {name} blocks across all {len(before):,} chunks")
    assert wider == len(selected) == 41
    scope = root / "wide.csv"
    scope.write_text("".join(f"{x // 32};{z // 32};{x};{z}\n" for x, z in sorted(selected)),
                     encoding="utf-8")
    out = root / "gold"
    run(exe, "-m", "change", "-w", src, "-s", scope, "--fields", "ReplaceBlocks=stone=gold_block", "-o", out)
    after = slots(out, "region")
    assert before.keys() == after.keys()
    changed = checked = 0
    stone = json.dumps({"Name": "minecraft:stone"})
    gold = json.dumps({"Name": "minecraft:gold_block"})
    for point, (time, raw) in before.items():
        stamp, data = after[point]
        assert stamp == time
        if point not in selected:
            assert raw == data
            continue
        old, new = parse(raw)["Level"], parse(data)["Level"]
        for a, b in zip(old["Sections"], new["Sections"], strict=True):
            assert a["Y"] == b["Y"]
            if "Palette" not in a:
                assert "Palette" not in b
                continue
            states = decode(a)
            checked += len(states)
            match = states == stone
            changed += int(match.sum())
            assert np.array_equal(np.where(match, gold, states), decode(b)), (point, a["Y"])
    count = subprocess.check_output([exe, "-m", "sum", "-w", src, "-s", scope,
                                     "--overlay-type", "#Blocks", "--overlay-data", "stone"])
    assert checked == 2_686_976 and int(count) == changed == 450_057
    print(f"Verified {checked:,} blocks in {len(selected)} chunks including {wider} wider sections, "
          f"{changed:,} replacements and matching overlay sum")


def compare_maps(exe, jar, javafx, src, root):
    from PIL import Image

    scope = root / "map.csv"
    scope.write_text("".join(f"{x};{z}\n" for x in (-2, -1, 0) for z in (-1, 0)), encoding="utf-8")
    java = ["java", "--module-path", javafx, "--add-modules", "javafx.controls,javafx.swing", "-jar", jar]

    def blocks(name, limit):
        return ["--overlay-type", "#Blocks", "--overlay-data", name,
                "--overlay-min-value", "0", "--overlay-max-value", str(limit)]


    for mode, flags in [
        ("surface", []),
        ("entities", ["--overlay-type", "#Entities", "--overlay-min-value", "0", "--overlay-max-value", "8"]),
        ("layer", ["--render-layer-only", "--render-height", "61"]),
        ("caves", ["--render-caves", "--render-height", "96"]),
        ("below", ["--render-height", "62"]),
        ("opaque", ["--render-water-shade", "false"]),
        ("unshaded", ["--render-shade", "false"]),
        ("no-altitude", ["--render-height-shade", "false"]),
        ("stone", blocks("stone", 20000)),
        ("diamond", blocks("diamond_ore", 18)),
    ]:
        pixels = []
        for name, command in [("rust", [exe]), ("java", java)]:
            profile = root / f"{name}-{mode}"
            profile.mkdir()
            output = profile / "map.png"
            env = dict(os.environ, APPDATA=str(profile), LOCALAPPDATA=str(profile),
                       XDG_CACHE_HOME=str(profile), XDG_CONFIG_HOME=str(profile))
            if name == "java":
                command = ["java", f"-Duser.home={profile}", *java[1:]]
                if "#Blocks" in flags:
                    # 2.9 needs cached terrain to open the long arrays as
                    # typed NBT for counting. A cold export uses raw bytes.
                    subprocess.run([*command, "-m", "cache", "-w", src, "-o", profile / "cache-out",
                                    "--zoom-level", "1", "--process-threads", "1"], env=env,
                                   check=True, capture_output=True, timeout=90)
                    assert len(list(profile.rglob("1/r.*.png"))) == 6
            result = subprocess.run([*command, "-m", "image", "-w", src, "-s", scope, "-o", output,
                                     "--process-threads", "1", *flags], env=env, capture_output=True, timeout=90)
            if result.returncode:
                # Progress bars can fill the tail of stderr after a renderer error.
                stderr = result.stderr
                if len(stderr) > 5000:
                    stderr = stderr[:2500] + b"\n...\n" + stderr[-2500:]
                raise RuntimeError(f"{name} {mode} render exited with code {result.returncode}, "
                                   f"stdout={result.stdout[-2500:]!r}, stderr={stderr!r}")
            with Image.open(output) as image:
                assert image.size == (1536, 1024), (name, mode, image.size)
                pixels.append(np.array(image.convert("RGBA")))
        diff = np.count_nonzero(np.any(pixels[0] != pixels[1], axis=2))
        assert not diff and pixels[0][:, :, 3].any(), (mode, diff)
        print(f"{mode} matched all 1,572,864 pixels")


def benchmark_imports(baseline, candidate, source, destination, root):
    """Compare identical copies including entity IDs and untouched terrain."""
    binaries = [baseline.resolve(), candidate.resolve()]
    elapsed = [[], []]
    ids = set()
    for i in range(13):
        for k in (i % 2, 1 - i % 2):
            with TemporaryDirectory(dir=root) as tmp:
                out = Path(tmp) / "out"
                command = [binaries[k], "-m", "import", "-w", destination, "--source-world", source,
                           "--process-threads", "1", "--write-threads", "1", "-o", out]
                start = perf_counter_ns()
                subprocess.run(command, check=True, stdout=subprocess.PIPE, timeout=120)
                ms = (perf_counter_ns() - start) / 1e6
                if i:
                    elapsed[k].append(ms)
                compare_terrain(source, out, 0, 0)
                current = compare_entities(source, out, 0, 0)
                assert current.isdisjoint(ids)
                ids.update(current)
                sample(source)
                assert not any((destination / "region").iterdir())
                print(i, binaries[k].name, f"{ms:.2f} ms verified", flush=True)
    for name, times in zip(("baseline", "candidate"), elapsed, strict=True):
        print(name, f"median {median(times):.2f} ms")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("sample", type=Path)
    parser.add_argument("--jar", type=Path)
    parser.add_argument("--import-baseline", type=Path, help="compare zero-offset imports with another Rust CLI")
    parser.add_argument("--diamond-benchmark", type=Path, help="benchmark.ps1 directory for the six timed triples")
    parser.add_argument("--javafx", help="JavaFX module path for the optional PNG comparisons")
    args = parser.parse_args()
    if args.javafx and not args.jar:
        parser.error("--javafx requires --jar")
    with TemporaryDirectory(prefix="mca-entities-") as tmp:
        root = Path(tmp)
        src, dst = root / "source", root / "destination"
        sample(args.sample, src)
        (dst / "region").mkdir(parents=True)
        if args.import_baseline:
            benchmark_imports(args.import_baseline, args.exe, src, dst, root)
        live, mixed = sample_filters(src)
        compare_filters([args.exe.resolve()], src, root, "rust", live + mixed)
        if args.jar:
            compare_filters(["java", "-jar", args.jar.resolve()], src, root, "java", live)
        compare_scalar_scripts(args.exe.resolve(), src, root)
        compare_paths(args.exe.resolve(), src)
        check_entity_deletion(args.exe.resolve(), src, root)
        repaired = root / "heights"
        run(args.exe.resolve(), "-m", "change", "-w", src, "-o", repaired, "--fields", "FixHeightmaps=1")
        for layer, count in [("region", 1967), ("entities", 201)]:
            before = slots(src, layer)
            assert len(before) == count and slots(repaired, layer) == before, layer
        print("Height repair preserved 1,967 terrain and 201 entity records")
        compare_replacements(args.exe.resolve(), src, root, args.diamond_benchmark)
        if args.javafx:
            compare_maps(args.exe.resolve(), args.jar.resolve(), args.javafx, src, root)
        sample(src)
        ids = set()
        for dx, dz in [(0, 0), (35, -33)]:
            out = root / f"copy-{dx}"
            run(args.exe.resolve(), "-m", "import", "-w", dst, "--source-world", src,
                "--x-offset", str(dx), "--z-offset", str(dz), "-o", out)
            current = compare_entities(src, out, dx, dz)
            assert current.isdisjoint(ids)
            ids.update(current)
            compare_terrain(src, out, dx, dz)
            sample(src)
            assert not any((dst / "region").iterdir())
            print(f"Offset {dx}, {dz} verified 395 entities, 201 entity records and 1967 terrain chunks")
    sample(args.sample)


if __name__ == "__main__":
    main()
