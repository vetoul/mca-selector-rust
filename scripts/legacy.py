"""Convert Querz/MCA Selector 2.9 legacy mappings into a compact lookup table.
Source 88884a9b41dc834189eb90a872388fb226d77985 (MIT, licenses/mca-selector.txt).
Run python scripts/legacy.py PATH_TO_MCASELECTOR_CHECKOUT.
"""
import json
import sys
from pathlib import Path


def legacy_states(blocks):
    """Cover Java 1.12 metadata omitted from the reference CSV.

    Check these against PrismarineJS/minecraft-data's legacy.json with
    validate_legacy_states.py. Keep the first metadata value as the default
    replacement state. A name can have more than one legacy ID.
    """
    def add(name, block, data):
        blocks.setdefault(name, []).extend(block * 16 + variant for variant in data)

    # The high bit can toggle independently of the six facing directions.
    for name in ("dispenser", "dropper", "observer", "stone_button", "oak_button",
                 "chain_command_block", "repeating_command_block"):
        add(name, blocks[name][0] // 16, range(8, 14))
    add("hopper", 154, (8, 10, 11, 12, 13))
    for wood in ("spruce", "birch", "jungle", "dark_oak", "acacia"):
        name = wood + "_fence_gate"
        add(name, blocks[name][0] // 16, range(8, 16))
    for name in ("light_weighted_pressure_plate", "heavy_weighted_pressure_plate", "bed"):
        add(name, blocks[name][0] // 16, range(16))
    add("brewing_stand", 117, range(1, 8))
    add("chorus_flower", 200, range(1, 6))
    add("tnt", 46, [1])
    add("farmland", 60, range(1, 7))  # 7 already has the separate farmland_moist rule
    for name in ("portal", "nether_portal"):
        add(name, 90, (1, 2))
    for name in ("brown_mushroom_block", "red_mushroom_block"):
        add(name, blocks[name][0] // 16, (0, 14))
    for block in (99, 100):
        add("mushroom_stem", block, (10, 15))
    add("quartz_pillar", 155, (6, 10))
    add("purpur_pillar", 202, (4, 8))
    add("bone_block", 216, (4, 8))

    # Some source rows conflate two distinct states. Keep historical
    # aliases such as "log", but disambiguate the modern material names.
    # The first entry in each list is also the default replacement target.
    del blocks["smooth_stone"]  # Added as seamless double stone below.
    blocks["oak_slab"] = [126 * 16]
    blocks["oak_slab_top"] = [126 * 16 + 8]
    for name, block in (("purpur_slab_top", 205), ("red_sandstone_slab_top", 182)):
        blocks[name] = [block * 16 + 8]
    for name, block in (("brown_mushroom_block", 99), ("red_mushroom_block", 100)):
        blocks[name].remove(block * 16 + 10)  # Stem with a distinct side texture.
    blocks["torch"] = [50 * 16 + 5]
    blocks["redstone_torch"] = [block * 16 + 5 for block in (76, 75)]
    blocks["redstone_wall_torch"] = [block * 16 + face
                                     for block in (76, 75) for face in range(1, 5)]

    # "Smooth" in the old sandstone block display names became "cut".
    # The modern smooth variants are seamless double slabs, assigned below.
    # The 2.9 CSV also transposes the two red sandstone variants.
    for name in ("smooth_sandstone", "smooth_red_sandstone", "chiseled_red_sandstone"):
        del blocks[name]
    add("cut_sandstone", 24, [2])
    add("chiseled_red_sandstone", 179, [1])
    add("cut_red_sandstone", 179, [2])

    # Double slabs have their own block IDs. A seamless stone slab uses
    # bit 3 and can flatten to a separate smooth block. Append new matches
    # so existing replacement commands keep their default metadata.
    for meta, wood in enumerate(("oak", "spruce", "birch", "jungle", "acacia", "dark_oak")):
        add(wood + "_slab", 125, [meta])
    for name, block in (("red_sandstone_slab", 181), ("purpur_slab", 204)):
        add(name, block, [0])
    add("smooth_red_sandstone", 181, [8])
    add("petrified_oak_slab", 44, [2])
    add("petrified_oak_slab_top", 44, [10])
    seamless = {0: "smooth_stone", 1: "smooth_sandstone", 7: "smooth_quartz"}
    for meta, material in enumerate(("stone", "sandstone", "petrified_oak", "cobblestone",
                                     "brick", "stone_brick", "nether_brick", "quartz")):
        name = material + "_slab"
        add(name, 43, [meta])
        add(seamless.get(meta, name), 43, [meta | 8])

    # Only the generic skull name matches by numeric ID alone. A player
    # head needs a SkullType record and a matching mounting direction.
    del blocks["player_head"], blocks["player_wall_head"]

    # Before pot contents moved to block entities, the nibble identified
    # the plant. Several names in the reference CSV use the wrong slot.
    pots = ("poppy", "dandelion", "oak_sapling", "spruce_sapling", "birch_sapling",
            "jungle_sapling", "red_mushroom", "brown_mushroom", "cactus", "dead_bush",
            "fern", "acacia_sapling", "dark_oak_sapling", "blue_orchid", "allium")
    for meta, plant in enumerate(pots, 1):
        blocks["potted_" + plant] = [140 * 16 + meta]

    # Signs in numeric sections are oak. A wall mount must face one of
    # the four sides. Start with north as the default target on placement.
    blocks["wall_sign"] = [68 * 16 + face for face in range(2, 6)]

    # Unambiguous names for legacy blocks. Keep the historical aliases too.
    for new, old in {
        "redstone_wire": "redstone_dust", "spawner": "mob_spawner",
        "lit_furnace": "furnace_on", "standing_sign": "sign",
        "oak_sign": "sign", "oak_wall_sign": "wall_sign",
        "infested_chiseled_stone_bricks": "infested_chiseled:stone_bricks",
        "dirt_path": "grass_path", "short_grass": "grass",
    }.items():
        blocks.setdefault(new, list(blocks[old]))
    add("wall_torch", 50, range(1, 5))
    for wood in ("oak", "spruce", "birch", "jungle", "acacia", "dark_oak"):
        block, variant = divmod(blocks[wood + "_log"][0], 16)
        blocks[wood + "_log"].remove(block * 16 + (variant | 12))
        add(wood + "_wood", block, [variant | 12])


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
    legacy_states(blocks)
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
