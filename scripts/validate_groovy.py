"""Check trusted standalone Groovy with a local MCA Selector 2.9 jar.

Only runs the reviewed programs below, on generated, disposable worlds.
Requires Python 3.10+, NumPy, nbtlib and a compatible Java installation.
"""
import argparse
from contextlib import closing
import io
import json
import os
from pathlib import Path
import shutil
import sqlite3
import struct
import subprocess
import tempfile

import nbtlib as nbt

from validate_anvil import REGION, parse, records
from validate_scripts import canonical, run
from validate_versions import fixture


IMPORTS = """import net.querz.mcaselector.io.mca.*
import net.querz.nbt.*
import net.querz.mcaselector.config.ConfigProvider
import groovy.transform.Field
import java.util.concurrent.atomic.AtomicInteger
@Field AtomicInteger calls = new AtomicInteger(-1)
@Field def dirs = ConfigProvider.WORLD.getWorldDirs()
void before() {
    assert dirs != null
    assert ConfigProvider.WORLD.getDimensionDirectories() == null
    assert ConfigProvider.DEFAULT_WORLD == null
    assert [dirs.region, dirs.entities, dirs.poi].every { it.isDirectory() }
    assert ConfigProvider.WORLD.worldUUID == UUID.nameUUIDFromBytes(dirs.region.absolutePath.bytes)
    assert calls.compareAndSet(-1, 0)
    println 'run started'
}
"""

FILTER = IMPORTS + """
boolean filter(ChunkData data) {
    calls.incrementAndGet()
    if (data.region() == null) return false
    assert data.region().getTimestamp() == 1700000000
    assert data.region().getCompressionType() == CompressionType.ZLIB
    assert data.location().getX() == data.region().getData().getInt('xPos')
    def ids = data.entities().getData().getList('Entities').collect { it.getString('id') }
    return ids.any { it.endsWith(':pig') } && data.poi().getData().getInt('visits') > 1
}
void after() { assert calls.get() == 1024 }
"""

CHANGE = IMPORTS + """
void apply(ChunkData data) {
    assert data.selected()
    int seq = calls.incrementAndGet()
    def terrain = data.region().getData()
    def visits = data.poi().getData().getInt('visits')
    terrain.putLong('InhabitedTime', terrain.getLong('InhabitedTime') + visits)
    data.entities().getData().putString('name', 'pig-' + seq)
    data.poi().getData().putInt('visits', visits * 2)
}
void after() { assert calls.get() == 2 }
"""

OVERLAY = """import net.querz.mcaselector.io.mca.ChunkData
import net.querz.mcaselector.config.ConfigProvider
int get(ChunkData data) {
    assert ConfigProvider.WORLD.worldDirs.region.parentFile.name == 'input'
    def root = data.region().getData()
    return (int)(root.getLong('InhabitedTime') + data.poi().getData().getInt('visits')
        + data.entities().getData().getList('Entities').size())
}
"""


def generate(world):
    """Combine three tiny independently serialized records per layer."""
    for layer in ("region", "entities", "poi"):
        body = bytearray(8192)
        for x in (1, 2, 3):
            fields = {
                "region": dict(xPos=nbt.Int(x), zPos=nbt.Int(7), InhabitedTime=nbt.Long(100 * x),
                               Status=nbt.String("minecraft:full"), backup=nbt.ByteArray([1, 2, 3])),
                "entities": dict(Position=nbt.IntArray([x, 7]), Entities=nbt.List([
                    nbt.Compound(id=nbt.String("minecraft:pig"))])),
                "poi": dict(visits=nbt.Int(x)),
            }
            encoded = io.BytesIO()
            nbt.File({"DataVersion": nbt.Int(3465), **fields[layer]}).write(encoded)
            chunk = fixture(encoded.getvalue(), x, 7)
            assert len(chunk) == 12288
            i = x + 7 * 32
            struct.pack_into(">I", body, 4 * i, (len(body) // 4096 << 8) + 1)
            struct.pack_into(">I", body, 4096 + 4 * i, 1700000000)
            body.extend(chunk[8192:])
        (world / layer).mkdir(parents=True)
        (world / layer / REGION.name).write_bytes(body)


def sparse_world(world, regions):
    """One terrain record per region at local chunk 1,7."""
    terrain = world / "region"
    terrain.mkdir(parents=True)
    for rx, rz in regions:
        encoded = io.BytesIO()
        nbt.File(dict(DataVersion=nbt.Int(3465), xPos=nbt.Int(rx * 32 + 1), zPos=nbt.Int(rz * 32 + 7),
                      InhabitedTime=nbt.Long(100), Status=nbt.String("minecraft:full"))).write(encoded)
        (terrain / f"r.{rx}.{rz}.mca").write_bytes(fixture(encoded.getvalue(), 1, 7))


def check_region_results(root, trusted):
    """Only Boolean true admits a region, including when before() installs a closure."""
    world, out, csv = root / "gates", root / "gated edits", root / "gated.csv"
    sparse_world(world, [(x, -1) for x in range(-3, 3)])
    before = {p: p.read_bytes() for p in (world / "region").glob("*.mca")}
    script = root / "region results.groovy"
    predicate = 'assert z == -1; return ["false", 1, true, false, null, "true"][x + 3]'
    script.write_text("def matchesRegion(int x, int z) { " + predicate + " }\n"
                      "boolean filter(data) { return data.region() != null }", encoding="utf-8")
    run(*trusted, "-m", "select", "-w", world, "-o", csv, "--filter-script", script)
    assert csv.read_text().splitlines() == ["-1;-1;-31;-25"]
    script.write_text("before = { -> matchesRegion = { int x, int z -> " + predicate + " } }\n"
                      "void apply(data) { data.region()?.getData()?.putLong('InhabitedTime', 999L) }",
                      encoding="utf-8")
    run(*trusted, "-m", "change", "-w", world, "-o", out, "--change-script", script)
    for path, raw in before.items():
        assert path.read_bytes() == raw
        edited = out / "region" / path.name
        if path.name == "r.-1.-1.mca":
            [original], [changed] = records(path), records(edited)
            assert original[:2] == changed[:2]
            expected = parse(original[2])
            expected["InhabitedTime"] = nbt.Long(999)
            assert canonical(parse(changed[2])) == canonical(expected)
        else:
            assert edited.read_bytes() == raw
    print("Verified strict Boolean matchesRegion for both filters and changes", flush=True)


def check_vacant_changes(root, trusted):
    """Exercise noncontiguous edits around terrain, lone sidecars and batch boundaries."""
    world, out = root / "vacancies", root / "vacancy edits"
    sparse_world(world, [(-1, -1)])
    positions = {"region": 39, "entities": 169, "poi": 301}
    for layer in ("entities", "poi"):
        x, z = divmod(positions[layer], 32)
        tag = nbt.File(dict(DataVersion=nbt.Int(3465)))
        if layer == "entities":
            tag.update(Position=nbt.IntArray([x - 32, z - 32]), Entities=nbt.List[nbt.Compound]())
        encoded = io.BytesIO()
        tag.write(encoded)
        (world / layer).mkdir()
        (world / layer / "r.-1.-1.mca").write_bytes(fixture(encoded.getvalue(), x, z))
    original = {p: p.read_bytes() for p in world.rglob("*.mca")}
    csv = root / "odd.csv"
    csv.write_text("".join(f"-1;-1;{i // 32 - 32};{i % 32 - 32}\n" for i in range(1, 1024, 2)),
                   encoding="ascii")
    script = root / "ordered edits.groovy"
    script.write_text("""import groovy.transform.Field
@Field int calls = 0
void apply(data) {
    int i = (data.location().getX() + 32) * 32 + data.location().getZ() + 32
    assert data.selected() && i == calls * 2 + 1
    calls++
    assert (data.region() != null) == (i == 39)
    assert (data.entities() != null) == (i == 169)
    assert (data.poi() != null) == (i == 301)
    for (layer in [data.region(), data.entities(), data.poi()]) {
        layer?.getData()?.putInt('sequence', calls)
    }
}
void after() { assert calls == 512 }
""", encoding="utf-8")
    edit = [*trusted, "-m", "change", "-w", world, "--change-script", script]
    run(*edit, "-s", csv, "-o", out)
    for path in original:
        [source], [result] = records(path), records(out / path.relative_to(world))
        assert source[:2] == result[:2]
        expected = parse(source[2])
        expected["sequence"] = nbt.Int(positions[path.parent.name] // 2 + 1)
        assert canonical(parse(result[2])) == canonical(expected)

    # Fail in the middle of a vacant batch after a real edit was staged.
    failed = root / "interrupted edits"
    script.write_text("""import net.querz.mcaselector.config.ConfigProvider
import groovy.transform.Field
@Field int calls = 0
void apply(data) {
    assert !data.selected()
    data.region()?.getData()?.putLong('InhabitedTime', 1234L)
    if (calls++ == 131) throw new IOException('ordered edit failure')
    if (calls > 132) after()
}
void after() {
    new File(ConfigProvider.WORLD.worldDirs.region.parentFile.parentFile, 'continued').text = 'unexpected'
}
""", encoding="utf-8")
    expect_failure([*edit, "-o", failed], failed, b"Groovy apply at chunk -28,-29")
    assert not (root / "continued").exists()
    assert {p: p.read_bytes() for p in world.rglob("*.mca")} == original
    print("Verified sparse edit order, lone sidecars, failure location and rollback", flush=True)


def check_region_order(root, trusted):
    """Multiple file writers must never reorder a stateful script."""
    regions = [(x, z) for x in range(-2, 2) for z in range(-3, 1)]
    world, out = root / "ordered world", root / "ordered world edits"
    sparse_world(world, reversed(regions))
    empty = Path("region/r.-3.-4.mca")
    (world / empty).write_bytes(bytes(8192))
    original = {p: p.read_bytes() for p in world.rglob("*.mca")}
    csv = root / "reverse.csv"
    rows = [f"{x};{z};{x * 32 + 1};{z * 32 + 7}\n" for x, z in reversed(regions)]
    csv.write_text("".join(rows) + "-3;-4\n", encoding="ascii")
    script = root / "region sequence.groovy"
    source = """import groovy.transform.Field
@Field int calls = 0
@Field int vacant = 0
void apply(data) {
    assert data.selected()
    if (data.region() == null) {
        assert calls == 0
        assert data.location().getX() == -96 + (vacant >> 5)
        assert data.location().getZ() == -128 + (vacant & 31)
        vacant++
        return
    }
    assert vacant == 1024
    data.region().getData().putInt('sequence', ++calls)
}
void after() { assert calls == 16 && vacant == 1024 }
"""
    script.write_text(source, encoding="utf-8")
    cmd = [*trusted, "-m", "change", "-w", world, "-s", csv, "--change-script", script,
           "--process-threads", "3", "--write-threads", "4"]
    run(*cmd, "-o", out)
    assert (out / empty).read_bytes() == original[world / empty]
    for i, (x, z) in enumerate(regions, 1):
        path = Path("region") / f"r.{x}.{z}.mca"
        [old], [new] = records(world / path), records(out / path)
        assert old[:2] == new[:2]
        expected = parse(old[2])
        expected["sequence"] = nbt.Int(i)
        assert canonical(parse(new[2])) == canonical(expected)

    # Fail after several regions have already been handed to the disk workers.
    failed = root / "failed sequence"
    script.write_text(source.replace("assert data.selected()",
                                     "if (calls == 15) throw new IOException('late region error')"),
                      encoding="utf-8")
    expect_failure([*cmd, "-o", failed], failed, b"Groovy apply at chunk 33,7")
    assert {p: p.read_bytes() for p in world.rglob("*.mca")} == original
    print("Verified stateful region order and late rollback with four file writers", flush=True)


def check_scan_text(root, trusted):
    """Read the same strings in standard UTF-8 and Java modified UTF-8 across a batch boundary."""
    src = root / "scan text"
    script = root / "scan text.groovy"
    script.write_text("""import net.querz.mcaselector.io.mca.ChunkData
import net.querz.nbt.Tag
int get(ChunkData data) {
    String key = 'a' + Character.toString(0) + new String(Character.toChars(0x1f48e))
    for (chunk in [data.region(), data.entities(), data.poi()]) {
        def root = chunk.getData()
        assert root.getList('names').getString(0) == key
        assert root.getList('palette').getCompound(0).getString(key) == key
        assert root.getListTag(key).getElementType() == Tag.Type.LONG
        assert root.getByteArray('raw').toList() == [0, 4, -16, -97, -110, -114]
    }
    return 1 + data.location().getX() + 32 * data.location().getZ()
}
boolean filter(ChunkData data) {
    return data.region() != null && get(data) % 2 == 1
}
""", encoding="ascii")
    key = "a\0💎"
    standard = b"\0\x06" + key.encode()
    modified = b"\0\x09a\xc0\x80\xed\xa0\xbd\xed\xb2\x8e"

    def region(layer, invalid=False):
        raw = bytearray(8192)
        for i in range(67):
            x, z = i % 32, i // 32
            doc = nbt.File({
                "DataVersion": nbt.Int(3465), "xPos": nbt.Int(x), "zPos": nbt.Int(z),
                "names": nbt.List([nbt.String(key)]), key: nbt.List[nbt.Long](),
                "palette": nbt.List([nbt.Compound({key: nbt.String(key)})]),
                "raw": nbt.ByteArray([0, 4, -16, -97, -110, -114]),
            }, root_name=key)
            if invalid and i == 65:
                doc["too_long"] = nbt.String("💎" * 12000)
            buf = io.BytesIO()
            doc.write(buf)
            data = buf.getvalue()
            assert data.count(standard) == 5
            if (layer + i) % 2:
                data = data.replace(standard, modified)
            record = fixture(data, x, z)
            assert len(record) == 12288
            struct.pack_into(">I", raw, 4 * i, (i + 2) * 256 + 1)
            raw.extend(record[8192:])
        return raw

    files = {}
    for i, layer in enumerate(("region", "entities", "poi")):
        path = src / layer / REGION.name
        path.parent.mkdir(parents=True)
        files[path] = region(i)
        path.write_bytes(files[path])
    csv = root / "text.csv"
    select = [*trusted, "-m", "select", "-w", src, "--filter-script", script]
    run(*select, "-o", csv)
    expected = [f"0;0;{i % 32};{i // 32}" for i in range(0, 67, 2)]
    assert sorted(csv.read_text().splitlines()) == sorted(expected)
    total = subprocess.check_output([*trusted, "-m", "sum", "-w", src, "--overlay-type", "Script",
                                     "--overlay-script", script], timeout=60)
    assert int(total) == sum(range(1, 68))
    assert all(path.read_bytes() == raw for path, raw in files.items())
    # The second batch must fail before a partial selection is published.
    poi = src / "poi" / REGION.name
    files[poi] = region(2, invalid=True)
    poi.write_bytes(files[poi])
    out = root / "no partial text.csv"
    expect_failure([*select, "-o", out], out, b"Groovy scan of poi at chunk 1,2")
    assert all(path.read_bytes() == raw for path, raw in files.items())
    print("Verified 201 UTF-8 and modified UTF-8 records, 34 matches, overlay sum and rollback", flush=True)


def check_layer_removals(root, trusted, reference):
    """Match Java's per-record setData(null) semantics on generated data."""
    world = root / "removal input"
    generate(world)
    script = root / "remove layers.groovy"
    script.write_text("""import net.querz.mcaselector.io.mca.ChunkData
void before() {}
void apply(ChunkData data) {
    assert data.selected()
    if (data.location().getX() == 1) {
        data.region().setData(null)
        data.entities().getData().putInt("updated", 24)
    } else {
        data.region().getData().putInt("updated", 57)
        data.entities().setData(null)
        data.poi().setData(null)
    }
}
void after() {}
""", encoding="utf-8")
    csv = root / "removal.csv"
    csv.write_text("0;0;1;7\n0;0;3;7\n", encoding="utf-8")
    snapshot = {p: p.read_bytes() for p in world.rglob("*.mca")}
    for label, cmd in [("Java", reference), ("Rust", trusted)]:
        dest = root / ("removal " + label)
        if label == "Java":
            shutil.copytree(world, dest)
            paths = ["-w", dest]
        else:
            paths = ["-w", world, "-o", dest]
        subprocess.run([*cmd, "-m", "change", *paths, "-s", csv, "--script", script,
                        "--process-threads", "1"], cwd=root, capture_output=True, timeout=90, check=True)
        for layer, removed, update in [("region", 1, 57), ("entities", 3, 24), ("poi", 3, None)]:
            path = Path(layer) / REGION.name
            original = {i: (stamp, raw) for i, stamp, raw in records(world / path)}
            output = {i: (stamp, raw) for i, stamp, raw in records(dest / path)}
            assert set(output) == set(original) - {7 * 32 + removed}, (label, layer)
            for i, (stamp, raw) in output.items():
                old_stamp, old_raw = original[i]
                expected = parse(old_raw)
                if i % 32 != 2 and update is not None:
                    expected["updated"] = nbt.Int(update)
                elif label == "Rust":
                    assert raw == old_raw, (layer, i)
                assert stamp == old_stamp and canonical(parse(raw)) == canonical(expected), (label, layer, i)
        assert {p: p.read_bytes() for p in world.rglob("*.mca")} == snapshot
    print("Matched Java removals, sibling edits, surviving NBT and timestamps in all three layers")


def check_list_types(root, trusted, reference):
    """Empty list types are observable and editable even with no other tag changes."""
    src = root / "list types"
    layers = {"region": nbt.Long, "entities": nbt.Compound, "poi": nbt.Double}
    originals = {}
    for name, kind in layers.items():
        raw = bytearray(8192)
        for x in range(6):
            doc = nbt.File(dict(
                DataVersion=nbt.Int(3465), xPos=nbt.Int(x), zPos=nbt.Int(0),
                Position=nbt.IntArray([x, 0]), Status=nbt.String("minecraft:full"),
                stored=nbt.List[kind](), other=nbt.List[nbt.Int](),
                rows=nbt.List([nbt.Compound(value=nbt.List[t]()) for t in (kind, nbt.Int)]),
                values=nbt.List([nbt.Short(11)]), zero=nbt.Double(-0.0 if name == "region" else 0.0),
            ), root_name=name)
            buf = io.BytesIO()
            doc.write(buf)
            record = fixture(buf.getvalue(), x, 0)
            assert len(record) == 12288
            struct.pack_into(">I", raw, 4 * x, (x + 2) * 256 + 1)
            struct.pack_into(">I", raw, 4096 + 4 * x, 1700000000 + x)
            raw.extend(record[8192:])
        path = Path(name) / REGION.name
        (src / name).mkdir(parents=True)
        (src / path).write_bytes(raw)
        originals[path] = raw
    script = root / "change lists.groovy"
    script.write_text("""import net.querz.mcaselector.io.mca.ChunkData
import net.querz.nbt.*
void before() {}
void after() {}
void apply(ChunkData data) {
    if (data.region() == null) return
    for (chunk in [data.region(), data.entities(), data.poi()]) {
        def root = chunk.getData()
        def stored = root.getListTag('stored')
        switch (data.location().getX()) {
            case 0: root.put('stored', new ListTag(Tag.Type.BYTE)); break
            case 1:
                root.putString('observed', String.valueOf(stored.getElementType()))
                root.put('copy', stored.copy())
                root.put('new', new ListTag(Tag.Type.STRING))
                root.getListTag('values').clear()
                break
            case 2:
                def rows = root.getListTag('rows')
                def first = rows.get(0)
                rows.set(0, rows.get(1))
                rows.set(1, first)
                break
            case 3: root.put('stored', new ListTag()); break
            case 4: root.put('moved', root.remove('other')); break
            // 5 is an unchanged control.
        }
    }
}
""", encoding="utf-8")
    for label, command in (("Java", reference), ("Rust", trusted)):
        dest = root / f"{label} lists"
        paths = ["-w", src, "-o", dest]
        if label == "Java":
            shutil.copytree(src, dest)
            paths = ["-w", dest]
        run(*command, "-m", "change", *paths, "--script", script,
            "--process-threads", "1", "--write-threads", "1")
        for path, raw in originals.items():
            kind = layers[path.parent.name]
            assert (src / path).read_bytes() == raw
            pairs = list(zip(records(src / path), records(dest / path), strict=True))
            assert len(pairs) == 6
            for x, (before, after) in enumerate(pairs):
                assert before[0] == after[0] == x
                expected = parse(before[2])
                if x == 0:
                    expected["stored"] = nbt.List[nbt.Byte]()
                elif x == 1:
                    expected["observed"] = nbt.String(kind.__name__.upper())
                    expected["copy"] = nbt.List[kind]()
                    expected["new"] = nbt.List[nbt.String]()
                    expected["values"] = nbt.List()
                elif x == 2:
                    expected["rows"].reverse()
                elif x == 3:
                    expected["stored"] = nbt.List()
                elif x == 4:
                    expected["moved"] = expected.pop("other")
                actual = parse(after[2])
                assert canonical(actual) == canonical(expected), (label, path, x, actual)
                if label == "Rust":
                    assert after[1] == before[1] and actual.root_name == expected.root_name
                    assert struct.pack(">d", actual["zero"]) == struct.pack(">d", expected["zero"])
                    if x == 5:
                        assert before == after
        print(f"{label} verified 18 typed-list edits and controls on three layers", flush=True)


def check_layer_lengths(root, trusted):
    """Alternate large, tiny and absent edits with independent markers per layer."""
    src = root / "varying layers"
    generate(src)
    script = root / "resize.groovy"
    script.write_text("""import net.querz.mcaselector.io.mca.ChunkData
void apply(ChunkData data) {
    if (data.region() == null) return
    int x = data.location().getX()
    def layers = [data.region(), data.entities(), data.poi()]
    for (int i = 0; i < layers.size(); ++i) {
        int size = [[32768, 0, 511], [300000, 1, 131072], [65536, -1, 4096]][x-1][i]
        if (size < 0) continue
        byte[] bytes = new byte[size]
        Arrays.fill(bytes, (byte)(x * 10 + i))
        layers[i].getData().putByteArray("test", bytes)
        layers[i].setTimestamp(1700000000 + x + i)
    }
}
""", encoding="utf-8")
    readback = root / "readback.groovy"
    readback.write_text("""import net.querz.mcaselector.io.mca.ChunkData
import groovy.transform.Field
@Field List<ChunkData> saved = []
void apply(ChunkData data) {
    if (data.region() != null) saved.add(data)
}
void after() {
    // Previously returned tags must survive subsequent reads and writes.
    assert saved.size() == 3
    for (data in saved) {
        int x = data.location().getX()
        def layers = [data.region(), data.entities(), data.poi()]
        for (int i = 0; i < layers.size(); ++i) {
            def tag = layers[i].getData()
            int size = [[32768, 300000, 65536], [0, 1, -1], [511, 131072, 4096]][i][x-1]
            if (size < 0) {
                assert !tag.containsKey("test")
            } else {
                byte[] bytes = tag.getByteArray("test")
                byte[] expected = new byte[size]
                Arrays.fill(expected, (byte)(x * 10 + i))
                assert Arrays.equals(bytes, expected)
            }
        }
    }
}
""", encoding="utf-8")
    original = {p.relative_to(src): p.read_bytes() for p in src.rglob("*.mca")}
    for mode, temp in (("default", "normal"), ("fallback", "temp" + os.pathsep + "source")):
        # The separator forces source loading even with a precompiled adapter.
        directory = root / ("layers " + temp)
        directory.mkdir()
        dest = root / ("saved layers " + mode)
        env = dict(os.environ, TEMP=str(directory), TMP=str(directory), TMPDIR=str(directory))
        copy = root / ("untouched " + mode)
        for world, output, program in ((src, dest, script), (dest, copy, readback)):
            result = subprocess.run([*trusted, "-m", "change", "-w", world, "-o", output, "--script", program],
                                    env=env, capture_output=True, timeout=90)
            assert result.returncode == 0, result.stderr[-1200:]
        for i, (layer, sizes) in enumerate((("region", (32768, 300000, 65536)),
                                            ("entities", (0, 1, -1)), ("poi", (511, 131072, 4096)))):
            path = Path(layer) / REGION.name
            assert (src / path).read_bytes() == original[path]
            assert list(records(dest / path)) == list(records(copy / path))
            rows = zip(sizes, records(src / path), records(dest / path), strict=True)
            for x, (size, old, new) in enumerate(rows, 1):
                if size < 0:
                    assert old == new
                    continue
                assert old[0] == new[0] and int.from_bytes(new[1], "big") == 1700000000 + x + i
                expected = parse(old[2])
                expected["test"] = nbt.ByteArray(memoryview(bytes([x * 10 + i]) * size).cast("b"))
                assert canonical(parse(new[2])) == canonical(expected), (mode, layer, x)
        print(f"Verified {mode} Groovy writes across nine records from 0 to 300000 added bytes", flush=True)


def check_float_bits(root, trusted):
    """Compare IEEE bits on each layer, including a list of compounds."""
    negative_zero = bytes.fromhex("80000000 8000000000000000")
    nan = bytes.fromhex("7fc12345 fff80000000abcde")
    other_nan = bytes.fromhex("7fc24680 7ff8000000012345")
    cases = [negative_zero, nan, nan, nan, negative_zero, negative_zero]
    src, out = root / "numbers", root / "edited numbers"
    raw = bytearray(8192)
    for x, bits in enumerate(cases):
        f, d = struct.unpack(">fd", bits)
        fields = dict(f=nbt.Float(f), d=nbt.Double(d))
        doc = nbt.File(dict(DataVersion=nbt.Int(3465), xPos=nbt.Int(x), zPos=nbt.Int(0),
                            Position=nbt.IntArray([x, 0]), Status=nbt.String("minecraft:full"),
                            nested=nbt.List([nbt.Compound(fields)]), **fields))
        buf = io.BytesIO()
        doc.write(buf)
        record = fixture(buf.getvalue(), x, 0)
        assert len(record) == 12288
        struct.pack_into(">I", raw, 4 * x, (x + 2) * 256 + 1)
        struct.pack_into(">I", raw, 4096 + 4 * x, 1700000000 + x)
        raw.extend(record[8192:])

    paths = [Path(layer) / REGION.name for layer in ("region", "entities", "poi")]
    for path in paths:
        (src / path).parent.mkdir(parents=True)
        (src / path).write_bytes(raw)
    script = root / "edit numbers.groovy"
    script.write_text("""import net.querz.mcaselector.io.mca.ChunkData
void apply(ChunkData data) {
    if (data.region() == null) return
    int x = data.location().getX()
    for (layer in [data.region(), data.entities(), data.poi()]) {
        def tag = layer.getData()
        // At x=3 only the NaN payloads change. No other write can mark it dirty.
        if (x == 2 || x == 4) tag.putInt('extra', 42)
        if (x == 3) {
            tag.putFloat('f', Float.intBitsToFloat(0x7fc24680))
            tag.putDouble('d', Double.longBitsToDouble(0x7ff8000000012345L))
        }
        if (x == 5) {
            tag.putFloat('f', 0.5f)
            tag.putDouble('d', -1.25d)
        }
    }
}""", encoding="utf-8")
    run(*trusted, "-m", "change", "-w", src, "-o", out, "--change-script", script)

    def packed(tag):
        assert isinstance(tag["f"], nbt.Float) and isinstance(tag["d"], nbt.Double)
        return struct.pack(">fd", tag["f"], tag["d"])

    for path in paths:
        assert (src / path).read_bytes() == raw
        for x, (original, before, after) in enumerate(zip(
                cases, records(src / path), records(out / path), strict=True)):
            assert before[:2] == after[:2]
            assert packed(parse(before[2])) == original
            if x < 2:
                assert before == after, (path, x, "no-op changed the compressed record")
            edited = parse(after[2])
            expected = {3: other_nan, 5: struct.pack(">fd", 0.5, -1.25)}.get(x, original)
            assert packed(edited) == expected and packed(edited["nested"][0]) == original, (path, x)
            assert edited.get("extra") == (42 if x in (2, 4) else None)
    print("Verified NaN payloads, signed zeros and no-op bytes on 18 records", flush=True)


def check_changes(world, edited, native):
    for layer in ("region", "entities", "poi"):
        path = Path(layer) / REGION.name
        total = 0
        for old, new in zip(records(world / path), records(edited / path), strict=True):
            total += 1
            assert old[0] == new[0]
            if native:
                assert old[1] == new[1]
            expected = parse(old[2])
            x = old[0] % 32
            if x == 1:
                if native:
                    assert old == new
            elif layer == "region":
                expected["InhabitedTime"] = nbt.Long(101 * x)
            elif layer == "entities":
                expected["name"] = nbt.String(f"pig-{x - 1}")
            else:
                expected["visits"] = nbt.Int(2 * x)
            assert canonical(parse(new[2])) == canonical(expected), (layer, x)
        assert total == 3


def expect_failure(args, output, text=None):
    result = subprocess.run(args, timeout=60, capture_output=True)
    assert result.returncode and not output.exists(), args
    if text:
        assert text in result.stderr, result.stderr[-900:]


def edit_selection(program, native, world, edited, csv, script, opts):
    # Java writes in place. Always give it its own disposable copy.
    paths = ["-w", world, "-o", edited]
    if not native:
        shutil.copytree(world, edited)
        paths = ["-w", edited]
    result = subprocess.run([*program, "-m", "change", *paths, "-s", csv, "--script", script, *opts],
                            cwd=edited.parent, capture_output=True, timeout=90, check=True)
    check_changes(world, edited, native)
    return result


def check_bindings(root, world, trusted, reference):
    """Match 2.9's JSR 223 binding, method precedence and closure hooks."""
    script = root / "bindings.groovy"
    script.write_text("""import javax.script.ScriptContext
import net.querz.mcaselector.io.mca.ChunkData
assert context.getAttribute('limit') == null
context.setAttribute('limit', 0, ScriptContext.ENGINE_SCOPE)
context.setAttribute('offset', 1, ScriptContext.GLOBAL_SCOPE)
def calls = 0
before = { ->
    limit = offset + 1
    filter = { ChunkData data ->
        calls++
        return data.region() != null && data.location().x >= limit
    }
}
after = { ->
    assert context.getAttribute('limit') == 2
    out.println "checked ${calls} chunks"
}
""", encoding="utf-8")
    edit = root / "bound change.groovy"
    edit.write_text("""import net.querz.mcaselector.io.mca.ChunkData
before = { -> throw new IllegalStateException('closure hid method') }
void before() { seq = 0 }
apply = { ChunkData data ->
    def terrain = data.region().getData()
    def visits = data.poi().getData().getInt('visits')
    terrain.putLong('InhabitedTime', terrain.getLong('InhabitedTime') + visits)
    data.entities().getData().putString('name', 'pig-' + (++seq))
    data.poi().getData().putInt('visits', visits * 2)
}
after = { -> out.println "changed ${seq} chunks" }
""", encoding="utf-8")

    for native, program in ((True, trusted), (False, reference)):
        label = "Rust" if native else "Java"
        csv = root / (label + " closures.csv")
        opts = ["--process-threads", "1", "--write-threads", "1"]
        pick = subprocess.run([*program, "-m", "select", "-w", world, "-o", csv, "--script", script,
                               *opts], cwd=root, capture_output=True, timeout=90, check=True)
        assert sorted(csv.read_text().splitlines()) == ["0;0;2;7", "0;0;3;7"], label
        assert (pick.stdout + pick.stderr).count(b"checked 1024 chunks") == 1, label
        if native:
            assert b"checked 1024 chunks" in pick.stderr

        edited = root / (label + " closures")
        result = edit_selection(program, native, world, edited, csv, edit, opts)
        assert (result.stdout + result.stderr).count(b"changed 2 chunks") == 1, label

    # A local variable is not exported as a callable, and code inside
    # a failed hook must not be treated as an absent optional hook.
    missing = root / "no callback.groovy"
    missing.write_text("def filter = { c -> true }", encoding="utf-8")
    failed = root / "unpublished"
    expect_failure([*trusted, "-m", "select", "-w", world, "-o", failed, "--script", missing],
                   failed, b"Missing filter(ChunkData) function")
    with edit.open("a", encoding="utf-8") as f:
        f.write("after = { -> throw new IOException('late closure error') }\n")
    expect_failure([*trusted, "-m", "change", "-w", world, "-o", failed, "-s", root / "Rust closures.csv",
                    "--script", edit], failed, b"late closure error")
    print("Verified script bindings, closure callbacks, method precedence and late rollback", flush=True)


def check_overlay_startup(root, world, trusted, write):
    # Record script initialization itself, even when no chunk reaches get().
    marker = root / "startup.txt"
    trace = """import net.querz.mcaselector.config.ConfigProvider
import groovy.transform.Field
@Field File trace = new File(ConfigProvider.WORLD.worldDirs.region.parentFile.parentFile, 'startup.txt')
"""
    overlay = write("trace overlay", trace + """
trace << 'overlay'
int get(data) { return 1 }
""")
    options = [*trusted, "-w", world, "--overlay-type", "Script", "--overlay-script", overlay]
    total = [*options, "-m", "sum"]
    image = [*options, "-m", "image", "--overlay-min-value", "0", "--overlay-max-value", "2"]
    bad = root / "invalid.csv"
    bad.write_text("not coordinates\n", encoding="ascii")
    expect_failure([*total, "-s", bad], marker)
    expect_failure(image, marker, b"--output required")
    expect_failure([*image, "-o", bad], marker, b"output already exists")
    assert bad.read_bytes().strip() == b"not coordinates"
    empty = root / "empty.png"
    expect_failure([*image, "-q", "xPos = 999", "-o", empty], marker, b"no chunks selected")
    assert not empty.exists()
    failed = write("failed filter", """
boolean filter(data) { return true }
void after() { throw new IllegalStateException('failed filter') }
""")
    expect_failure([*total, "--filter-script", failed], marker, b"Groovy after() failed")
    pick = write("trace filter", trace + """
boolean filter(data) { return data.location().getX() == 2 }
void after() { trace << 'filter ' }
""")
    result = subprocess.run([*total, "--filter-script", pick], check=True, capture_output=True, timeout=60)
    # Java selects all 32 slots along x = 2, including 31 without terrain.
    # The overlay must initialize after the filter finishes and run for each.
    assert result.stdout.strip() == b"32", result.stdout
    assert marker.read_bytes() == b"filter overlay"
    print("Verified overlay startup after selection, filter completion and PNG preflight", flush=True)


def check_startup_options(root, world, trusted):
    """Check effective launcher arguments in the child, including path quoting."""
    home = root / "separate profile"
    modules = root / "empty modules"
    home.mkdir()
    modules.mkdir()
    script = root / "startup.groovy"
    script.write_text("""import java.lang.management.ManagementFactory
import net.querz.mcaselector.io.mca.ChunkData
def options = ManagementFactory.runtimeMXBean.inputArguments
def tiers = options.findAll {
    it.startsWith('-XX:TieredStopAtLevel=')
}
def heaps = options.findAll { it.startsWith('-Xms') }
assert options.findAll { it.startsWith('-Xmx') } == ['-Xmx512m']
assert new File(System.getProperty('user.home')).name == 'separate profile'
// MCA Selector 2.9 resets logDir after launch. Check the original argument.
assert options.contains('-DlogDir=' + System.getProperty('user.home'))
assert System.getProperty('user.language') == 'en'
int level = 0
if (tiers == ['-XX:TieredStopAtLevel=1'] && heaps == ['-Xms64m']) level = 1
if (tiers.isEmpty() && heaps == ['-Xms64m']) level = 2
if (tiers == ['-XX:TieredStopAtLevel=3'] && heaps.isEmpty()) level = 3
if (tiers.isEmpty() && heaps == ['-Xms96m']) level = 4
get = { ChunkData data -> level }
""", encoding="utf-8")
    # An explicit heap or compiler option in any source suppresses both defaults.
    sources = dict(JAVA_TOOL_OPTIONS="-Duser.language=en", _JAVA_OPTIONS="",
                   JDK_JAVA_OPTIONS=f'-Duser.home="{home}" -DlogDir="{home}" '
                                    f'--module-path="{modules}" --add-modules=java.management')
    cases = [(None, "", b"3")]
    for source in sources:
        cases.extend([(source, " -XX:TieredStopAtLevel=3", b"9"), (source, " -Xms96m", b"12")])
    for override, option, expected in cases:
        env = dict(os.environ, **sources, APPDATA=str(home), LOCALAPPDATA=str(home))
        if override:
            env[override] += option
        result = subprocess.run([*trusted, "-m", "sum", "-w", world, "--overlay-type", "Script",
                                 "--overlay-script", script], env=env, capture_output=True, timeout=90)
        # Three chunks. Zero also catches duplicate or missing flags.
        assert result.returncode == 0 and result.stdout.strip() == expected, (override, option, result)
    # The same 17 generated chunks contribute to both sums. Without a CSV the
    # job has to plan for every slot, including the vacant ones.
    scattered = root / "scattered"
    selection = root / "scattered.csv"
    sparse_world(scattered, [(x, -1) for x in range(-8, 9)])
    selection.write_text("".join(f"{x};-1;{x * 32 + 1};-25\n" for x in range(-8, 9)), encoding="ascii")
    env = dict(os.environ, **sources, APPDATA=str(home), LOCALAPPDATA=str(home))
    for args, expected in [(["-s", selection], b"17"), ([], b"34")]:
        result = subprocess.run([*trusted, "-m", "sum", "-w", scattered, "--overlay-type", "Script",
                                 "--overlay-script", script, *args], env=env, capture_output=True, timeout=90)
        assert result.returncode == 0 and result.stdout.strip() == expected, (args, result)
    print("Verified startup options, sparse selections, quoted paths and all three JVM overrides", flush=True)
    check_sparse_compilation(root, trusted, scattered, selection, env)


def check_sparse_compilation(root, trusted, world, selection, env):
    """Check the VM actually launched for edits of the 17 scattered chunks."""
    script = root / "compiler.groovy"
    body = """import java.lang.management.ManagementFactory
import groovy.transform.Field
@Field int visits = 0
void before() {
    def flags = ManagementFactory.runtimeMXBean.inputArguments.findAll {
        it.startsWith('-XX:CICompilerCount=') || it.startsWith('-XX:TieredStopAtLevel=')
    }
    assert flags == EXPECTED
}
void apply(data) {
    ++visits
    if (data.region() != null) data.region().getData().putLong('InhabitedTime', 42L)
}
void after() { assert visits == VISITS }
"""

    def check(label, flags, selected=False, override=""):
        out = root / label
        script.write_text(body.replace("EXPECTED", json.dumps(flags))
                          .replace("VISITS", str(17 if selected else 17 * 1024)), encoding="utf8")
        before = {p.relative_to(world): p.read_bytes() for p in world.rglob("*.mca")}
        args = ["-s", selection] if selected else []
        settings = dict(env, JDK_JAVA_OPTIONS=env["JDK_JAVA_OPTIONS"] + override)
        result = subprocess.run([*trusted, "-m", "change", "-w", world, "--script", script,
                                 *args, "-o", out], env=settings, capture_output=True, timeout=90)
        assert result.returncode == 0, (label, result.stderr[-1500:])
        assert {p.relative_to(world): p.read_bytes() for p in world.rglob("*.mca")} == before
        assert {p.relative_to(out) for p in out.rglob("*.mca")} == before.keys()
        for name, data in before.items():
            if name.parent.name != "region":
                assert (out / name).read_bytes() == data
                continue
            [old], [new] = records(world / name), records(out / name)
            assert old[:2] == new[:2]
            expected = parse(old[2])
            expected["InhabitedTime"] = nbt.Long(42)
            assert canonical(parse(new[2])) == canonical(expected)

    limited = ["-XX:CICompilerCount=2"]
    check("sparse changes", limited)
    check("selected changes", ["-XX:TieredStopAtLevel=1"], selected=True)
    check("custom changes", ["-XX:CICompilerCount=3"], override=" -XX:CICompilerCount=3")
    # Each sidecar reserves 1,024 positions, even with an empty location table.
    for layer in ("poi", "entities"):
        (world / layer).mkdir()
    for x in range(-8, 7):
        layer = "poi" if x < 0 else "entities"
        (world / layer / f"r.{x}.-1.mca").write_bytes(bytes(8192))
    check("fifteen sidecars", limited)
    (world / "entities" / "r.7.-1.mca").write_bytes(bytes(8192))
    check("sixteen sidecars", [])
    print("Verified sparse compiler settings, callbacks, custom override and both sidecar layers", flush=True)


def check_heap_growth(root, trusted):
    """Retain 160 MiB across callbacks while editing 24 MiB of typed arrays."""
    from benchmark_world_edit import LargeArrays

    data = LargeArrays()
    src, dest = root / "large arrays", root / "large result"
    data.stage(src)
    script = root / "retained state.groovy"
    script.write_text("""import java.lang.management.ManagementFactory
import groovy.transform.Field
def options = ManagementFactory.runtimeMXBean.inputArguments
assert options.contains('-Xms64m') && options.contains('-Xmx512m')
@Field byte[][] keep
@Field int calls = 0
void before() {
    keep = new byte[640][]
    for (int i = 0; i < keep.length; i++) {
        keep[i] = new byte[262144]
        Arrays.fill(keep[i], (byte) (i % 127))
    }
}
void apply(data) {
    calls++
    if (data.region() == null) return
    assert calls == 1
    def tag = data.region().getData()
    assert tag.getInt('DataVersion') == 3463
    tag.putInt('DataVersion', 3465)
}
void after() {
    assert calls == 1024
    for (int i = 0; i < keep.length; i++) {
        assert keep[i].length == 262144 && keep[i][262143] == i % 127
    }
}
""", encoding="utf-8")
    env = dict(os.environ, JAVA_TOOL_OPTIONS="", _JAVA_OPTIONS="",
               JDK_JAVA_OPTIONS=f'-Duser.home="{root}" -DlogDir="{root}"')
    result = subprocess.run([*trusted, "-m", "change", "-w", src, "-o", dest, "--change-script", script],
                            env=env, cwd=root, capture_output=True, timeout=120)
    assert result.returncode == 0, result.stderr[-1000:]
    data.verify(src, dest)
    print("Verified 160 MiB retained script state and all 24 MiB of typed arrays", flush=True)


def check_adapter(root, world, trusted, script, precompiled):
    """Inspect what Java loaded, including the fallback for an unusable class path."""
    script.write_text("""import net.querz.mcaselector.io.mca.ChunkData
import net.querz.mcaselector.ui.Color
def owner = Thread.currentThread()
assert owner.name == 'main'
def config = net.querz.mcaselector.config.ConfigProvider
assert config.WORLD.worldDirs.region.isDirectory()
assert !config.GLOBAL.getDebug()
assert config.GLOBAL.chunkSelectionColor.toInt() == (int)0xccff7300L
assert Color.name == 'net.querz.mcaselector.ui.Color'
assert this.class.classLoader.getResource('java/lang/System.class') != null
assert Color.BLACK.toInt() == (int)0xff000000L
assert Color.DARK_GRAY.toInt() == (int)0xffa9a9a9L
assert Color.TRANSPARENT.toInt() == 0
assert Color.BLACK.is(Color.@BLACK)
def hex = "369c"
assert new Color("#${hex}").toInt() == (int)0xcc336699L
assert new Color('0X336699CC').toString() == '0x336699cc'
assert new Color('DarkGrey') == Color.DARK_GRAY
assert new Color('transparent') == Color.TRANSPARENT
assert new Color('rgb(-1,110%,0)').toString() == '0x00ff00ff'
assert new Color('rgba(21,11,7,0.55)').toString() == '0x150b078c'
assert new Color('hsl(120,50%,50%)').toString() == '0x408040ff'
assert new Color('hsla(360,100%,50%,.5)').toString() == '0x80000080'
for (invalid in ['#ffeez0', 'unknown', 'rgb(1,2,3,4)', 'rgba(1,2,3)', 'hsl(0,1,1)']) {
    try {
        new Color(invalid)
        assert false : invalid
    } catch (IllegalArgumentException expected) {}
}
try {
    Color.NO_SUCH_COLOR
    assert false
} catch (MissingPropertyException error) {
    assert error.property == 'NO_SUCH_COLOR'
}
try {
    Color.BLACK = Color.TRANSPARENT
    assert false
} catch (ReadOnlyPropertyException error) {
    assert error.property == 'BLACK'
}
get = { ChunkData data ->
    assert Thread.currentThread().is(owner)
    assert Color.BLACK.toString() == '0x000000ff'
    assert Color.@TRANSPARENT.toString() == '0x00000000'
    assert context.getAttribute('limit') == null
    assert !System.getProperty('sun.java.command', '').contains('final class McaSelectorBridge')
    assert config.GLOBAL.pasteChunksColor.toString() == '0x00ff00cc'
    assert config.WORLD.zoomLevelLODColor.toInt() == (int)0xff00a300L
    def sample = new Color(0.2d, 0.4d, 0.6d, 0.8d)
    assert sample.toString() == '0x336699cc'
    assert sample.setAlphaPercent(0.5d).toInt() == (int)0x80336699L
    assert sample.toInt() == (int)0xcc336699L
    assert Color.shade((int)0xff334455L, 3) == (int)0xff364758L
    assert Color.blend((int)0xff334455L, (int)0xff003377L, 0.5f) == (int)0xff193b66L
    def resource = ClassLoader.getSystemResource("McaSelectorBridge.class")
    if (resource == null) return 3
    File bridge = new File(resource.toURI())
    assert bridge.parentFile.name.startsWith("mca-bridge-")
    assert bridge.parentFile.list().toList().sort() == [
        bridge.name, 'McaSelectorColors.class', 'McaSelectorPath.class', 'McaSelectorScriptLoader.class',
        'McaSelectorWebColor.class']
    return 7
}
""", encoding="utf-8")
    for name, staged in (("worker temp", precompiled), ("temp" + os.pathsep + "fallback", False)):
        directory = root / name
        directory.mkdir()
        env = dict(os.environ, TEMP=str(directory), TMP=str(directory), TMPDIR=str(directory))
        result = subprocess.run([*trusted, "-m", "sum", "-w", world, "--overlay-type", "Script",
                                 "--overlay-script", script], env=env, capture_output=True, timeout=60)
        # The generated world contains three chunks.
        assert result.returncode == 0 and result.stdout.strip() == (b"21" if staged else b"9"), result
        assert not list(directory.glob("mca-bridge-*")), directory
    print("Verified adapter loading, script thread, startup settings, class path fallback and cleanup", flush=True)
    print("Verified all three Color constants, missing names and read-only properties", flush=True)
    print("Verified web color literals, interpolation, named colors and invalid arguments", flush=True)


def desktop_history(root):
    """Make empty CLI history meaningful even on a machine with no desktop profile."""
    db = root / "MCA Selector" / "recent.sqlite"
    db.parent.mkdir(exist_ok=True)
    script = root / "private Ω.groovy"
    script.write_text("throw new AssertionError('unexpected script')", encoding="utf-8")
    folder = root / "offline" / "DIM-1"
    catalog = json.dumps({"folder": str(folder), "dimensions": [str(folder)]})
    with closing(sqlite3.connect(db)) as conn, conn:
        conn.execute("CREATE TABLE recent_scripts(id INTEGER PRIMARY KEY, kind TEXT, path TEXT)")
        conn.executemany("INSERT INTO recent_scripts VALUES(?, ?, ?)",
                         [(1700000000000 + i, kind, str(script))
                          for i, kind in enumerate(("filter", "change", "overlay"))])
        conn.execute("CREATE TABLE recent(id INTEGER PRIMARY KEY, root TEXT, dimension TEXT,"
                     " inputs TEXT, folder TEXT, catalog TEXT)")
        conn.execute("INSERT INTO recent VALUES(?, ?, ?, '', ?, ?)",
                     (1700000000000, str(folder.parent), "minecraft:the_nether", str(folder), catalog))
    return db, script


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path)
    parser.add_argument("--reference-java", type=Path,
                        help="Java executable for the original 2.9 CLI only, e.g. JDK 24 when testing JDK 25")
    parser.add_argument("--adapter", choices=("source", "precompiled"),
                        help="verify the build's adapter and automatic source fallback")
    args = parser.parse_args()
    exe, jar = args.exe.resolve(), args.jar.resolve()
    reference = [args.reference_java.resolve(strict=True) if args.reference_java else "java", "-jar", jar]
    with tempfile.TemporaryDirectory(prefix="Groovy script checks ") as tmp:
        root = Path(tmp)
        world = root / "input"
        generate(world)
        snapshot = {p: p.read_bytes() for p in world.rglob("*.mca")}

        def write(name, text):
            target = root / (name + ".groovy")
            target.write_text(text, encoding="utf-8")
            return target

        pick = write("filter by visits", FILTER)
        mixed = write("boolean results", IMPORTS + """
@Field def startup = [ConfigProvider.GLOBAL.getDebug(), ConfigProvider.GLOBAL.processThreads,
                      ConfigProvider.GLOBAL.writeThreads]
def filter(ChunkData data) {
    assert startup == [true, 3, 2]
    if (calls.get() == 0) {
        def g = ConfigProvider.GLOBAL
        assert ConfigProvider.OVERLAY.getOverlays() == null
        assert g.getRecentWorlds().isEmpty()
        assert g.getRecentFilterScripts().isEmpty()
        assert g.getRecentChangeScripts().isEmpty()
        assert g.getRecentOverlayScripts().isEmpty()
        assert [g.filterScript, g.overlayScript, g.changeScript].every {
            it.file() == null && !it.saved() && it.text().isEmpty()
        }
    }
    calls.incrementAndGet()
    if (data.region() == null) return null
    switch (data.location().getX()) {
        case 1: return 'true'
        case 2: return 1
        case 3: return true
        default: return false
    }
}
void after() { assert calls.get() == 1024 }
""")
        change = write("change three layers", CHANGE.replace(
            "assert data.selected()", """assert data.selected()
    assert !ConfigProvider.GLOBAL.getDebug()
    assert ConfigProvider.GLOBAL.getProcessThreads() == 1
    assert ConfigProvider.GLOBAL.getWriteThreads() == 1"""))
        overlay = write("visitor score", OVERLAY.replace(
            "def root =", """assert ConfigProvider.GLOBAL.getProcessThreads() == 2
    assert ConfigProvider.GLOBAL.getWriteThreads() == 3
    assert !ConfigProvider.GLOBAL.getDebug()
    def root ="""))
        trusted = [exe, "--trusted-groovy-jar", jar]
        check_overlay_startup(root, world, trusted, write)
        check_bindings(root, world, trusted, reference)
        check_float_bits(root, trusted)
        check_layer_lengths(root, trusted)
        check_layer_removals(root, trusted, reference)
        check_list_types(root, trusted, reference)
        check_scan_text(root, trusted)
        if args.adapter:
            check_startup_options(root, world, trusted)
            check_heap_growth(root, trusted)
            check_adapter(root, world, trusted, root / "adapter.groovy", args.adapter == "precompiled")
        out = root / "must not exist"
        # A file extension, query string or jar argument alone cannot switch
        # the application's expression runtime.
        expect_failure([exe, "-m", "select", "-w", world, "-o", out, "--script", pick], out)
        expect_failure([*trusted, "-m", "select", "-w", world, "-o", out, "-q", "xPos = 1"], out,
                       b"explicit standalone script file")

        profile = root / "desktop profile"
        profile.mkdir()
        files = desktop_history(profile)
        before = {p: (p.stat().st_mtime_ns, p.read_bytes()) for p in files}
        for native, program in ((True, trusted), (False, reference)):
            label = "Rust" if native else "Java"
            csv = root / (label + ".csv")
            opts = ["--process-threads", "1", "--write-threads", "1"]
            run(*program, "-m", "select", "-w", world, "-o", csv, "--script", pick, *opts)
            assert sorted(csv.read_text().splitlines()) == ["0;0;2;7", "0;0;3;7"], label
            # Java selects only the Boolean true. A string, a number
            # or a missing result must never become a positive match.
            strict = root / (label + "-booleans.csv")
            # A script field initializer sees the flags before before() or
            # any callbacks. Keep the optional debug logs in this test tree.
            env = dict(os.environ, LOCALAPPDATA=str(profile), APPDATA=str(profile))
            subprocess.run([*program, "-m", "select", "-w", world, "-o", strict, "--script", mixed,
                            "--process-threads", "3", "--write-threads", "2", "--debug"],
                           cwd=root, env=env, capture_output=True, timeout=90, check=True)
            assert strict.read_text().splitlines() == ["0;0;3;7"], label
            assert {p: (p.stat().st_mtime_ns, p.read_bytes()) for p in files} == before, label
            print(f"{label} CLI received no desktop history and left the profile intact", flush=True)
            print(f"{label} matched only Boolean true across 1024 callbacks", flush=True)
            edited = root / (label + " edited")
            edit_selection(program, native, world, edited, csv, change, opts)
            print(f"{label} matched both selected slots and all nine typed records", flush=True)

        result = subprocess.run([*trusted, "-m", "sum", "-w", world, "--overlay-type", "Script",
                                 "--overlay-script", overlay, "--process-threads", "2",
                                 "--write-threads", "3"], capture_output=True, timeout=60)
        assert result.returncode == 0 and result.stdout.strip() == b"609", result

        # The JVM should see the resolved inputs before field initialization.
        # Include spaces, an apostrophe and a dollar sign in folder names.
        split = root / "split"
        split.mkdir()
        folders = ["land $split", "villager's homes", "mobs (1)"]
        overrides = []
        for layer, folder in zip(("region", "poi", "entities"), folders, strict=True):
            target = root / folder
            shutil.copytree(world / layer, target)
            overrides.extend(["--" + layer, target])
        custom = write("layer overrides", FILTER.replace("assert dirs != null", """
    assert dirs.region.name == 'land $split'
    assert dirs.poi.name == "villager's homes"
    assert dirs.entities.name == 'mobs (1)'
"""))
        for label, program in (("Rust", trusted), ("Java", reference)):
            result = root / (label + " overrides.csv")
            run(*program, "-m", "select", "-w", split, *overrides, "-o", result, "--script", custom, *opts)
            assert sorted(result.read_text().splitlines()) == ["0;0;2;7", "0;0;3;7"], label
        for layer, folder in zip(("region", "poi", "entities"), folders, strict=True):
            assert (root / folder / REGION.name).read_bytes() == snapshot[world / layer / REGION.name]

        dimensions = root / "dimensions test"
        shutil.copytree(world, dimensions / "DIM-1")
        nether = write("nether input", OVERLAY.replace("'input'", "'DIM-1'"))
        result = subprocess.run([*trusted, "-m", "sum", "-w", dimensions,
                                 "--dimension", "the_nether", "--overlay-type", "Script",
                                 "--overlay-script", nether], capture_output=True, timeout=60)
        assert result.returncode == 0 and result.stdout.strip() == b"609", result
        destination, imported = root / "destination", root / "imported"
        (destination / "region").mkdir(parents=True)
        source_filter = write("nether filter", FILTER.replace("assert dirs != null",
                              "assert dirs.region.parentFile.name == 'DIM-1'"))
        run(*trusted, "-m", "import", "-w", destination, "--source-world", dimensions,
            "--source-dimension", "the_nether", "--filter-script", source_filter, "-o", imported)
        assert [slot for slot, _, _ in records(imported / REGION)] == [226, 227]
        assert not list(destination.rglob("*.mca"))
        for path, data in snapshot.items():
            assert (dimensions / "DIM-1" / path.relative_to(world)).read_bytes() == data
        print("Verified world directories, UUIDs, split layers, a Nether overlay and source filter", flush=True)

        # The script can read metadata and update the timestamp or codec
        # without altering the typed fields. Keep the first slot untouched.
        metadata = write("header changes", IMPORTS + """
void apply(ChunkData data) {
    if (data.region().getData().getInt('xPos') == 2) {
        data.region().setTimestamp(data.region().getTimestamp() + 1)
    } else {
        data.region().setCompressionType(CompressionType.UNCOMPRESSED)
    }
}
""")
        changed = root / "headers"
        run(*trusted, "-m", "change", "-w", world, "-s", root / "Rust.csv", "-o", changed,
            "--change-script", metadata)
        buffer = (changed / REGION).read_bytes()
        for i, timestamp, raw in records(world / REGION):
            stamp = struct.unpack_from(">I", buffer, 4096 + 4 * i)[0]
            assert stamp == int.from_bytes(timestamp, "big") + (i % 32 == 2)
            offset = int.from_bytes(buffer[4 * i:4 * i + 3], "big") * 4096
            size = struct.unpack_from(">I", buffer, offset)[0]
            edited = buffer[offset:offset + 4 + size]
            if i % 32 == 3:
                assert edited[4] == 3
                doc = nbt.File.parse(io.BytesIO(edited[5:]))
                assert canonical(doc) == canonical(parse(raw))
            else:
                assert edited == raw
        for layer in ("entities", "poi"):
            other = Path(layer) / REGION.name
            assert list(records(world / other)) == list(records(changed / other))

        # Exercise realistic terrain records and PNG export.
        terrain = root / "hills 世界"
        run(exe, "-m", "fixture", "--side", "1", "--terrain", "-o", terrain)
        original = (terrain / REGION).read_bytes()
        version = write("integer overlay", """import net.querz.mcaselector.io.mca.ChunkData
import net.querz.mcaselector.config.ConfigProvider
int get(ChunkData data) {
    def dirs = ConfigProvider.WORLD.worldDirs
    assert ConfigProvider.GLOBAL.getProcessThreads() == 3
    assert ConfigProvider.GLOBAL.getWriteThreads() == 1
    assert dirs.region.parentFile.name == 'hills 世界'
    assert dirs.entities == null && dirs.poi == null
    assert data.region() != null && data.entities() == null && data.poi() == null
    return data.region().getData().getInt('DataVersion')
}
""")
        image = ["-m", "image", "-w", terrain, "--overlay-min-value", "0", "--overlay-max-value", "5000"]
        actual, expected = root / "actual.png", root / "expected.png"
        run(*trusted, *image, "--overlay-type", "Script", "--overlay-script", version, "-o", actual,
            "--process-threads", "3", "--write-threads", "1")
        run(exe, *image, "--overlay-type", "DataVersion", "-o", expected)
        assert actual.read_bytes() == expected.read_bytes()
        assert (terrain / REGION).read_bytes() == original
        print("Verified timestamp and codec edits, original records and 1,024-chunk overlay PNG", flush=True)

        # Two full batches and a short tail with non-contiguous slots.
        # A shared counter detects skipped, reordered or repeated callbacks.
        slots = list(range(3, 900, 7))
        assert len(slots) == 129
        sparse = root / "sparse.csv"
        rows = [f"0;0;{i % 32};{i // 32}" for i in slots]
        sparse.write_text("\n".join(rows) + "\n", encoding="ascii")
        counter = """import net.querz.mcaselector.io.mca.ChunkData
import groovy.transform.Field
@Field int calls = 0
"""
        ordered = write("ordered sparse callbacks", counter + """
boolean filter(ChunkData data) {
    int n = calls++
    assert data.selected()
    assert data.location().getX() + 32 * data.location().getZ() == 3 + 7 * n
    return n == 0 || n == 63 || n == 64 || n == 127 || n == 128
}
void after() { assert calls == 129 }
""")
        chosen = root / "ordered.csv"
        select = [*trusted, "-m", "select", "-w", terrain, "-s", sparse, "--filter-script"]
        run(*select, ordered, "-o", chosen)
        assert sorted(chosen.read_text().splitlines()) == sorted(rows[i] for i in [0, 63, 64, 127, 128])

        # A failure on the first slot of the second batch must reach the
        # parent even when the remaining input exceeds the OS pipe buffer.
        failed = write("reject mid scan", counter + """
boolean filter(ChunkData data) {
    int n = calls++
    if (n == 64) throw new IOException('ordered failure')
    return true
}
""")
        expect_failure([*select, failed, "-o", out], out, b"Groovy filter at chunk 3,14")
        signed = write("signed samples", """import net.querz.mcaselector.io.mca.ChunkData
int get(ChunkData data) {
    int x = data.location().getX()
    return x == 0 ? Integer.MIN_VALUE : (x == 1 ? Integer.MAX_VALUE : -1)
}
""")
        signed_total = subprocess.run([*trusted, "-m", "sum", "-w", terrain, "--overlay-type", "Script",
                                       "--overlay-script", signed], capture_output=True, timeout=60, check=True)
        assert signed_total.stdout.strip() == b"-992", signed_total
        assert (terrain / REGION).read_bytes() == original
        print("Verified 129 ordered callbacks, a mid-batch error and signed 32-bit samples", flush=True)

        # Null samples count as zero. Invalid non-null values still fail
        # the export and must not publish an image with invented scores.
        invalid = write("invalid score", """import net.querz.mcaselector.io.mca.ChunkData
def get(ChunkData c) { return c.location().getX() == 0 ? null : '0' }
""")
        incomplete = root / "invalid.png"
        expect_failure([*trusted, *image, "--overlay-type", "Script", "--overlay-script", invalid,
                        "-o", incomplete], incomplete, b"Expected integer overlay result")
        assert (terrain / REGION).read_bytes() == original

        # 2.9 predates matchesRegion. Validate this newer hook separately.
        check_region_results(root, trusted)
        check_vacant_changes(root, trusted)
        check_region_order(root, trusted)
        gated = write("reject this region", IMPORTS + """
boolean matchesRegion(int x, int z) { return x != 0 || z != 0 }
boolean filter(ChunkData data) { throw new IllegalStateException('gate failed') }
void after() { assert calls.get() == 0 }
""")
        empty = root / "empty.csv"
        run(*trusted, "-m", "select", "-w", world, "-o", empty, "--filter-script", gated)
        assert not empty.read_bytes().strip()

        bound_gate = write("bound region gate", """import net.querz.mcaselector.io.mca.ChunkData
before = { -> matchesRegion = { int x, int z -> x != 0 || z != 0 } }
filter = { ChunkData c -> throw new IllegalStateException('bound gate failed') }
""")
        rejected = root / "bound empty.csv"
        run(*trusted, "-m", "select", "-w", world, "-o", rejected, "--filter-script", bound_gate)
        assert not rejected.read_bytes().strip()

        test_change = [*trusted, "-m", "change", "-w", world, "-s", root / "Rust.csv",
                       "-o", out, "--change-script"]
        late = write("late failure", CHANGE.replace("assert calls.get() == 2",
                     "throw new IllegalStateException('deliberate late failure')"))
        expect_failure([*test_change, late], out, b"Groovy after() failed")
        bad = write("bad data", CHANGE.replace("int seq = calls.incrementAndGet()",
                    "int seq = calls.incrementAndGet(); if (seq == 2) throw new IOException('stop')"))
        expect_failure([*test_change, bad], out, b"Groovy apply at chunk 3,7")
        move = write("wrong chunk", CHANGE.replace("def visits =", "terrain.putInt('xPos', 400); def visits ="))
        expect_failure([*test_change, move], out, b"Use import or swap to relocate chunks")
        assert {p: p.read_bytes() for p in world.rglob("*.mca")} == snapshot
        print("Verified explicit opt-in, overlay sum, region gate, three rollback paths and source bytes")


if __name__ == "__main__":
    main()
