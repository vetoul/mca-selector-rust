"""Check historical block replacements through Minecraft's chunk upgrade and second save."""

import argparse
from hashlib import sha256
import json
from pathlib import Path
import shutil
from tempfile import TemporaryDirectory

from validate_anvil import REGION
from validate_legacy_states import checked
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
        for i, (version, name, initial, key, value) in enumerate(tests):
            case = root / "placements" / str(i)
            check_edit(case, args.exe.resolve(), version, name, initial, key, value)
            pos = (2, 5, 3)
            before, after = upgraded(name, initial), upgraded(name, initial | {key: value})
            write_states(case, {pos: before}, {pos: after})
            normalized += before == after
            for folder in ("input", "edited"):
                path = case / folder / REGION
                files[path] = sha256(path.read_bytes()).digest()
        assert normalized == 12
        log = run_client(root, [str(Path(java).resolve()), "-Xmx2g", "-Djava.awt.headless=true",
                                "-cp", cp, helper, "--upgrade-placements", str(len(tests))])
        assert f"Minecraft reopened {len(tests)} placement edits" in log
        assert f"Upgrades normalized {normalized} edits" in log
        assert all(sha256(p.read_bytes()).digest() == h for p, h in files.items())
        print(f"{args.version} verified {len(files)} unmodified input and output files")


if __name__ == "__main__":
    main()
