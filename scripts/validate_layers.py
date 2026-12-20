"""Compare external terrain, POI and entity layers against the 2.9 CLI.
Uses temporary Anvil files only. Requires Python 3.10+, NumPy and nbtlib.
"""
import argparse
import io
from pathlib import Path
import tempfile

import nbtlib as nbt

from validate_anvil import REGION, records
from validate_scripts import run
from validate_versions import fixture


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
            nbt.File({"DataVersion": nbt.Int(3465), **fields}).write(payload)
            data = fixture(payload.getvalue(), x, z)
            (folder / REGION.name).write_bytes(data)
            before[folder / REGION.name] = data
            source.extend(["--" + layer, folder])
        for label, cmd in (("rust", [args.exe.resolve()]), ("java", ["java", "-jar", args.jar.resolve()])):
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
            assert all(file.read_bytes() == data for file, data in before.items())
        print("Java and Rust matched the entity query and exactly preserved all three split region files.")


if __name__ == "__main__":
    main()
