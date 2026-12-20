"""Compare supported NBT accessors against unmodified Java 2.9 on generated chunks."""
from pathlib import Path
import argparse
import shutil
import tempfile

import nbtlib
from validate_anvil import REGION, parse, records
from validate_scripts import canonical, run, rows

# The first two probes use the palette lookup from the upstream custom filter
# tutorial. The fixture has one section with a plains palette.
CASES = {
    "palette": """
        var root = data.region().getData();
        var palette = root.getList("sections").get(0).getCompound("biomes").getList("palette");
        return palette.contains(new StringTag("minecraft:plains")) && root.getInt("xPos") % 2 == 0;
    """,
    "typed": """
        def root = data.region().getData();
        def biomes = root.getListTag("sections").getCompound(0).getCompound("biomes");
        return biomes.getList("palette").contains(StringTag.valueOf("minecraft:plains"))
            && root.getLongTag("InhabitedTime").asLong() == root.getLong("InhabitedTime")
            && root.getIntTag("InhabitedTime") == null
            && root.getStringTag("Status").getValue() == "minecraft:full"
            && root.getNumberTag("xPos").asByte() % 2 == 0;
    """,
    "fallbacks": """
        var root = data.region().getData();
        return root.getIntOrDefault("Missing", 123) == 123
            && root.getStringOrDefault("DataVersion", "absent") == "absent"
            && root.getIntOrDefault("Status", 77) == 77
            && root.getBooleanOrDefault("missing", true)
            && root.getLongOrDefault("InhabitedTime", -1) >= 0
            && root.getIntOrDefault("xPos", -1) % 2 == 0;
    """,
    "types": """
        def root = data.region().getData();
        return root.containsNumber("DataVersion") && !root.containsNumber("Status")
            && root.contains("InhabitedTime", Tag.Type.LONG)
            && root.get("Status").getType() == Tag.Type.STRING
            && root.getNumberTag("DataVersion").getType().id == 3
            && root.get("InhabitedTime").getType().isNumber
            && root.getInt("xPos") % 2 == 0;
    """,
    "conversion": """
        def root = data.region().getData();
        return root.getByte("DataVersion") == -119
            && root.getLongTag("InhabitedTime").asShort() == root.getShort("InhabitedTime")
            && root.containsValue(StringTag.valueOf("minecraft:full"))
            && root.getInt("xPos") % 2 == 0;
    """,
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("jar", type=Path)
    args = parser.parse_args()
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    rust = [args.exe.resolve()]
    java = ["java", "-jar", args.jar.resolve()]
    with tempfile.TemporaryDirectory() as work:
        root = Path(work)
        src = root / "source"
        run(*rust, "-m", "fixture", "--side", "1", "-o", src)
        original = (src / REGION).read_bytes()
        expected = set(range(0, 1024, 2))
        for name, body in CASES.items():
            path = root / f"{name}.groovy"
            path.write_text(
                "import net.querz.mcaselector.io.mca.ChunkData;\n"
                "import net.querz.nbt.*;\n"
                "void before() {}\n"
                "boolean filter(ChunkData data) {\n" + body + "\n}\n"
                "void after() {}\n", encoding="utf-8",
            )
            for label, tool in [("Java", java), ("Rust", rust)]:
                out = root / f"{name}-{label}.csv"
                run(*tool, "-m", "select", "-w", src, "--script", path,
                    "--process-threads", "1", "-o", out)
                assert rows(out) == expected, (name, label, len(rows(out)))
                print(f"{label} {name} matched all 512 expected chunks", flush=True)

        script = root / "tags.groovy"
        script.write_text("""import net.querz.mcaselector.io.mca.ChunkData;
import net.querz.nbt.*;
void before() {}
void apply(ChunkData data) {
    var root = data.region().getData();
    root.put("backup", root.getLongTag("InhabitedTime"));
    root.put("note", StringTag.valueOf("var example = null"));
    root.putInt("counter", root.getIntOrDefault("counter", 0) + 1);
    root.putLong("InhabitedTime", root.getLong("InhabitedTime") + 100);
}
void after() {}
""", encoding="utf-8")
        for label, tool in [("Java", java), ("Rust", rust)]:
            dst = root / f"edited-{label}"
            if label == "Java":
                shutil.copytree(src, dst)
                args = ["-w", dst]
            else:
                args = ["-w", src, "-o", dst]
            run(*tool, "-m", "change", *args, "--script", script,
                "-s", root / "typed-Rust.csv", "--process-threads", "1")
            seen = set()
            for old, new in zip(records(src / REGION), records(dst / REGION), strict=True):
                slot, stamp, raw = old
                assert slot == new[0]
                seen.add(slot)
                tag = parse(raw)
                if slot in expected:
                    tag["backup"] = tag["InhabitedTime"]
                    tag["InhabitedTime"] = nbtlib.Long(int(tag["backup"]) + 100)
                    tag["counter"] = nbtlib.Int(1)
                    tag["note"] = nbtlib.String("var example = null")
                elif label == "Rust":
                    assert raw == new[2]
                if label == "Rust":
                    assert stamp == new[1]
                assert canonical(tag) == canonical(parse(new[2])), (label, slot)
            assert seen == set(range(1024))
            assert (src / REGION).read_bytes() == original
            print(f"{label} preserved the expected tag types and values in all 1,024 chunks")


if __name__ == "__main__":
    main()
