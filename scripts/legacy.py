"""Convert Querz/MCA Selector 2.9 legacy mappings into a compact lookup table.
Source 88884a9b41dc834189eb90a872388fb226d77985 (MIT, licenses/mca-selector.txt).
Run python scripts/legacy.py PATH_TO_MCASELECTOR_CHECKOUT.
"""
import argparse
import hashlib
import json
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
    # Only plain rails can turn. Other rails encode six shapes with
    # or without power, so metadata 6 and 7 in the CSV are reserved.
    for name in ("powered_rail", "detector_rail", "activator_rail"):
        blocks[name] = [state for state in blocks[name] if state % 8 < 6]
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
    # The 1.12.2 client and the chunk upgrader decode 5..15 as plain
    # quartz. The legacy.json entries for 6 and 10 disagree with both.
    add("quartz_block", 155, range(5, 16))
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

    # The chunk converter calls 43:0 and both 44:0 halves smooth stone
    # slabs from DataVersion 1802. Seamless 43:8 is the full smooth block.
    # Keep the 2.9 names and their split upper/lower behavior intact.
    add("smooth_stone_slab", 44, (0, 8))
    add("smooth_stone_slab", 43, [0])
    # The water/empty split became a separate block ID in named palettes.
    # Numeric sections store the water level directly in metadata.
    add("water_cauldron", 118, (1, 2, 3))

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

    # Old filters include reserved metadata zero for these blocks. Preserve
    # every match, but write the valid default (north or an X-axis portal).
    for name in ("chest", "trapped_chest", "ender_chest", "wall_banner", "portal", "nether_portal"):
        variants = blocks[name]
        preferred = (variants[0] // 16) * 16 + (1 if name.endswith("portal") else 2)
        variants.remove(preferred)
        variants.insert(0, preferred)

    # Unambiguous names for legacy blocks. Keep the historical aliases too.
    for new, old in {
        "redstone_wire": "redstone_dust", "spawner": "mob_spawner",
        "lit_furnace": "furnace_on", "standing_sign": "sign",
        "oak_sign": "sign", "oak_wall_sign": "wall_sign",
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
            # Java 2.9 has a colon in the path for 97:5. Keeping it as an
            # alias would give a custom namespace a vanilla numeric state.
            if name == "infested_chiseled:stone_bricks":
                name = "infested_chiseled_stone_bricks"
            if ":" in name:
                raise ValueError(f"Expected an unqualified block path in {row}")
            blocks.setdefault(name, []).extend(int(block) * 16 + value for value in values)
    legacy_states(blocks)
    biomes = json.loads((mappings / "registry/biome_name_to_id.json").read_text(encoding="utf8"))
    # Minecraft's chunk converter includes this peak alongside 180 and 181.
    biomes["minecraft:stony_peaks"] = 182
    transparent = set(json.loads((old / "heightmaps_legacy.json").read_text(encoding="utf8")))
    # HeightMap stops at nonzero light opacity. The 1.12.2 client check
    # covers all registered states, including cobwebs (1) and snow layers (0).
    transparent.difference_update({30, 112})  # web, nether bricks
    transparent.update({10, 11, 36, 78, 90, 118, 122, 165})
    transparent.update(range(219, 235))  # dyed shulker boxes
    rows = [" ".join(map(str, sorted(transparent)))]
    rows.extend(f"B {name} " + " ".join(map(str, dict.fromkeys(values)))
                for name, values in sorted(blocks.items()))
    rows.extend(f"M {name.removeprefix('minecraft:')} {num}"
                for name, num in sorted(biomes.items()))
    return "\n".join(rows) + "\n"


def original_names(base, blocks, states):
    """PrismarineJS/minecraft-data 0472b89, MIT, licenses/minecraft-data.txt."""
    def registry(file, digest):
        data = file.read_bytes().replace(b"\r\n", b"\n")
        if hashlib.sha1(f"blob {len(data)}\0".encode() + data).hexdigest() != digest:
            raise ValueError(f"Unexpected registry version in {file}")
        return json.loads(data)

    names = registry(blocks, "4ff204c27ac0d8486ad126615ac19a1609e2df41")
    known = registry(states, "ec4c09040d3554643962e57b851ba6dc19d9aca2")["blocks"]
    # Never redefine a modern name such as grass or snow, or a Java alias.
    existing = {row.split()[1] for row in base.splitlines() if row.startswith("B ")}
    rows = []
    # The 1.12.2 client uses silver for these two light gray blocks.
    original = {block["id"]: block["name"] for block in names}
    original.update({227: "silver_shulker_box", 243: "silver_glazed_terracotta"})
    # Metadata of each nonzero default state, checked by BlockDefaults112.java.
    # Keep existing modern names and Java-compatible defaults in the base table.
    defaults = {18: 8, 36: 2, 64: 3, 67: 3, 75: 5, 91: 2, 93: 2, 94: 2,
                107: 2, 143: 4, 149: 2, 150: 2, 161: 8, 227: 1, 243: 2}
    for number, name in original.items():
        if name in existing:
            continue
        # Upper plant halves are resolved through the actual lower half.
        variants = [m for m in range(8 if number == 175 else 16) if f"{number}:{m}" in known]
        default = defaults.get(number, 0)
        if default not in variants:
            raise ValueError(f"No valid default metadata for {name}")
        variants.remove(default)
        values = [str(number * 16 + m) for m in [default, *variants]]
        rows.append(f"B {name} " + " ".join(values))
    return "\n".join(sorted(rows)) + "\n"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkout", type=Path)
    parser.add_argument("--original", type=Path, nargs=2, metavar=("BLOCKS_JSON", "LEGACY_JSON"))
    args = parser.parse_args()
    data = Path(__file__).resolve().parents[1] / "rust/data"
    base = generate(args.checkout)
    if args.original:
        aliases = original_names(base, *args.original)
        (data / "legacy_aliases.txt").write_text(aliases, encoding="utf8", newline="\n")
    (data / "legacy.txt").write_text(base, encoding="utf8", newline="\n")
