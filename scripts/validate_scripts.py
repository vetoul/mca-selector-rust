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
        raise RuntimeError(
            f"{args[0]} exited with code {result.returncode} for arguments {args[1:]!r}\n"
            f"Last 600 bytes of stdout {result.stdout[-600:]!r}\n"
            f"Last 600 bytes of stderr {result.stderr[-600:]!r}"
        )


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


def check_locations(tools, root, imports, src):
    script = root / "chunk centers.groovy"
    script.write_text(imports + """import net.querz.mcaselector.util.point.Point2i;
boolean filter(ChunkData data) {
    Point2i chunk = data.location();
    def center = chunk.chunkToBlock().add(8);
    def delta = center.sub(new Point2i(-40, 24)).abs();
    return center.shiftRight(4).equals(chunk) && chunk.shiftLeft(4).add(8, 8) == center &&
        delta.getX() <= 64 && delta.getZ() <= 72 &&
        chunk.mul(3).div(3).mod(5).getX() < 0 &&
        chunk.and(31).equals(chunk.asRelativeChunk());
}
""", encoding="utf-8")
    # Java remainder keeps the dividend's sign. Only negative nonmultiples
    # of five match the last X condition.
    expected = {f"{x // 32};{z // 32};{x};{z}" for x in range(-32, 0) for z in range(-32, 32)
                if abs(16 * x + 48) <= 64 and abs(16 * z - 16) <= 72 and x % 5 != 0}
    for index, cmd in enumerate(tools):
        output = root / f"centers-{index}.csv"
        run(*cmd, "-m", "select", "-w", src, "--script", script, "-o", output, "--process-threads", "1")
        lines = output.read_text(encoding="utf-8").splitlines()
        assert len(lines) == len(expected) and set(lines) == expected, (cmd[0], lines[:4])
    print(f"Chunk centers selected {len(expected)} expected positions across the Z boundary")


SECTION_FILTER = """import net.querz.mcaselector.io.mca.ChunkData;
import net.querz.mcaselector.util.point.Point3i;
boolean filter(ChunkData data) {
    Point3i p = data.location().toPoint3i(-17).chunkToBlock().add(8, 0, 8);
    Point3i section = p.blockToSection();
    return section.getY() == -2 && section.sectionToBlock().getY() == -32 &&
        p.blockToChunk().getY() == -17 && section.toPoint2i().equals(data.location()) &&
        p.mod(3, 2.5, 5).getY() == -2 && p.div(2.5f).getY() == -6 &&
        p.div(2.5, 2, 3).getX() < 0 && p.getX() >= -120 &&
        data.location().mod(2.5).getZ() == 1;
}
"""


def section_matches(axis):
    # Negative Z has a nonpositive Java remainder. Doubling the positive
    # coordinates keeps the expected result independent of float rounding.
    return {(x, z) for x in axis if -8 <= x < 0 for z in axis if z >= 0 and (2 * z % 5) // 2 == 1}


def check_section_centers(tools, root, src):
    script = root / "section centers.groovy"
    script.write_text(SECTION_FILTER, encoding="utf-8")
    expected = {f"{x // 32};{z // 32};{x};{z}" for x, z in section_matches(range(-32, 32))}
    for index, cmd in enumerate(tools):
        output = root / f"section-centers-{index}.csv"
        run(*cmd, "-m", "select", "-w", src, "--script", script, "-o", output, "--process-threads", "1")
        lines = output.read_text(encoding="utf-8").splitlines()
        assert len(lines) == len(expected) and set(lines) == expected, (cmd[0], len(lines), lines[:4])
    print(f"Section coordinates selected {len(expected)} expected positions at Y=-17")


def check_region_hook(tools, root, imports):
    rust = tools[0]
    # matchesRegion is documented by upstream after 2.9. Use nbtlib to
    # check this case separately from that release's script comparisons.
    src, dst = root / "four", root / "gated"
    run(*rust, "-m", "fixture", "--side", "2", "-o", src)
    originals = {p.relative_to(src): p.read_bytes() for p in (src / "region").glob("*.mca")}
    assert len(originals) == 4
    check_locations(tools, root, imports, src)
    check_section_centers(tools, root, src)
    chosen = Path("region/r.-1.0.mca")
    hook = """
void before() {}
void after() {}
boolean matchesRegion(int x, int z) {
    return x < 0 && z >= 0;
}
"""
    pick = root / "by region.groovy"
    pick.write_text(imports + """boolean filter(ChunkData data) {
    return data.region().getData().getInt("xPos") % 2 == 0;
}
""" + hook, encoding="utf-8")
    csv = root / "by-region.csv"
    run(*rust, "-m", "select", "-w", src, "--filter-script", pick, "-o", csv)
    lines = csv.read_text(encoding="utf-8").splitlines()
    assert sorted(lines) == sorted(f"-1;0;{x};{z}" for x in range(-32, 0, 2) for z in range(32))

    change = root / "change by region.groovy"
    change.write_text(imports + """void apply(ChunkData data) {
    data.region().getData().putLong("InhabitedTime", 18000);
}
""" + hook, encoding="utf-8")
    run(*rust, "-m", "change", "-w", src, "--change-script", change, "-o", dst)
    assert {p.relative_to(dst) for p in (dst / "region").glob("*.mca")} == originals.keys()
    for name, original in originals.items():
        assert (src / name).read_bytes() == original
        if name != chosen:
            assert (dst / name).read_bytes() == original, name
    seen = set()
    for old, new in zip(records(src / chosen), records(dst / chosen), strict=True):
        assert old[:2] == new[:2]
        seen.add(new[0])
        expected = parse(old[2])
        expected["InhabitedTime"] = nbtlib.Long(18000)
        assert canonical(parse(new[2])) == canonical(expected)
    assert seen == set(range(1024))
    print("Region hooks selected 512 chunks, changed 1,024 and preserved three whole files")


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
        check_region_hook(tools, root, imports)
        script = root / "short visits.groovy"
        script.write_text(imports + """void before() {}
boolean filter(ChunkData data) {
    return !data.selected() && data.location().getX() == data.region().getData().getInt("xPos") && data.region().getData().getLong("InhabitedTime") < 1200;
}
void after() {}
""", encoding="utf-8")
        change = root / "update.groovy"
        change.write_text(imports + """void before() {}
void apply(ChunkData data) {
    if (data.selected() && data.location().getZ() == data.region().getData().getInt("zPos")) {
        data.region().getData().putLong("InhabitedTime", 12345);
        data.region().getData().putLong("Center", data.location().chunkToBlock().add(8).asLong());
        data.region().getData().putInt("LowerY", data.location().toPoint3i(-17).blockToSection().sectionToBlock().getY());
    }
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
                assert type(new["LowerY"]) is nbtlib.Int and new.pop("LowerY") == -32
                assert type(new["Center"]) is nbtlib.Long
                assert new.pop("Center") == ((16 * (i % 32) + 8) << 32) | (16 * (i // 32) + 8)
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
        # Compute the fixture's visit times from the coordinates alone. The
        # native overlay can skip building the NBT tree for this expression.
        script.write_text(imports + """int get(ChunkData data) {
    def p = data.location().toPoint3i(-17).chunkToBlock().blockToSection().mul(193, 1, 317);
    return (p.getX() + p.getZ()) % 12000;
}
""", encoding="utf-8")
        output, reference = root / "position.png", root / "visits.png"
        run(*image, "--overlay-type", "Script", "--overlay-script", script, "-o", output)
        run(*image, "--overlay-type", "InhabitedTime", "-o", reference)
        assert output.read_bytes() == reference.read_bytes()
        assert original == (src / REGION).read_bytes()
        print("Scripted overlays matched the DataVersion and InhabitedTime PNGs. Original region unchanged.")


if __name__ == "__main__":
    main()
