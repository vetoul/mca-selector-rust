"""Compare external terrain, POI and entity layers against the 2.9 CLI.
Uses temporary Anvil files only. Requires Python 3.10+, NumPy and nbtlib.
"""
import argparse
import io
from pathlib import Path
from random import Random
from shutil import copytree
import subprocess
import tempfile

import nbtlib as nbt

from benchmark_layer_edits import sidecars
from benchmark_scripts import snapshot
from validate_anvil import REGION, parse, records
from validate_layer_filters import coordinates
from validate_scripts import canonical, run
from validate_versions import fixture


def check_change(label, cmd, root, source, before, selected, mode, options, expected_ticks):
    # Java edits a disposable copy. Rust reads the separate input folders
    # and creates a new output under the temporary directory.
    dst = root / f"{label} {mode}"
    if label == "java":
        for name in expected_ticks:
            (dst / name).mkdir(parents=True)
            (dst / name / REGION.name).write_bytes(before[root / ("input " + name) / REGION.name])
        paths = ["-w", dst]
    else:
        paths = [*source, "-o", dst]
    run(*cmd, "-m", "change", *paths, "-s", selected, *options,
        "--process-threads", "1", "--write-threads", "1")
    for name, ticks in expected_ticks.items():
        (i, timestamp, raw), = records(root / ("input " + name) / REGION.name)
        (j, stamp, edited), = records(dst / name / REGION.name)
        assert i == j and (label == "java" or stamp == timestamp)
        expected = parse(raw)
        key = "InhabitedTime" if name == "region" else "ticks"
        expected[key] = nbt.Long(ticks)
        actual = parse(edited)
        assert canonical(actual) == canonical(expected), (label, mode, name, actual)
        if label == "rust":
            assert actual.root_name == expected.root_name == name
    assert all(file.read_bytes() == data for file, data in before.items())
    print(f"{label} three-layer {mode} preserved every other typed tag", flush=True)


def check_csv_deletion(exe, root):
    """Check both sides of a shuffled selection on a fresh four-region world."""
    source = root / "generated"
    run(exe, "-m", "fixture", "--side", "2", "-o", source)
    names = sorted(p.name for p in (source / "region").glob("*.mca"))
    assert len(names) == 4 and "r.-1.0.mca" in names
    sidecars(source, names)
    before = snapshot(source)
    lines = []
    selected = {}
    for name in names:
        _, rx, rz, _ = name.split(".")
        rx, rz = int(rx), int(rz)
        selected[name] = set()
        for i in range(1024):
            x, z = rx * 32 + i % 32, rz * 32 + i // 32
            if (x * 211 + z * 137) % 17 < 9:
                selected[name].add(i)
                lines.append(f" {rx} ; {rz:+} ; {x:+} ; {z} " if i % 107 == 0 else f"{rx};{rz};{x};{z}")

    # Repeated entries, a whole region that also has individual entries,
    # and a valid coordinate well outside the world.
    lines.extend(lines[::59])
    lines.extend(["-1;0", "799;-2;25568;-64"])
    selected["r.-1.0.mca"] = set(range(1024))
    Random(338).shuffle(lines)
    body = "\r\n".join(lines)
    scope = root / "delete.csv"
    for inverted in (False, True):
        data = (("inverted\r\n" if inverted else "") + body).encode("utf-8-sig")
        scope.write_bytes(data)
        out = root / ("inverted" if inverted else "normal")
        run(exe, "-m", "delete", "-s", scope, "-w", source, "-o", out)
        count = 0
        for layer in ("region", "entities", "poi"):
            for name in names:
                path = Path(layer) / name
                prior = list(records(source / path))
                assert len(prior) == 1024
                expected = [row for row in prior if (row[0] in selected[name]) == inverted]
                actual = list(records(out / path)) if (out / path).exists() else []
                assert actual == expected, (out.name, path)
                count += len(actual)
        assert scope.read_bytes() == data and snapshot(source) == before
        print(f"{out.name} selection preserved all {count} surviving slots, timestamps and payloads")

    # An error after thousands of valid rows must reject the entire operation.
    out = root / "unpublished"
    for invalid in (b"1;1;0;0", b"0;0;0;99999999999999", b"1;1;32;32;0",
                    b"0;0;0;0\xff", b"0;0;;0", b"inverted"):
        data = f"inverted\r\n{body}\r\n".encode("utf-8-sig") + invalid + b"\r\n"
        scope.write_bytes(data)
        paths = set(root.iterdir())
        result = subprocess.run([exe, "-m", "delete", "-s", scope, "-w", source, "-o", out],
                                capture_output=True, timeout=45)
        assert result.returncode != 0 and not out.exists(), invalid
        assert set(root.iterdir()) == paths and scope.read_bytes() == data
    assert before == snapshot(source)
    print("Rejected six malformed selections without publishing any output")


def check_unpopulated_selection(exe, jar, root):
    """Select records in a terrain gap and beyond the last terrain file."""
    source = root / "sparse"
    (source / "region").mkdir(parents=True)
    data = io.BytesIO()
    nbt.File(dict(DataVersion=nbt.Int(3465), xPos=nbt.Int(0), zPos=nbt.Int(0))).write(data)
    (source / REGION).write_bytes(fixture(data.getvalue(), 0, 0))
    names = [REGION.name, "r.1.0.mca"]
    sidecars(source, names)
    before = snapshot(source)
    scope = root / "sparse.csv"
    body = b"0;0;1;0\n1;0;33;0\n"
    scope.write_bytes(body)
    for label, command in (("java", ["java", "-jar", jar]), ("rust", [exe])):
        for mode in ("export", "delete"):
            output = root / f"sparse-{label}-{mode}"
            # Java deletes in place. Work exclusively on a disposable clone.
            in_place = label == "java" and mode == "delete"
            world = copytree(source, output) if in_place else source
            target = [] if in_place else ["--output-world", output]
            run(*command, "-m", mode, "-w", world, "--selection", scope, *target,
                "--process-threads", "1", "--write-threads", "1")
            assert snapshot(source) == before and scope.read_bytes() == body
            for layer in ("region", "entities", "poi"):
                for name in names:
                    path = Path(layer) / name
                    prior = list(records(source / path)) if (source / path).exists() else []
                    expected = [row for row in prior if (row[0] == 1) == (mode == "export")]
                    actual = list(records(output / path)) if (output / path).exists() else []
                    assert actual == expected, (label, mode, path, len(actual), len(expected))
            print(label, mode, "preserved records and timestamps at positions without terrain")


def check_border_copy(exe, root):
    """A single trim must not consume the next border as regions are written."""
    source = root / "border"
    run(exe, "-m", "fixture", "--side", "3", "-o", source)
    # Leave one region out and make holes along both seams and corners.
    (source / "region" / "r.1.0.mca").rename(root / "outside.mca")
    names = sorted(p.name for p in (source / "region").glob("*.mca"))
    assert len(names) == 8
    sidecars(source, names)
    layers = ("region", "entities", "poi")
    slots = {(x, z) for x in range(-32, 64) for z in range(-32, 64)
             if (x // 32, z // 32) != (1, 0)}
    holes = {
        (-1, -1), (-1, 0), (-1, 21), (-1, 32),
        (0, -1), (0, 0), (0, 31), (0, 32),
        (9, -1), (9, 31), (9, 32), (31, 0),
        (31, 21), (31, 31), (32, -1), (32, 32),
    }
    for x, z in holes:
        for layer in layers:
            with (source / layer / f"r.{x // 32}.{z // 32}.mca").open("r+b") as file:
                file.seek(4 * ((z % 32) * 32 + x % 32))
                file.write(bytes(4))
    before = snapshot(source)
    # The literal namespaced status is essential to this regression.
    assert parse(next(records(source / REGION))[2])["Status"] == "minecraft:full"
    occupied = slots - holes
    border = {(x, z) for x, z in occupied if any(
        (x + dx, z + dz) not in occupied for dx in (-1, 0, 1) for dz in (-1, 0, 1))}
    assert (len(occupied), len(holes), len(border)) == (8176, 16, 504)
    for threads in ("1", "4"):
        args = [exe, "-w", source, "--process-threads", threads, "--write-threads", "1"]
        for tag, query, expected in [
            ("all", "Border > 0", border | holes),
            ("missing", "Border = 9", holes),
            ("edge", "Border > 0 AND Border < 9", border),
        ]:
            output = root / f"border-{threads}-{tag}.csv"
            run(*args, "-m", "select", "-q", query, "-o", output)
            assert coordinates(output) == expected, (threads, query)
        out = root / f"trimmed-{threads}"
        run(*args, "-m", "delete", "-q", "Border > 0", "-o", out)
        for layer in layers:
            assert sorted(p.name for p in (out / layer).glob("*.mca")) == names
            assert not any((out / layer).glob("*.mcc"))
            kept = 0
            for name in names:
                _, rx, rz, _ = name.split(".")
                original = records(source / layer / name)
                survivors = [(i, stamp, raw) for i, stamp, raw in original
                             if (int(rx) * 32 + i % 32, int(rz) * 32 + i // 32) not in border]
                assert list(records(out / layer / name)) == survivors, (threads, layer, name)
                kept += len(survivors)
            assert kept == len(occupied) - len(border)
        assert snapshot(source) == before
        print(f"Border trim (threads={threads}) preserved {kept:,} records in each layer")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        check_csv_deletion(args.exe.resolve(strict=True), root)
        check_unpopulated_selection(args.exe.resolve(strict=True), args.jar.resolve(strict=True), root)
        check_border_copy(args.exe.resolve(strict=True), root)
        base = root / "world"
        base.mkdir()
        x, z = 3, 7
        scope = root / "scope.csv"
        scope.write_text(f"0;0;{x};{z}\n", encoding="ascii")
        combined = {
            "region": {"xPos": nbt.Int(x), "zPos": nbt.Int(z),
                       "Status": nbt.String("minecraft:full"), "InhabitedTime": nbt.Long(480)},
            "entities": {"Position": nbt.IntArray([x, z]), "Entities": nbt.List([nbt.Compound({"id": nbt.String("minecraft:pig")})])},
            "poi": {"Sections": nbt.Compound({"3": nbt.Compound({"Valid": nbt.Byte(1)})})},
        }
        source = ["--world", base]
        before = {}
        for layer, fields in combined.items():
            folder = root / ("input " + layer)
            folder.mkdir()
            payload = io.BytesIO()
            sample = nbt.Compound(strings=nbt.List[nbt.String](), ids=nbt.List[nbt.IntArray]())
            nbt.File({"DataVersion": nbt.Int(3465), **fields, "extra": nbt.List([sample])},
                     root_name=layer).write(payload)
            data = fixture(payload.getvalue(), x, z)
            (folder / REGION.name).write_bytes(data)
            before[folder / REGION.name] = data
            source.extend(["--" + layer, folder])
        script = root / "three layers.groovy"
        script.write_text("""import net.querz.mcaselector.io.mca.ChunkData;
void before() {}
void apply(ChunkData data) {
    data.region().getData().putLong("InhabitedTime", data.region().getData().getLong("InhabitedTime") + data.entities().getData().getInt("DataVersion"));
    data.entities().getData().putLong("ticks", data.region().getData().getLong("InhabitedTime"));
    data.poi().getData().putLong("ticks", data.entities().getData().getLong("ticks") + 1);
}
void after() {}
""", encoding="utf-8")
        for label, cmd in (("java", ["java", "-jar", args.jar.resolve()]), ("rust", [args.exe.resolve()])):
            selected = root / (label + ".csv")
            query = "InhabitedTime = 480 AND #Entities = 1"
            run(*cmd, "-m", "select", *source, "--query", query, "--output", selected, "--process-threads", "1")
            assert selected.read_text().splitlines() == scope.read_text().splitlines(), label
            targets = []
            for layer in combined:
                targets.extend(["--output-" + layer, root / (label + " " + layer)])
            run(*cmd, "-m", "export", *source, "--selection", selected, "--output-world", root / label,
                *targets, "--process-threads", "1", "--write-threads", "1")
            for layer in combined:
                out = root / (label + " " + layer) / REGION.name
                src = root / ("input " + layer) / REGION.name
                assert list(records(out)) == list(records(src)), (layer, label)
                assert out.read_bytes() == before[src], (layer, label)
            check_change(label, cmd, root, source, before, selected, "script", ["--script", script],
                         {"region": 3945, "entities": 3945, "poi": 3946})
            # The inline script must observe the earlier field, and later fields
            # must see its writes. Each layer has a distinct expected result.
            body = ('region.putLong("InhabitedTime", region.getLong("InhabitedTime") + entities.getInt("DataVersion"));'
                    'entities.putLong("ticks", region.getLong("InhabitedTime"));'
                    'poi.putLong("ticks", entities.getLong("ticks") + 1);')
            fields = 'InhabitedTime=900,Custom="' + body.replace('"', r'\"') + '",InhabitedTime=42'
            check_change(label, cmd, root, source, before, selected, "inline change", ["--fields", fields],
                         {"region": 42, "entities": 4365, "poi": 4366})
        print("Java and Rust matched the entity query and exactly preserved all three split region files.")


if __name__ == "__main__":
    main()
