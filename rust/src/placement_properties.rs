//! Placement fields that don't require a conversion between block types.
//! Validate only requested settings. Existing unknown fields are preserved.
use super::{DIRECTIONS, FLAG, HORIZONTAL, Schema, Tags, ZERO_TO_FIFTEEN};

const COUNT: &[&str] = &["1", "2", "3", "4"];
const AGE: &[&str] = &["0", "1", "2", "3", "4"];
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
            ("age", AGE),
            ("hanging", FLAG),
            ("stage", &["0", "1"]),
            ("waterlogged", FLAG),
        ],
        "shelf_mushroom" => &[("age", &["0", "1"]), ("facing", HORIZONTAL)],
        "pitcher_crop" => &[("age", AGE), ("half", &["lower", "upper"])],
        "cave_vines" => &[
            (
                "age",
                &[
                    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14",
                    "15", "16", "17", "18", "19", "20", "21", "22", "23", "24", "25",
                ],
            ),
            ("berries", FLAG),
        ],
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
        _ => return None,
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
