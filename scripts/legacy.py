"""Convert Querz/MCA Selector 2.9 legacy mappings into a compact lookup table.
Source 88884a9b41dc834189eb90a872388fb226d77985 (MIT, licenses/mca-selector.txt).
Run python scripts/legacy.py PATH_TO_MCASELECTOR_CHECKOUT.
"""
import json
import sys
from pathlib import Path


def generate(source):
    mappings = source / "src/main/resources/mapping"
    old = mappings / "java_1_9"
    blocks = {}
    for row in (old / "block_name_to_id.csv").read_text(encoding="utf8").splitlines():
        names, block, variants = row.split(";")
        values = sorted(set(map(int, variants.split(",")))) if variants else range(16)
        if not 0 <= int(block) < 256 or min(values) < 0 or max(values) > 15:
            raise ValueError(row)
        for name in names.split(","):
            blocks.setdefault(name, []).extend(int(block) * 16 + value for value in values)
    biomes = json.loads((mappings / "registry/biome_name_to_id.json").read_text(encoding="utf8"))
    transparent = json.loads((old / "heightmaps_legacy.json").read_text(encoding="utf8"))
    rows = [" ".join(map(str, sorted(set(transparent))))]
    rows.extend(f"B {name} " + " ".join(map(str, dict.fromkeys(values)))
                for name, values in sorted(blocks.items()))
    rows.extend(f"M {name.removeprefix('minecraft:')} {num}"
                for name, num in sorted(biomes.items()))
    return "\n".join(rows) + "\n"


if __name__ == "__main__":
    path = Path(__file__).resolve().parents[1] / "rust/data/legacy.txt"
    path.write_text(generate(Path(sys.argv[1])), encoding="utf8", newline="\n")
