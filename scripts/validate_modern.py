"""Check modern region files on private temporary copies with the Java LZ4 decoder."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile

import nbtlib as nbt
import numpy as np

from validate_anvil import REGION, parse, records, states
from validate_scripts import canonical, rows, run
from validate_versions import render

# LeafCraftDev/LeafAnvil, api/anvil-api/src/test/resources/anvil/real
# 55dbf574340280abb3f901d7baebf7fef7859bfe. Files stay outside this repository.
CASES = {
    "1_20_R1": ("17e4d544c4ff2605ce8cd065e402222bbcb9cad6", 3465, 23876),
    "1_21_R1": ("5615cf332b2c5b1a03083e2d98a07eec3f614b9d", 4671, 20010),
    "26_1_R1": ("8a17613b39fe7ba7c0820684475be357cfc3c2a4", 4788, 22404),
    "26_3_R1": ("b8fd5b5bfcd3e4a88e7f8a4fea71c0b99deafd79", 5023, 27893),
}


def decode(raw, jar):
    if raw[4] == 2:
        return parse(raw)
    assert raw[4] == 4
    java = ["java", "-cp", jar, Path(__file__).with_name("Lz4Oracle.java")]
    data = subprocess.check_output(java, input=raw[5:], timeout=30)
    return nbt.File.parse(io.BytesIO(data))


def verify_blocks(before, after, count):
    """Compare every state and property, including compact string palettes."""
    changed = 0
    for old, new in zip(before["sections"], after["sections"], strict=True):
        assert old["Y"] == new["Y"]
        assert ("block_states" in old) == ("block_states" in new)
        if "block_states" not in old:
            continue
        expected = states(old)
        for encoded in set(expected):
            state = json.loads(encoded)
            key = None if isinstance(state, str) else next(k for k in ("Name", "id", "") if k in state)
            name = state if key is None else state[key]
            if name in ("minecraft:stone", "minecraft:deepslate"):
                mask = expected == encoded
                changed += int(mask.sum())
                target = "minecraft:gold_block"
                if key is not None:
                    target = {"Name" if key == "Name" else "": target}
                expected[mask] = json.dumps(target)
        assert np.array_equal(expected, states(new)), old["Y"]
    assert changed == count, changed


def check(root, version, count, rust, jar, java):
    src = root / "world"
    codec = 4 if version == 5023 else 2
    original = list(records(src / REGION, codec))
    assert [row[0] for row in original] == ([0, 2, 4] if codec == 4 else [0])
    before = decode(original[0][2], jar)
    assert before["DataVersion"] == version and before["xPos"] == before["zPos"] == 0
    scope = root / "first.csv"
    scope.write_text("0;0;0;0\n", encoding="ascii")

    def edit(folder, fields):
        output = root / folder
        run(*rust, "-m", "change", "-w", src, "-s", scope, "-o", output, "--fields", fields)
        result = list(records(output / REGION, codec))
        assert result[1:] == original[1:] and result[0][:2] == original[0][:2]
        return result[0][2]

    # Repair all stages, including the two partially generated LZ4 records.
    heights = root / "heights"
    run(*rust, "-m", "change", "-w", src, "-o", heights, "--fields", "FixHeightmaps=1")
    assert list(records(heights / REGION, codec)) == original
    updated = decode(edit("time", "InhabitedTime=424242"), jar)
    expected = nbt.File(before)
    expected["InhabitedTime"] = nbt.Long(424242)
    assert canonical(updated) == canonical(expected)
    out = root / "match.csv"
    query = f"DataVersion = {version} AND InhabitedTime = 424242 AND Palette contains stone"
    run(*rust, "-m", "select", "-w", root / "time", "-q", query, "-o", out)
    assert rows(out) == {0}
    value = subprocess.check_output([*rust, "-m", "sum", "-w", src, "-s", scope,
                                     "--overlay-type", "#Blocks", "--overlay-data", "stone,deepslate"],
                                    text=True, timeout=60)
    assert int(value) == count, value
    replace = 'ReplaceBlocks="stone=gold_block,deepslate=gold_block"'
    verify_blocks(before, decode(edit("gold", replace), jar), count)
    if codec == 4:
        # The original terrain has two generation snapshots that differ
        # from the live heights. Solid-to-solid edits must preserve all six.
        scope2 = root / "terrain.csv"
        scope2.write_text("0;0;2;0\n", encoding="ascii")
        dest = root / "terrain"
        run(*rust, "-m", "change", "-w", src, "-s", scope2, "-o", dest, "--fields", replace)
        first, edited, last = records(dest / REGION, codec)
        assert first == original[0] and last == original[2] and edited[:2] == original[1][:2]
        prior = decode(original[1][2], jar)
        after = decode(edited[2], jar)
        assert prior["Status"] == after["Status"] == "minecraft:terrain"
        assert len(prior["Heightmaps"]) == 6
        assert canonical(prior["Heightmaps"]) == canonical(after["Heightmaps"])
        verify_blocks(prior, after, 36732)
        print("Verified six terrain heightmaps after 36,732 additional replacements")
    image = render(rust, "rust", src, scope)
    if java:
        assert np.array_equal(image, render(java, "java", src, scope)), "Java pixels differ"
    print(f"DataVersion {version} verified tags, codec {codec}, {count:,} replacements and terrain")


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("fixtures", type=Path)
    parser.add_argument("jar", type=Path, help="MCA Selector 2.9 with lz4-java")
    parser.add_argument("--javafx", help="JavaFX module path for optional pixel comparisons")
    args = parser.parse_args()
    rust = [args.exe.resolve()]
    jar = args.jar.resolve()
    java = []
    if args.javafx:
        java = ["java", "--module-path", args.javafx, "--add-modules", "javafx.controls,javafx.swing",
                "-jar", jar]
    for folder, (blob, version, count) in CASES.items():
        path = args.fixtures / folder / "r.0.0.mca"
        if not path.is_file():
            path = args.fixtures / folder / REGION
        data = path.read_bytes()
        assert hashlib.sha1(f"blob {len(data)}\0".encode() + data).hexdigest() == blob, path
        with tempfile.TemporaryDirectory() as tmp:
            os.environ.update(APPDATA=tmp, LOCALAPPDATA=tmp)
            root = Path(tmp)
            src = root / "world"
            run(*rust, "-m", "fixture", "--side", "1", "-o", src)
            (src / REGION).write_bytes(data)
            check(root, version, count, rust, jar, java)
            assert data == (src / REGION).read_bytes() == path.read_bytes()


if __name__ == "__main__":
    main()
