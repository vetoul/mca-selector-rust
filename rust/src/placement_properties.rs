//! Placement fields that don't require a conversion between block types.
//! Validate only requested settings. Existing unknown fields are preserved.
use super::{DIRECTIONS, FLAG, HORIZONTAL, Schema, Tags, ZERO_TO_FIFTEEN};

const COUNT: &[&str] = &["1", "2", "3", "4"];
const ZERO_TO_FOUR: &[&str] = &["0", "1", "2", "3", "4"];
const VINE_AGE: &[&str] = &[
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
    "17", "18", "19", "20", "21", "22", "23", "24", "25",
];
const AXIS: &[&str] = &["x", "y", "z"];
const PHASE: &[&str] = &["inactive", "active", "cooldown"];
const THICKNESS: &[&str] = &["base", "middle", "frustum", "tip", "tip_merge"];
const SIDES: &[&str] = &["none", "low", "tall"];
const ORIENTATION: &[&str] = &[
    "north_up",
    "south_up",
    "east_up",
    "west_up",
    "up_north",
    "up_south",
    "up_east",
    "up_west",
    "down_north",
    "down_south",
    "down_east",
    "down_west",
];

pub(super) fn schema(id: &str, edits: &Tags) -> Option<Schema<'static>> {
    let name = id.strip_prefix("minecraft:")?;
    Some(match name {
        "moving_piston" => &[("facing", DIRECTIONS), ("type", &["normal", "sticky"])],
        "chiseled_bookshelf" => &[
            ("facing", HORIZONTAL),
            ("slot_0_occupied", FLAG),
            ("slot_1_occupied", FLAG),
            ("slot_2_occupied", FLAG),
            ("slot_3_occupied", FLAG),
            ("slot_4_occupied", FLAG),
            ("slot_5_occupied", FLAG),
        ],
        // These three encodings occur in different saves. Do not accept a
        // single replacement that combines settings from two encodings.
        "creaking_heart" if edits.contains_key("creaking") => &[
            ("axis", AXIS),
            ("creaking", &["disabled", "dormant", "active"]),
        ],
        "creaking_heart" if edits.contains_key("active") => {
            &[("axis", AXIS), ("active", FLAG), ("natural", FLAG)]
        }
        "creaking_heart" => &[
            ("axis", AXIS),
            ("creaking_heart_state", &["uprooted", "dormant", "awake"]),
            ("natural", FLAG),
        ],
        "jukebox" => &[("has_record", FLAG), ("playlist_mode", FLAG)],
        "light" => &[("level", ZERO_TO_FIFTEEN), ("waterlogged", FLAG)],
        "turtle_egg" => &[("eggs", COUNT), ("hatch", &["0", "1", "2"])],
        "dried_ghast" => &[
            ("facing", HORIZONTAL),
            ("hydration", &["0", "1", "2", "3"]),
            ("waterlogged", FLAG),
        ],
        "sea_pickle" => &[("pickles", COUNT), ("waterlogged", FLAG)],
        "grindstone" => &[
            ("face", &["wall", "floor", "ceiling"]),
            ("facing", HORIZONTAL),
        ],
        "lectern" => &[
            ("facing", HORIZONTAL),
            ("has_book", FLAG),
            ("powered", FLAG),
        ],
        "bell" => &[
            (
                "attachment",
                &["floor", "ceiling", "single_wall", "double_wall"],
            ),
            ("facing", HORIZONTAL),
            ("powered", FLAG),
        ],
        "sculk_sensor" => &[
            ("power", ZERO_TO_FIFTEEN),
            ("sculk_sensor_phase", PHASE),
            ("waterlogged", FLAG),
        ],
        "calibrated_sculk_sensor" => &[
            ("facing", HORIZONTAL),
            ("power", ZERO_TO_FIFTEEN),
            ("sculk_sensor_phase", PHASE),
            ("waterlogged", FLAG),
        ],
        "sculk_shrieker" => &[
            ("can_summon", FLAG),
            ("shrieking", FLAG),
            ("waterlogged", FLAG),
        ],
        "decorated_pot" => &[
            ("cracked", FLAG),
            ("facing", HORIZONTAL),
            ("waterlogged", FLAG),
        ],
        "crafter" => &[
            ("crafting", FLAG),
            ("orientation", ORIENTATION),
            ("triggered", FLAG),
        ],
        "trial_spawner" => &[
            ("ominous", FLAG),
            (
                "trial_spawner_state",
                &[
                    "inactive",
                    "waiting_for_players",
                    "active",
                    "waiting_for_reward_ejection",
                    "ejecting_reward",
                    "cooldown",
                ],
            ),
        ],
        "vault" => &[
            ("facing", HORIZONTAL),
            ("ominous", FLAG),
            (
                "vault_state",
                &["inactive", "active", "unlocking", "ejecting"],
            ),
        ],
        "icicle" => &[
            ("attached", FLAG),
            ("thickness", THICKNESS),
            ("vertical_direction", &["up", "down"]),
            ("waterlogged", FLAG),
        ],
        "sulfur_spike" => &[
            ("thickness", THICKNESS),
            ("vertical_direction", &["up", "down"]),
            ("waterlogged", FLAG),
        ],
        "ice_crystal"
        | "amethyst_cluster"
        | "large_amethyst_bud"
        | "medium_amethyst_bud"
        | "small_amethyst_bud" => &[("facing", DIRECTIONS), ("waterlogged", FLAG)],
        "mangrove_propagule" => &[
            ("age", ZERO_TO_FOUR),
            ("hanging", FLAG),
            ("stage", &["0", "1"]),
            ("waterlogged", FLAG),
        ],
        "shelf_mushroom" => &[("age", &["0", "1"]), ("facing", HORIZONTAL)],
        "pitcher_crop" => &[("age", ZERO_TO_FOUR), ("half", &["lower", "upper"])],
        "cave_vines" => &[("age", VINE_AGE), ("berries", FLAG)],
        "pink_petals" | "wildflowers" => &[("facing", HORIZONTAL), ("flower_amount", COUNT)],
        "leaf_litter" => &[("facing", HORIZONTAL), ("segment_amount", COUNT)],
        "big_dripleaf" => &[
            ("facing", HORIZONTAL),
            ("tilt", &["none", "unstable", "partial", "full"]),
            ("waterlogged", FLAG),
        ],
        "small_dripleaf" => &[
            ("facing", HORIZONTAL),
            ("half", &["lower", "upper"]),
            ("waterlogged", FLAG),
        ],
        "big_dripleaf_stem" => &[("facing", HORIZONTAL), ("waterlogged", FLAG)],
        "pale_moss_carpet" => &[
            ("bottom", FLAG),
            ("north", SIDES),
            ("south", SIDES),
            ("east", SIDES),
            ("west", SIDES),
        ],
        "straw_bed" => &[
            ("facing", HORIZONTAL),
            ("occupied", FLAG),
            ("part", &["foot", "head"]),
        ],
        _ if name.ends_with("_coral_wall_fan") && crate::heights::known_block(id) => {
            &[("facing", HORIZONTAL), ("waterlogged", FLAG)]
        }
        _ => return single(id, name, edits),
    })
}

// These blocks carry a single property in current saves. Match only
// known vanilla IDs, even when the family has a distinctive suffix.
fn single(id: &str, name: &str, edits: &Tags) -> Option<Schema<'static>> {
    use super::super::block_change::{
        Family, PlantState, Surface, double_plant, family, pillar, plant_state, surface,
    };
    const ZERO_TO_SEVEN: &[&str] = &["0", "1", "2", "3", "4", "5", "6", "7"];
    const ZERO_TO_THREE: &[&str] = &["0", "1", "2", "3"];
    if !crate::heights::known_block(id) {
        return None;
    }
    if let Some(plant) = plant_state(id) {
        return Some(match plant {
            PlantState::Age0To7 => &[("age", ZERO_TO_SEVEN)],
            PlantState::SaplingStage => &[("stage", &["0", "1"])],
            PlantState::AttachedFacing => &[("facing", HORIZONTAL)],
        });
    }
    match surface(id) {
        Some(Surface::Snowy) => return Some(&[("snowy", FLAG)]),
        Some(Surface::Grate) => return Some(&[("waterlogged", FLAG)]),
        Some(Surface::FilledCauldron) => return Some(&[("level", &["1", "2", "3"])]),
        _ => {}
    }
    Some(match name {
        _ if pillar(id) => &[("axis", AXIS)],
        _ if double_plant(id) => &[("half", &["lower", "upper"])],
        "nether_portal" => &[("axis", &["x", "z"])],
        "water" | "lava" => &[("level", ZERO_TO_FIFTEEN)],
        "suspicious_sand" | "suspicious_gravel" => &[("dusted", ZERO_TO_THREE)],
        "mangrove_roots" | "barrier" | "conduit" | "hanging_roots" | "heavy_core" => {
            &[("waterlogged", FLAG)]
        }
        _ if name.ends_with("_coral") || name.ends_with("_coral_fan") => &[("waterlogged", FLAG)],
        "tnt" => &[("unstable", FLAG)],
        "wall_torch" | "soul_wall_torch" | "copper_wall_torch" | "carved_pumpkin"
        | "jack_o_lantern" | "anvil" | "chipped_anvil" | "damaged_anvil" | "loom"
        | "stonecutter" => &[("facing", HORIZONTAL)],
        _ if name.ends_with("_glazed_terracotta") => &[("facing", HORIZONTAL)],
        "end_rod" => &[("facing", DIRECTIONS)],
        "farmland" => &[("moisture", ZERO_TO_SEVEN)],
        "redstone_ore" | "deepslate_redstone_ore" | "redstone_torch" | "redstone_lamp" => {
            &[("lit", FLAG)]
        }
        "snow" => &[("layers", &["1", "2", "3", "4", "5", "6", "7", "8"])],
        "cactus" | "sugar_cane" => &[("age", ZERO_TO_FIFTEEN)],
        "cake" => &[("bites", &["0", "1", "2", "3", "4", "5", "6"])],
        "nether_wart" | "beetroots" | "frosted_ice" | "brittle_ice" | "sweet_berry_bush" => {
            &[("age", ZERO_TO_THREE)]
        }
        "chorus_flower" => &[("age", &["0", "1", "2", "3", "4", "5"])],
        "torchflower_crop" => &[("age", &["0", "1"])],
        "kelp" | "weeping_vines" | "twisting_vines" => &[("age", VINE_AGE)],
        "sniffer_egg" => &[("hatch", &["0", "1", "2"])],
        "bubble_column" => &[("drag", FLAG)],
        "jigsaw" if edits.contains_key("facing") => &[("facing", DIRECTIONS)],
        "jigsaw" => &[("orientation", ORIENTATION)],
        "test_block" => &[("mode", &["start", "log", "fail", "accept"])],
        "composter" => &[("level", &["0", "1", "2", "3", "4", "5", "6", "7", "8"])],
        "target" => &[("power", ZERO_TO_FIFTEEN)],
        "respawn_anchor" => &[("charges", ZERO_TO_FOUR)],
        "potent_sulfur" => &[(
            "potent_sulfur_state",
            &["dry", "wet", "dormant", "erupting", "continuous"],
        )],
        "sculk_catalyst" => &[("bloom", FLAG)],
        "cave_vines_plant" => &[("berries", FLAG)],
        "pale_hanging_moss" => &[("tip", FLAG)],
        _ => match family(id)? {
            (Family::Banner, true) => &[("facing", HORIZONTAL)],
            (Family::Banner, false) => &[("rotation", ZERO_TO_FIFTEEN)],
            (Family::Shulker, _) => &[("facing", DIRECTIONS)],
            _ => return None,
        },
    })
}

// A world may include chunks from several versions. An axis change
// works in all three layouts. Never add a second state key to a heart.
pub(super) fn check_heart(original: &Tags, edits: &Tags) -> anyhow::Result<()> {
    for key in ["creaking", "active", "creaking_heart_state"] {
        if original.contains_key(key) {
            for changed in edits.keys() {
                anyhow::ensure!(
                    changed == key
                        || changed == "axis"
                        || (changed == "natural" && key != "creaking"),
                    "creaking heart stores {key}, cannot set {changed} in this layout"
                );
            }
        }
    }
    Ok(())
}
