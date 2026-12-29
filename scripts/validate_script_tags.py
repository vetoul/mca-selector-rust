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


def check_arrays(root, source, rust, java, jar):
    from palette_fixture import write_region

    def chunks():
        for slot, stamp, raw in records(source / REGION):
            tag = parse(raw)
            tag["bytes"] = nbtlib.ByteArray([-128, slot % 127, 127])
            tag["ids"] = nbtlib.IntArray([-2147483648, slot, 2147483647])
            tag["words"] = nbtlib.LongArray([-(1 << 63), slot, (1 << 63) - 1])
            tag["nested"] = nbtlib.List([nbtlib.LongArray([slot, -1])])
            yield slot, stamp, tag

    world = root / "arrays"
    (world / REGION).parent.mkdir(parents=True)
    write_region(world / REGION, 0, 0, chunks())
    initial = (world / REGION).read_bytes()
    selected = set(range(0, 1024, 2))
    query = root / "arrays-filter.groovy"
    change = root / "arrays-change.groovy"
    header = """import net.querz.mcaselector.io.mca.ChunkData
void before() {}
void after() {}
"""
    query.write_text(header + """boolean filter(ChunkData data) {
    var root = data.region().getData();
    var ids = root.getIntArray("ids");
    var words = root.getLongArrayTag("words").getValue();
    var sections = root.getListOrDefault("sections", null);
    var section = sections.getCompoundOrDefault(0, null);
    return ids.length == 3 && ids[0] < 0 && ids[1] % 2 == 0 && ids[2] == 2147483647
        && root.getByteArrayOrDefault("ids",root.getByteArray("bytes"))[0] == -128
        && root.getIntArrayOrDefault("missing",ids)[1] == ids[1]
        && root.getLongArrayOrDefault("words",null)[1] == ids[1]
        && words[0] < 0 && words[2] > 2147483647
        && section.getCompoundTag("biomes") != null
        && root.getCompoundOrDefault("bytes",section).getByte("Y") == 3
        && sections.getListOrDefault(0,null) == null
        && sections.getCompoundOrDefault(-1,null) == null
        && root.getList("nested").getLongArray(0)[0] == ids[1]
        && root.getList("nested").getLongArrayOrDefault(1,null) == null;
}
""", encoding="utf8")
    change.write_text(header + """void apply(ChunkData data) {
    var root = data.region().getData();
    var bytes = root.getByteArray("bytes");
    var ids = root.getIntArrayTag("ids").getValue();
    var words = root.getLongArray("words");
    var nested = root.getList("nested").getLongArray(0);
    bytes[1] = -127;
    ids[0] = ids[1] + 100;
    words[1] = words[2];
    nested[1] = -45;
    root.putByteArray("savedBytes", bytes);
    root.putIntArray("savedIds", ids);
    root.putLongArray("savedWords", words);
}
""", encoding="utf8")
    for label, tool in [("Java", java), ("Rust", rust), ("Trusted", [*rust, "--trusted-groovy-jar", jar])]:
        out = root / f"arrays-{label}.csv"
        run(*tool, "-m", "select", "-w", world, "--script", query, "--process-threads", "1", "-o", out)
        assert rows(out) == selected, (label, len(rows(out)))
        dst = root / f"array-edits-{label}"
        if label == "Java":
            shutil.copytree(world, dst)
            options = ["-w", dst]
        else:
            options = ["-w", world, "-o", dst]
        run(*tool, "-m", "change", *options, "--script", change, "-s", out, "--process-threads", "1")
        seen = set()
        for old, new in zip(records(world / REGION), records(dst / REGION), strict=True):
            slot, stamp, raw = old
            assert slot == new[0] and slot not in seen
            seen.add(slot)
            expected = parse(raw)
            if slot in selected:
                expected["bytes"] = expected["savedBytes"] = nbtlib.ByteArray([-128, -127, 127])
                expected["ids"] = expected["savedIds"] = nbtlib.IntArray([slot + 100, slot, 2147483647])
                expected["words"] = expected["savedWords"] = nbtlib.LongArray([-(1 << 63), (1 << 63) - 1, (1 << 63) - 1])
                expected["nested"] = nbtlib.List([nbtlib.LongArray([slot, -45])])
            elif label != "Java":
                assert raw == new[2]
            if label != "Java":
                assert stamp == new[1]
            assert canonical(expected) == canonical(parse(new[2])), (label, slot)
        assert seen == set(range(1024))
        assert (world / REGION).read_bytes() == initial
        print(f"{label} verified 512 array edits, 512 controls and unchanged source bytes")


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
        check_arrays(root, src, rust, java, args.jar.resolve())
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
