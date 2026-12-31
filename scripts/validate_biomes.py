"""Check biome IDs against misode/mcmeta and optional minecraft-data registries.

Supply a directory with the three named JSON files from worldgen/biome/data.json
at the corresponding *-registries tags. No external world is read or edited.
"""
import argparse
import hashlib
import io
import itertools
import json
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile

import nbtlib as nbt

from validate_anvil import REGION, parse, records
from validate_legacy_states import checked
from validate_scripts import canonical, rows, run
from validate_versions import fixture

VERSIONS = (
    (2860, "1.18", "ece89f8466db4d7f44c586b1c927d828d96d257d"),
    (3337, "1.19.4", "ca32f90fd328c25a071592efa1f1d29985d838cd"),
    (4189, "1.21.4", "a46ca28d90d4accfe8acf1a77012fc25db2e1ef2"),
)


# PrismarineJS/minecraft-data at 0472b895985a7be903a86dfd8ce814c1edb8d8d2.
# Registry directory, DataVersion, numeric array length and Git blob ID.
NUMERIC = (
    ("1.12", 1343, 256, "4b57bee07b6745648d05277fa8114207baf67e22"),
    ("1.13.2", 1631, 256, "2dd6891c6869d70bb92232d6a7ee5649b8ffb7ea"),
    ("1.14", 1952, 256, "a8e94b87888512ed8bd4f56955e9d03a59c3c8b3"),
    ("1.15", 2225, 1024, "a8e94b87888512ed8bd4f56955e9d03a59c3c8b3"),
    ("1.16", 2566, 1024, "0aedcdff9ad15f7afddc5c38fba9589fa094dd7d"),
    ("1.16.2", 2578, 1024, "0aedcdff9ad15f7afddc5c38fba9589fa094dd7d"),
    ("1.17", 2724, 1024, "ffb185df4be6e38d95f151ddbdc16806155c352e"),
)


def add_chunk(data, slot, chunk):
    encoded = io.BytesIO()
    chunk.write(encoded)
    sector = fixture(encoded.getvalue(), slot % 32, slot // 32)
    assert len(sector) == 12288 and slot < 1024
    struct.pack_into(">I", data, slot * 4, ((slot + 2) << 8) | 1)
    struct.pack_into(">I", data, 4096 + slot * 4, 1700000000 + slot)
    data.extend(sector[8192:])


def grid(version, length, number):
    if version == 1343:
        return nbt.ByteArray([number if number < 128 else number - 256] * length)
    return nbt.IntArray([number] * length)


def numeric_region(cases):
    data = bytearray(8192)
    for slot, (version, length, number) in enumerate(cases):
        level = nbt.Compound(xPos=nbt.Int(slot % 32), zPos=nbt.Int(slot // 32),
                             Biomes=grid(version, length, number), marker=nbt.Long(slot + 2**40))
        add_chunk(data, slot, nbt.File({"Level": level, "DataVersion": nbt.Int(version)}))
    return data


def client_names(jar, javap, *, snapshot=False):
    """Read only the registry constants from a verified game client."""
    if snapshot:
        digest, registry, count = "52cacb4730ddee013b67e10e49b99955b4ec10ea", "auh", 73
    else:
        digest, registry, count = "0f275bc1547d01fa5f56ba34bdc87d981ee12daf", "anh", 62
    assert hashlib.sha1(jar.read_bytes()).hexdigest() == digest
    listing = subprocess.check_output(
        [javap, "-classpath", jar, "-c", "-p", registry], timeout=30, text=True, errors="replace")
    # Each biome registration pushes its ID, resource key and new instance.
    # Exclude display names and later references to parent biomes.
    pairs = re.findall(r"(?:iconst_|[bs]ipush\s+)(\d+)\s*\n\s*\d+: ldc(?:_w)?\s+#\d+\s+"
                       r"// String ([a-z_]+)\s*\n\s*\d+: new ", listing)
    assert len(pairs) == len({key for _, key in pairs}) == len({n for n, _ in pairs}) == count
    return {key: int(n) for n, key in pairs}


def check_numeric(exe, source, base, original):
    names, cases, registries = {}, [], {}
    for tag, version, length, digest in NUMERIC:
        biomes = json.loads(checked(source / (tag + "-biomes.json"), digest))
        registries[version] = {entry["id"] for entry in biomes}
        for entry in biomes:
            name, number = entry["name"], entry["id"]
            assert names.setdefault(name, number) == number
            cases.append((version, length, number))
    assert len(cases) == 524 and len(names) == 81
    if original:
        # 18w08a retains the earlier spellings and adds IDs 40 through 50.
        assert set(original.values()) == registries[1631 if len(original) == 73 else 1343]
        for name, number in original.items():
            assert names.setdefault(name, number) == number
        assert len(names) == (134 if len(original) == 73 else 126)
    # Negative controls include a custom ID with the low byte of plains.
    cases.extend((version, length, 255 if version == 1343 else 257)
                 for _, version, length, _ in NUMERIC)
    world = base / "numeric"
    source_file = world / REGION
    source_file.parent.mkdir(parents=True)
    original = numeric_region(cases)
    source_file.write_bytes(original)
    # Start with an ID outside every registry to force an actual rewrite.
    # Separately test ordinary version checks and the explicit literal override.
    edits = base / "edits"
    edit_file = edits / REGION
    edit_file.parent.mkdir(parents=True)
    sample = [(version, length, 255) for _, version, length, _ in NUMERIC]
    initial = numeric_region(sample)
    edit_file.write_bytes(initial)
    selection = base / "numeric-scope.csv"
    writes = rejected = overrides = 0
    for name, number in sorted(names.items()):
        csv = base / (name + ".csv")
        run(exe, "-m", "select", "-w", world, "-q", f"Biome = minecraft:{name}", "-o", csv)
        expected = {i for i, (_, _, value) in enumerate(cases) if value == number}
        assert rows(csv) == expected, (name, number, rows(csv) ^ expected)
        out = base / name
        selected = {i for i, (v, _, _) in enumerate(sample) if number in registries[v]}
        command = [exe, "-m", "change", "-w", edits, "--fields", f"Biome={name}", "-o", out]
        if len(selected) < len(sample):
            failed = subprocess.run([*command, "--force"], capture_output=True, timeout=60)
            assert failed.returncode and not out.exists() and name.encode() in failed.stderr, name
            rejected += 1
            selection.write_text("".join(f"0;0;{i};0\n" for i in sorted(selected)), encoding="ascii")
            command.extend(["-s", selection])
        run(*command)
        check_numeric_edit(edit_file, out, sample, selected, number, name)
        writes += len(selected)
        if len(selected) < len(sample):
            override = base / ("literal-" + name)
            run(exe, "-m", "change", "-w", edits, "--fields", f"Biome='{name}'", "-o", override)
            check_numeric_edit(edit_file, override, sample, range(len(sample)), number, name)
            overrides += len(sample)
        assert edit_file.read_bytes() == initial
    assert source_file.read_bytes() == original
    print(f"Verified 524 numeric biome entries, {len(names)} names, {writes} compatible writes, "
          f"{rejected} rejected selections and {overrides} literal writes")


def check_numeric_edit(source, out, sample, selected, number, name):
    for before, after in zip(records(source), records(out / REGION), strict=True):
        slot = before[0]
        if slot not in selected:
            assert before == after, (name, slot)
            continue
        version, length, _ = sample[slot]
        wanted = parse(before[2])
        wanted["Level"]["Biomes"] = grid(version, length, number)
        assert before[:2] == after[:2] and canonical(parse(after[2])) == canonical(wanted), (name, version)


def check_conflicting_biomes(exe, base):
    """A stale numeric array must not select a chunk or absorb an edit."""
    verified = 0
    layouts = [(2834, "biomes"), (3465, "biomes"), (5141, "noise_biomes")]
    for (version, field), split in itertools.product(layouts, [False, True]):
        root = base / f"conflict-{version}-{split}"
        src = root / REGION
        src.parent.mkdir(parents=True)
        data = bytearray(8192)
        # The first chunk is valid. An edit that fails on the next chunk
        # must discard any staged changes to this one as well.
        for x in range(2):
            row = nbt.Compound(Y=nbt.Byte(0))
            row[field] = nbt.Compound(palette=nbt.List[nbt.String](["minecraft:desert"]))
            body = nbt.Compound(xPos=nbt.Int(x), zPos=nbt.Int(0))
            body["Sections" if version == 2834 else "sections"] = nbt.List([row])
            if field == "noise_biomes":
                body["status"] = nbt.String("minecraft:noise_biomes")
            wrapped = version == 2834
            chunk = nbt.File({"Level": body} if wrapped else body)
            if x:
                # Place the stale grid alongside the palette or across the Level boundary.
                target = chunk.setdefault("Level", nbt.Compound()) if wrapped != split else chunk
                target["Biomes"] = grid(version, 1024, 1)
            chunk["DataVersion"] = nbt.Int(version)
            add_chunk(data, x, chunk)
        src.write_bytes(data)
        for mode, *args in [
            ("select", "-q", "Biome contains plains"),
            ("select", "-q", "Biome !contains desert"),
            ("delete", "-q", "Biome contains 1"),
            ("export", "-q", "Biome contains 1"),
            ("change", "--fields", "Biome=forest"),
            ("change", "--fields", "Biome=forest", "--force"),
        ]:
            out = base / (f"unsafe-{verified}.csv" if mode == "select" else f"unsafe-{verified}")
            result = subprocess.run([exe, "-m", mode, "-w", root, *args, "-o", out],
                                    capture_output=True, timeout=30)
            assert result.returncode and b"Ambiguous biome layout" in result.stderr, (
                version, mode, args, result.returncode, result.stderr)
            reported = b"Biomes" if split and wrapped else field.encode()
            assert reported in result.stderr and b"1,0" in result.stderr.replace(b" ", b""), (
                version, split, mode, result.stderr)
            assert not out.exists() and src.read_bytes() == data
            verified += 1
    print(f"Verified {verified} rejected filters and changes with conflicting biome storage")


def custom_region(root):
    data = bytearray(8192)
    for i in range(1024):
        parts = []
        for y in [-4, 0, 19]:
            palette = nbt.List[nbt.String](["minecraft:plains", "test_pack:forest"])
            biomes = nbt.Compound(palette=palette, data=nbt.LongArray([0x5555555555555555]),
                                  extension=nbt.Int(i + y))
            blocks = nbt.Compound(palette=nbt.List([nbt.Compound(Name=nbt.String("minecraft:stone"))]))
            parts.append(nbt.Compound(Y=nbt.Byte(y), biomes=biomes, block_states=blocks))
        chunk = nbt.File(dict(DataVersion=nbt.Int(3465), xPos=nbt.Int(i % 32), zPos=nbt.Int(i // 32),
                              Status=nbt.String("minecraft:full"), sections=nbt.List(parts),
                              other=nbt.Long(2**44 + i)))
        add_chunk(data, i, chunk)
    (root / REGION).parent.mkdir(parents=True)
    (root / REGION).write_bytes(data)


def check_repeated_edits(exe, tmp):
    # Nine application launches on a generated 1.20.1 region. Cover different
    # namespaces sharing a path and finish with a selection crossing all stripes.
    world = tmp / "generated"
    custom_region(world)
    original = (world / REGION).read_bytes()
    expected = {i: parse(data) for i, _, data in records(world / REGION)}
    labels = ["blue_planet:orange_town", "blue_planet:forest", "blue_planet:orange/town",
              "other:orange_town", "blue_planet:the_void", "minecraft:forest", "test_pack:forest",
              "blue_planet:deep.ocean", "test_pack:orange_town"]
    edited = unchanged = 0
    for step, name in enumerate(labels):
        before = {i: (time, data) for i, time, data in records(world / REGION)}
        if step < 8:
            changed = {i for i in expected if i % 32 // 4 == step}
        else:
            changed = {i for i in expected if (i % 32 + i // 32) % 7 == 0}
        selection = tmp / f"selection-{step}.csv"
        selection.write_text("".join(f"0;0;{i % 32};{i // 32}\n" for i in sorted(changed)), encoding="utf8")
        dest = tmp / f"save-{step}"
        run(exe, "-m", "change", "-w", world, "-s", selection, "--fields", "Biome=" + name, "-o", dest)
        assert before == {i: (time, data) for i, time, data in records(world / REGION)}
        saved = {i: (time, data) for i, time, data in records(dest / REGION)}
        assert set(saved) == set(expected)
        for i, (time, data) in saved.items():
            assert time == before[i][0]
            if i in changed:
                for part in expected[i]["sections"]:
                    biomes = part["biomes"]
                    biomes.pop("data", None)
                    biomes["palette"] = nbt.List[nbt.String]([name])
                assert canonical(parse(data)) == canonical(expected[i]), (step, name, i)
                edited += 1
            else:
                assert data == before[i][1], (step, name, i)
                unchanged += 1
        world = dest
    for step, name in enumerate(labels):
        out = tmp / f"query-{step}.csv"
        run(exe, "-m", "select", "-w", world, "-q", f'Biome contains "{name}"', "-o", out)
        wanted = {i for i, chunk in expected.items() if chunk["sections"][0]["biomes"]["palette"][0] == name}
        assert wanted and rows(out) == wanted, (name, len(wanted), len(rows(out)))
    assert (tmp / "generated" / REGION).read_bytes() == original
    print(f"{len(labels)} successive saves and queries, {edited} changed records, {unchanged} untouched records")


def create(world, source):
    registries = {}
    data = bytearray(8192)
    for x, (version, tag, digest) in enumerate(VERSIONS):
        registries[x] = set(json.loads(checked(source / (tag + "-registries.json"), digest)))
        section = nbt.Compound(Y=nbt.Byte(-4), biomes=nbt.Compound(
            palette=nbt.List[nbt.String]([nbt.String("minecraft:plains")])
        ), other=nbt.ByteArray([1, 2, 3]))
        f = nbt.File(dict(DataVersion=nbt.Int(version), sections=nbt.List([section]),
                          xPos=nbt.Int(x), zPos=nbt.Int(0), Status=nbt.String("minecraft:full")))
        add_chunk(data, x, f)
    (world / REGION).parent.mkdir(parents=True)
    (world / REGION).write_bytes(data)
    return registries


def check_palette_names(exe, world, base, registries):
    """Check every registered name and leave all incompatible chunks intact."""
    before = list(records(world / REGION))
    writes = blocked = 0
    selection = base / "compatible.csv"
    for name in sorted(set.union(*registries.values())):
        selected = {i for i, names in registries.items() if name in names}
        selection.write_text("".join(f"0;0;{i};0\n" for i in sorted(selected)), encoding="ascii")
        out = base / f"palette-{name}"
        cmd = [exe, "-m", "change", "-w", world, "--fields", f"Biome={name}", "-o", out]
        if len(selected) < len(registries):
            failed = subprocess.run([*cmd, "--force"], capture_output=True, timeout=60)
            assert failed.returncode and not out.exists() and name.encode() in failed.stderr, name
            blocked += 1
        run(*cmd, "-s", selection)
        for source, actual in zip(before, records(out / REGION), strict=True):
            assert source[:2] == actual[:2]
            if source[0] not in selected:
                assert source == actual
                continue
            expected = parse(source[2])
            expected["sections"][0]["biomes"]["palette"][0] = nbt.String("minecraft:" + name)
            assert canonical(parse(actual[2])) == canonical(expected), (source[0], name)
            writes += 1
    assert writes == sum(map(len, registries.values()))
    print(f"Verified {writes} named palette edits and {blocked} incompatible selections")


def check_names(exe, jar, world, base):
    cases = [("SwAmP", "minecraft:swamp"), ("MINECRAFT:Desert", "minecraft:desert"),
             ("'Blue_Pack:Red/Stone'", "blue_pack:red/stone")]
    for i, (name, expected) in enumerate(cases):
        fields = ["--fields", f'Biome="{name}"']
        out = base / f"name-{i}"
        run(exe, "-m", "change", "-w", world, *fields, "-o", out)
        outputs = [out]
        if jar:
            reference = base / f"reference-{i}"
            shutil.copytree(world, reference)
            run("java", "-jar", jar, "-m", "change", "-w", reference, *fields)
            outputs.append(reference)
        for saved in outputs:
            for before, after in zip(records(world / REGION), records(saved / REGION), strict=True):
                doc = parse(before[2])
                grid = doc["sections"][0]["biomes"]
                grid["palette"][0] = nbt.String(expected)
                if saved == out:
                    assert before[:2] == after[:2]
                else:
                    # Java 2.9 emits one zero word even for a uniform palette.
                    grid["data"] = nbt.LongArray([0])
                assert canonical(parse(after[2])) == canonical(doc), (saved, name, before[0])

    for bad in ("''", "bad:path:extra", "bad name", "pack:", ":path", "-2147483649", "2147483648",
                "swmap", "minecraft:34", "swamp_hills", "extreme_hills", "minecraft:mountains", "invalid"):
        out = base / "invalid"
        result = subprocess.run([exe, "-m", "change", "-w", world, "-o", out, "--force",
                                 "--fields", f'Biome="{bad}"'], capture_output=True, timeout=30)
        assert result.returncode and b"biome" in result.stderr.lower() and not out.exists(), (bad, result)
    print("Verified normalized biome names in three releases and thirteen rejected edits")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("registries", type=Path)
    parser.add_argument("--jar", type=Path)
    parser.add_argument("--numeric", type=Path, help="directory with VERSION-biomes.json files")
    parser.add_argument("--client-1122", type=Path, help="check original names using a local 1.12.2 client JAR")
    parser.add_argument("--client-18w08a", type=Path, help="also check early 1.13 names using the 18w08a JAR")
    parser.add_argument("--javap", default="javap", help="path to the JDK class file inspector")
    args = parser.parse_args()
    if (args.client_1122 or args.client_18w08a) and not args.numeric:
        parser.error("client checks require --numeric")
    if args.numeric:
        original_names = client_names(args.client_1122, args.javap) if args.client_1122 else {}
        if args.client_18w08a:
            early = client_names(args.client_18w08a, args.javap, snapshot=True)
            assert original_names.items() <= early.items()
            original_names = early
        with tempfile.TemporaryDirectory() as tmp:
            check_numeric(args.exe, args.numeric, Path(tmp), original_names)
    rows = (Path(__file__).resolve().parents[1] / "rust/data/legacy.txt").read_text().splitlines()
    ids = {int(row.split()[2]) for row in rows if row.startswith("M ")}
    with tempfile.TemporaryDirectory() as tmp:
        base = Path(tmp)
        check_conflicting_biomes(args.exe, base)
        check_repeated_edits(args.exe, base)
        world = base / "input"
        registries = create(world, args.registries)
        original = (world / REGION).read_bytes()
        check_names(args.exe, args.jar, world, base)
        check_palette_names(args.exe, world, base, registries)
        seen = set()
        assert 47 in ids and 182 in ids and -1 in ids and 245 not in ids
        for number in sorted(ids | {245}):
            out = base / f"result{number}"
            command = [args.exe, "-m", "change", "-w", world, "--fields", f"Biome={number}", "-o", out]
            if number in (-1, 245):
                result = subprocess.run(command, timeout=30, capture_output=True)
                assert result.returncode and b"No biome name" in result.stderr and not out.exists()
                continue
            run(*command)
            for before, after in zip(records(world / REGION), records(out / REGION), strict=True):
                i = before[0]
                assert before[:2] == after[:2]
                expected = parse(before[2])
                actual = parse(after[2])
                name, = actual["sections"][0]["biomes"]["palette"]
                assert name.startswith("minecraft:") and name[10:] in registries[i], (number, name)
                if number == 47:
                    assert name == "minecraft:warm_ocean"
                elif number == 182:
                    assert name == "minecraft:stony_peaks"
                expected["sections"][0]["biomes"]["palette"][0] = nbt.String(name)
                assert canonical(actual) == canonical(expected)
                seen.add((number, i))
            csv = base / f"check{number}.csv"
            run(args.exe, "-m", "select", "-w", out, "-q", f"Biome = {number}", "-o", csv)
            assert sorted(csv.read_text().splitlines()) == [f"0;0;{i};0" for i in registries]
        assert len(seen) == (len(ids) - 1) * len(registries)
        print(f"Verified {len(seen)} versioned biome writes and selections and two rejected IDs")
        if args.jar:
            java = base / "java"
            shutil.copytree(world, java)
            run("java", "-jar", args.jar, "-m", "change", "-w", java, "--fields", "Biome=3")
            for label, path in [("Rust", base / "result3"), ("Java", java)]:
                names = [str(parse(r)["sections"][0]["biomes"]["palette"][0])
                         for _, _, r in records(path / REGION)]
                print(label, "Biome=3", names)
        assert original == (world / REGION).read_bytes()


if __name__ == "__main__":
    main()
