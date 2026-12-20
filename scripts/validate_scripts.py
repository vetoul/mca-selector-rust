"""Verify native scripts against MCA Selector 2.9 and an independent NBT reader.

The fixture and all changed copies live in a temporary folder. Install
nbtlib 2.0.4 and NumPy first. Omit the optional JAR to test Rust alone.
"""
import argparse
from pathlib import Path
import shutil
import subprocess
import tempfile

import nbtlib

from validate_anvil import REGION, parse, records


def run(*args):
    result = subprocess.run(args, capture_output=True, timeout=90)
    if result.returncode:
        raise RuntimeError((args, result.stdout[-600:], result.stderr[-600:]))


def canonical(tag):
    if isinstance(tag, dict):
        return type(tag), {key: canonical(child) for key, child in tag.items()}
    if isinstance(tag, list):
        return type(tag), [canonical(child) for child in tag]
    if hasattr(tag, "tobytes"):
        return type(tag), tag.tobytes()
    return type(tag), tag


def rows(path):
    lines = path.read_text(encoding="utf-8").splitlines()
    assert len(set(lines)) == len(lines)
    if lines == ["0;0"]:
        return set(range(1024))
    result = set()
    for line in lines:
        rx, rz, x, z = map(int, line.split(";"))
        assert (rx, rz) == (0, 0) and 0 <= x < 32 and 0 <= z < 32
        result.add(x + 32 * z)
    return result


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path, nargs="?")
    args = parser.parse_args()
    rust = [args.exe.resolve()]
    tools = [rust]
    if args.jar:
        tools.append(["java", "-jar", args.jar.resolve()])
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        src = root / "hills"
        run(*rust, "-m", "fixture", "--terrain", "--side", "1", "-o", src)
        original = (src / REGION).read_bytes()
        all_ = set(range(1024))
        even = set(range(0, 1024, 2))
        low = {i for i, _, raw in records(src / REGION) if parse(raw)["InhabitedTime"] < 1200}
        assert len(low) == 85
        cases = [
            ('region.getInt("DataVersion") == 3465', all_),
            ('region.getLong("InhabitedTime") < 1200', low),
            ('region.getList("sections").size() >= 1', all_),
            ('region.getInt("xPos") % 2 == 0', even),
            ('region.getInt("xPos") % 2 == 0', all_ - even),
            ('region.getList("sections").get(0).getCompound("biomes").getList("palette").size() > 0', all_),
        ]
        imports = "import net.querz.mcaselector.io.mca.ChunkData;\nimport net.querz.nbt.*;\n"
        script = root / "short visits.groovy"
        script.write_text(imports + """void before() {}
boolean filter(ChunkData data) {
    return data.region().getData().getLong("InhabitedTime") < 1200;
}
void after() {}
""", encoding="utf-8")
        change = root / "update.groovy"
        change.write_text(imports + """void before() {}
void apply(ChunkData data) {
    data.region().getData().putLong("InhabitedTime", 12345);
}
void after() {}
""", encoding="utf-8")
        for index, cmd in enumerate(tools):
            label = "Java" if index else "Rust"
            select = [*cmd, "-m", "select", "-w", src, "--process-threads", "1"]
            for i, (expression, expected) in enumerate(cases):
                path = root / f"{label}-{i}.csv"
                op = "!=" if i == 4 else "="
                query = f'Custom {op} "return ' + expression.replace('"', r'\"') + '"'
                run(*select, "-q", query, "-o", path)
                assert rows(path) == expected, (label, expression)
            scope = root / f"{label}-low.csv"
            run(*select, "--script", script, "-o", scope)
            assert rows(scope) == low, label
            print(f"{label} matched six inline queries and selected {len(low)} chunks by file", flush=True)
            dst = root / f"{label}-out"
            if index:
                shutil.copytree(src, dst)
                output = ["-w", dst]
            else:
                output = ["-w", src, "-o", dst]
            run(*cmd, "-m", "change", *output, "-s", scope, "--script", change, "--process-threads", "1")
            seen = set()
            reencoded = 0
            for before, after in zip(records(src / REGION), records(dst / REGION), strict=True):
                i = before[0]
                seen.add(i)
                assert i == after[0]
                if not index:
                    assert before[1] == after[1]
                if i not in low:
                    if index and before[2] != after[2]:
                        reencoded += 1
                        assert canonical(parse(before[2])) == canonical(parse(after[2])), (i, "unexpected NBT edit")
                    else:
                        assert before[2] == after[2]
                    continue
                old, new = parse(before[2]), parse(after[2])
                assert type(new["InhabitedTime"]) is nbtlib.Long
                assert new.pop("InhabitedTime") == 12345
                old.pop("InhabitedTime")
                assert canonical(old) == canonical(new), (label, i)
            assert seen == all_
            print(f"{label} typed changes verified for {len(seen)} chunks, {reencoded} unselected payloads re-encoded", flush=True)
        script.write_text(imports + """int get(ChunkData data) {
    return data.region().getData().getInt("DataVersion");
}
""", encoding="utf-8")
        image = [*rust, "-m", "image", "-w", src, "--overlay-min-value", "0", "--overlay-max-value", "5000"]
        output, reference = root / "overlay.png", root / "reference.png"
        run(*image, "--overlay-type", "Script", "--overlay-script", script, "-o", output)
        run(*image, "--overlay-type", "DataVersion", "-o", reference)
        assert output.read_bytes() == reference.read_bytes()
        assert original == (src / REGION).read_bytes()
        print("Scripted overlay is byte-identical to the DataVersion PNG. Original region unchanged.")


if __name__ == "__main__":
    main()
