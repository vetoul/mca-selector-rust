"""Check historical block replacements through Minecraft's chunk upgrade and second save."""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory

from validate_anvil import REGION
from validate_legacy_states import checked, make_region
from validate_scripts import run
from validate_property_versions import PAIRS, REGISTRIES, check_edit, differences
from validate_vanilla import DATA_VERSIONS, classpath, run_client, write_states


def cases(data, current):
    for left, right in PAIRS:
        for block, key, value in differences(data[left], data[right]):
            for tag in (left, right):
                version = REGISTRIES[tag][0]
                fields, defaults = data[tag][block]
                if version <= current and value in fields.get(key, []):
                    other = next(option for option in fields[key] if option != value)
                    yield version, block, defaults | {key: other}, key, value

    # Try every distinct level transition in both layouts. Modern cauldrons
    # with level zero are represented by the empty cauldron ID instead.
    for version, name, low in [(1631, "cauldron", 0), (2586, "cauldron", 0),
                               (2681, "water_cauldron", 1), (2682, "powder_snow_cauldron", 1)]:
        for before in range(low, 4):
            for after in range(low, 4):
                if before != after:
                    yield version, name, {"level": str(before)}, "level", str(after)


def upgraded(name, initial):
    """Expected 26.3 and 26.4 states, including properties discarded on upgrade."""
    props = dict(initial)
    if name == "cauldron":
        if props["level"] == "0":
            props.clear()
        else:
            name = "water_cauldron"
    elif name == "jigsaw" and "facing" in props:
        facing = props.pop("facing")
        props["orientation"] = {"up": "up_north", "down": "down_south"}.get(facing, facing + "_up")
    elif name == "chain":
        name = "iron_chain"
    elif name == "creaking_heart":
        props.pop("creaking", None)
        active = props.pop("active", "false")
        props.setdefault("creaking_heart_state", "awake" if active == "true" else "uprooted")
        props.setdefault("natural", "false")
    elif name == "torchflower_crop" and props["age"] == "2":
        props["age"] = "0"
    elif name == "amethyst_cluster" or name.endswith("_amethyst_bud"):
        props.pop("lit")
    return "minecraft:" + name, props


def numeric_aliases():
    """Source ID and metadata, editor rule, upgraded input and expected output."""
    for block, meta, kind in [(44, 0, "bottom"), (44, 8, "top"), (43, 0, "double")]:
        slab = "minecraft:smooth_stone_slab", {"type": kind}
        quartz = "minecraft:quartz_slab", {"type": kind}
        yield block, meta, "smooth_stone_slab=quartz_slab", slab, quartz
        # The older top-only source explicitly requests a new placement.
        reverse = ("quartz_slab_top={Name:smooth_stone_slab,Properties:{type:top}}"
                   if kind == "top" else "quartz_slab=smooth_stone_slab")
        yield block, meta + 7, reverse, quartz, slab
    empty = "minecraft:cauldron", {}
    for level in (1, 2, 3):
        filled = "minecraft:water_cauldron", {"level": str(level)}
        yield 118, level, "water_cauldron=cauldron", filled, empty
        fill = "cauldron=water_cauldron" if level == 1 else (
            f"cauldron={{Name:water_cauldron,Properties:{{level:'{level}'}}}}")
        yield 118, 0, fill, empty, filled


def main():
    if not __debug__:
        raise RuntimeError("Run with assertions enabled")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("registries", type=Path)
    parser.add_argument("minecraft", type=Path)
    parser.add_argument("--version", choices=DATA_VERSIONS, default="26.4.1")
    parser.add_argument("--java", default="java")
    args = parser.parse_args()
    java = shutil.which(args.java)
    if java is None:
        parser.error("Set --java to the Java executable in a JDK 25 installation")
    cp = classpath(args.minecraft, args.version)
    helper = Path(__file__).resolve().with_name("VanillaCheck.java")
    data = {tag: json.loads(checked(args.registries / f"{tag}.json", blob))
            for tag, (_, blob) in REGISTRIES.items()}
    tests = list(cases(data, DATA_VERSIONS[args.version]))
    assert len(tests) == (120 if args.version == "26.3" else 122)
    with TemporaryDirectory(prefix="mca-upgrades-") as tmp:
        root = Path(tmp)
        normalized = 0
        files = {}
        aliases = list(numeric_aliases())
        assert len(aliases) == 12
        total = len(tests) + len(aliases)
        for i, (version, name, initial, key, value) in enumerate(tests):
            case = root / "placements" / str(i)
            check_edit(case, args.exe.resolve(), version, name, initial, key, value)
            pos = (2, 5, 3)
            before, after = upgraded(name, initial), upgraded(name, initial | {key: value})
            write_states(case, {pos: before}, {pos: after})
            normalized += before == after
        for i, (block, meta, rule, before, after) in enumerate(aliases, len(tests)):
            case = root / "placements" / str(i)
            source = case / "input" / REGION
            source.parent.mkdir(parents=True)
            data = make_region([block * 16 + meta])
            source.write_bytes(data)
            run(args.exe.resolve(), "-m", "change", "-w", case / "input", "-o", case / "edited",
                "--fields", f'ReplaceBlocks="{rule}"')
            assert source.read_bytes() == data
            pos = (2, 53, 3)  # make_region writes section 3.
            write_states(case, {pos: before}, {pos: after})
        for i in range(total):
            for folder in ("input", "edited"):
                path = root / "placements" / str(i) / folder / REGION
                files[path] = sha256(path.read_bytes()).digest()
        assert normalized == 12
        log = run_client(root, [str(Path(java).resolve()), "-Xmx2g", "-Djava.awt.headless=true",
                                "-cp", cp, helper, "--upgrade-placements", str(total)])
        assert f"Minecraft reopened {total} placement edits" in log
        assert f"Upgrades normalized {normalized} edits" in log
        assert all(sha256(p.read_bytes()).digest() == h for p, h in files.items())
        print(f"{args.version} verified {len(files)} unmodified input and output files")


if __name__ == "__main__":
    main()
