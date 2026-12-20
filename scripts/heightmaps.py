"""Rebuild the block classification table from Querz/MCA Selector 2.9 (MIT).
Run python scripts/heightmaps.py PATH_TO_MCASELECTOR_CHECKOUT.
Source commit 88884a9b41dc834189eb90a872388fb226d77985, see licenses/mca-selector.txt.
"""
import json
import sys
from pathlib import Path

# DataVersions at which the upstream Heightmap implementation changes tables.
VERSIONS = {
    1484: "18w19a",
    1901: "18w43a",
    2200: "19w34a",
    2504: "20w06a",
    2681: "20w45a",
    2834: "21w37a",
    3080: "22w11a",
    3207: "23w12a",
    3940: "24w18a",
    4536: "25w32a",
    4764: "26.1-snapshot-1",
    4883: "26.2-snapshot-1",
    4998: "26.3-snapshot-1",
    5003: "26.3-snapshot-4",
}


def generate(source):
    data = source / "src/main/resources/mapping"
    columns = []
    for release in VERSIONS.values():
        (path,) = data.glob(f"java_*/heightmaps_{release}.json")
        mapping = json.loads(path.read_text(encoding="utf8"))
        motion = set(mapping["motion_blocking"])
        # Some snapshot exports omit the leaf set.
        leaves = mapping.get("leaves", [n for n in motion if n.endswith("_leaves")])
        masks = {}
        for bit, blocks in enumerate([
            mapping["world_surface"], mapping["ocean_floor"], motion,
            motion.difference(leaves), mapping.get("light_blocking", []),
        ]):
            for block in blocks:
                masks[block] = masks.get(block, 0) | (1 << bit)
        # Some point releases share one table across the grass rename.
        # FastAnvil's 1.19.4 region uses grass with the short_grass table.
        for old, new in [("grass", "short_grass"), ("grass_path", "dirt_path")]:
            a, b = f"minecraft:{old}", f"minecraft:{new}"
            if a in masks or b in masks:
                masks.setdefault(a, masks.get(b))
                masks.setdefault(b, masks[a])
        columns.append(masks)

    rows = [" ".join(map(str, VERSIONS))]
    for name in sorted(set().union(*columns)):
        # One printable ASCII byte per version, decoded by subtracting 'A'.
        flags = "".join(chr(65 + col.get(name, 0)) for col in columns)
        rows.append(f"{name} {flags}")
    return "\n".join(rows) + "\n"


if __name__ == "__main__":
    out = Path(__file__).resolve().parents[1] / "rust/data/heightmaps.txt"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(generate(Path(sys.argv[1])), encoding="ascii", newline="\n")
