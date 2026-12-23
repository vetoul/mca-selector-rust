"""Compare external terrain, POI and entity layers against the 2.9 CLI.
Uses temporary Anvil files only. Requires Python 3.10+, NumPy and nbtlib.
"""
import argparse
import io
from pathlib import Path
import tempfile

import nbtlib as nbt

from validate_anvil import REGION, parse, records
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


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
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
