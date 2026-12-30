//! Patch named properties on the same vanilla block. Validate fields where
//! the schema is known. Transitions between IDs need a compatible family.
use super::block_change::{Family, Surface, family, surface};
use super::{
    BlockChange, BlockPropertyError, PropertyProblem, Tags, container_changes, doors, notes,
};
use anyhow::{Result, bail, ensure};
use fastnbt::Value;

type Schema<'a> = &'a [(&'static str, &'a [&'static str])];

const FLAG: &[&str] = &["true", "false"];
// Metadata order. Only ordinary rails support the last four shapes.
pub(super) const TRACKS: [&str; 10] = [
    "north_south",
    "east_west",
    "ascending_east",
    "ascending_west",
    "ascending_north",
    "ascending_south",
    "south_east",
    "south_west",
    "north_west",
    "north_east",
];
pub(super) const STRAIGHT_TRACKS: &[&str] = TRACKS.split_at(6).0;
const HORIZONTAL: &[&str] = &["north", "south", "east", "west"];
const DIRECTIONS: &[&str] = &["down", "up", "north", "south", "east", "west"];
const ZERO_TO_FIFTEEN: &[&str] = &[
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15",
];

#[path = "placement_properties.rs"]
mod placement;

// Cauldron IDs changed in 20w45a and 20w46a. Even a plain replacement
// without properties can introduce a block the chunk cannot store.
#[derive(Clone, Copy)]
pub(super) enum Cauldron {
    LegacyLevel,
    Water,
    Lava,
    PowderSnow,
}

#[derive(Clone, Copy)]
pub(super) enum PropertyEdit {
    Cauldron(Cauldron),
    Literal,
    // A vanilla state without a special transition. Keep stored fields and
    // matching scheduled updates, but recompute light and heights as needed.
    Vanilla,
    CreakingHeart,
    Jigsaw,
    JukeboxPlaylist,
    Door(doors::Patch),
    Note(notes::Patch),
    BedOccupancy,
    Rail {
        edits_water: bool,
    },
    Leaves {
        decay_flags: bool,
        edits_water: bool,
    },
    Structure(super::structure_blocks::Mode),
    Diode,
    Control,
    Simple,
    // A patch on the same block leaves light propagation, heightmap
    // membership, block entities and scheduled updates unchanged.
    Storage,
    Waterloggable,
    WallSides {
        boolean: bool,
    },
    Campfire,
    Candle,
    Chest,
}

impl PropertyEdit {
    pub(super) fn parse(
        from: &str,
        to: &str,
        change: BlockChange,
        props: Option<&Value>,
    ) -> Result<Self> {
        // Validate the destination for both in-place edits and conversions.
        // A plain cauldron with no explicit level works in either layout.
        let cauldron = match to {
            "minecraft:cauldron" if matches!(props, Some(Value::Compound(p)) if !p.is_empty()) => {
                Some(Cauldron::LegacyLevel)
            }
            "minecraft:water_cauldron" => Some(Cauldron::Water),
            "minecraft:lava_cauldron" => Some(Cauldron::Lava),
            "minecraft:powder_snow_cauldron" => Some(Cauldron::PowderSnow),
            _ => None,
        };
        if let Some(kind) = cauldron {
            if let Some(Value::Compound(edits)) = props {
                match kind {
                    Cauldron::Lava => ensure!(edits.is_empty(), "lava_cauldron has no properties"),
                    Cauldron::LegacyLevel => {
                        Self::validate(to, edits, &[("level", &["0", "1", "2", "3"])])?
                    }
                    Cauldron::Water | Cauldron::PowderSnow => {
                        Self::validate(to, edits, &[("level", &["1", "2", "3"])])?;
                    }
                }
            }
            return Ok(Self::Cauldron(kind));
        }
        let Some(Value::Compound(edits)) = props else {
            return Ok(Self::Literal);
        };
        if edits.is_empty() {
            return Ok(Self::Literal);
        }
        // Incompatible replacements and custom IDs request a literal state.
        if change == BlockChange::Same
            && let Some(schema) = placement::schema(to, edits)
        {
            Self::validate(to, edits, schema)?;
            return Ok(match to {
                "minecraft:creaking_heart" => Self::CreakingHeart,
                "minecraft:jigsaw" => Self::Jigsaw,
                "minecraft:jukebox" if edits.contains_key("playlist_mode") => Self::JukeboxPlaylist,
                _ => Self::Vanilla,
            });
        }
        if change == BlockChange::Same && to == "minecraft:structure_block" {
            return super::structure_blocks::Mode::parse(edits).map(Self::Structure);
        }
        if let Some(patch) = doors::Patch::parse(from, to, props)? {
            return Ok(Self::Door(patch));
        }
        if let Some(patch) = notes::Patch::parse(from, to, props)? {
            return Ok(Self::Note(patch));
        }
        if matches!(
            change,
            BlockChange::Same | BlockChange::Material | BlockChange::Rail { .. }
        ) {
            let schema: Schema<'_> = match to {
                "minecraft:rail" => &[("shape", &TRACKS), ("waterlogged", FLAG)],
                "minecraft:powered_rail"
                | "minecraft:activator_rail"
                | "minecraft:detector_rail" => &[
                    ("shape", STRAIGHT_TRACKS),
                    ("powered", FLAG),
                    ("waterlogged", FLAG),
                ],
                _ => &[],
            };
            if !schema.is_empty() {
                Self::validate(to, edits, schema)?;
                return Ok(Self::Rail {
                    edits_water: edits.contains_key("waterlogged"),
                });
            }
        }
        if matches!(
            change,
            BlockChange::Same | BlockChange::Material | BlockChange::WallTorch { redstone: true }
        ) {
            if to.ends_with("_leaves") && crate::heights::known_block(to) {
                // The two schemas are mutually exclusive. Early flattened
                // palettes kept the numeric era's decay flags.
                let decay_flags =
                    edits.contains_key("decayable") || edits.contains_key("check_decay");
                let schema: Schema<'_> = if decay_flags {
                    &[("decayable", FLAG), ("check_decay", FLAG)]
                } else {
                    &[
                        ("distance", &["1", "2", "3", "4", "5", "6", "7"]),
                        ("persistent", FLAG),
                        ("waterlogged", FLAG),
                    ]
                };
                Self::validate(to, edits, schema)?;
                return Ok(Self::Leaves {
                    decay_flags,
                    edits_water: edits.contains_key("waterlogged"),
                });
            }
            if let Some(edit) = Self::mechanism(to, edits)? {
                return Ok(edit);
            }
            if let Some(edit) = Self::attachments(to, edits)? {
                return Ok(edit);
            }
            if let Some(edit) = Self::controls(to, edits)? {
                return Ok(edit);
            }
            if let Some(edit) = Self::lighting(to, edits)? {
                return Ok(edit);
            }
            if let Some(edit) = Self::building(to, edits)? {
                return Ok(edit);
            }
        }
        // Only compatible vanilla pairs share placement. A changed sign
        // mount converts its direction before applying the requested edits.
        if !matches!(
            change,
            BlockChange::Same
                | BlockChange::Container(_)
                | BlockChange::Compatible
                | BlockChange::Mount { .. }
        ) {
            return Ok(Self::Literal);
        }
        const OUTLETS: &[&str] = &["down", "north", "south", "east", "west"];
        let (kind, schema): (_, Schema<'_>) = match to {
            "minecraft:repeater" => (
                Self::Diode,
                &[
                    ("facing", HORIZONTAL),
                    ("powered", FLAG),
                    ("delay", &["1", "2", "3", "4"]),
                    ("locked", FLAG),
                ],
            ),
            "minecraft:comparator" => (
                Self::Diode,
                &[
                    ("facing", HORIZONTAL),
                    ("powered", FLAG),
                    ("mode", &["compare", "subtract"]),
                ],
            ),
            "minecraft:ender_chest" => (
                Self::Waterloggable,
                &[("facing", HORIZONTAL), ("waterlogged", FLAG)],
            ),
            _ if container_changes::is_chest(to) => (
                Self::Chest,
                &[
                    ("facing", HORIZONTAL),
                    ("type", &["single", "left", "right"]),
                    ("waterlogged", FLAG),
                ],
            ),
            "minecraft:furnace" | "minecraft:blast_furnace" | "minecraft:smoker" => {
                let edit = if edits.contains_key("lit") {
                    Self::Simple
                } else {
                    Self::Storage
                };
                (edit, &[("facing", HORIZONTAL), ("lit", FLAG)])
            }
            "minecraft:dispenser" | "minecraft:dropper" => {
                (Self::Simple, &[("facing", DIRECTIONS), ("triggered", FLAG)])
            }
            "minecraft:hopper" => (Self::Storage, &[("facing", OUTLETS), ("enabled", FLAG)]),
            "minecraft:barrel" => (Self::Storage, &[("facing", DIRECTIONS), ("open", FLAG)]),
            "minecraft:brewing_stand" => (
                Self::Storage,
                &[
                    ("has_bottle_0", FLAG),
                    ("has_bottle_1", FLAG),
                    ("has_bottle_2", FLAG),
                ],
            ),
            _ => match family(to) {
                // Selecting a specific half still describes literal placement.
                // An edit without a part must never turn two halves into feet.
                Some((Family::Bed, _)) if edits.len() == 1 && edits.contains_key("occupied") => {
                    (Self::BedOccupancy, &[("occupied", FLAG)])
                }
                Some((Family::Bed, _)) if edits.contains_key("part") => return Ok(Self::Literal),
                Some((Family::Bed, _)) => {
                    (Self::Simple, &[("facing", HORIZONTAL), ("occupied", FLAG)])
                }
                Some((Family::Command, _)) => (
                    Self::Vanilla,
                    &[("facing", DIRECTIONS), ("conditional", FLAG)],
                ),
                Some((Family::Sign | Family::HangingSign, true)) => (
                    Self::Waterloggable,
                    &[("facing", HORIZONTAL), ("waterlogged", FLAG)],
                ),
                Some((Family::Sign, false)) => (
                    Self::Waterloggable,
                    &[("rotation", ZERO_TO_FIFTEEN), ("waterlogged", FLAG)],
                ),
                Some((Family::HangingSign, false)) => (
                    Self::Waterloggable,
                    &[
                        ("rotation", ZERO_TO_FIFTEEN),
                        ("attached", FLAG),
                        ("waterlogged", FLAG),
                    ],
                ),
                Some((Family::Hive, _)) => (
                    Self::Storage,
                    &[
                        ("facing", HORIZONTAL),
                        ("honey_level", &["0", "1", "2", "3", "4", "5"]),
                    ],
                ),
                Some((Family::Campfire, _)) => (
                    Self::Campfire,
                    &[
                        ("facing", HORIZONTAL),
                        ("lit", FLAG),
                        ("signal_fire", FLAG),
                        ("waterlogged", FLAG),
                    ],
                ),
                Some((Family::Shelf, _)) => (
                    Self::Waterloggable,
                    &[
                        ("facing", HORIZONTAL),
                        ("powered", FLAG),
                        ("side_chain", &["unconnected", "left", "center", "right"]),
                        ("waterlogged", FLAG),
                    ],
                ),
                Some((Family::CopperStatue, _)) => (
                    Self::Waterloggable,
                    &[
                        ("facing", HORIZONTAL),
                        (
                            "copper_golem_pose",
                            &["standing", "sitting", "running", "star"],
                        ),
                        ("waterlogged", FLAG),
                    ],
                ),
                Some((Family::Head(_), true)) if change == BlockChange::Same => {
                    (Self::Vanilla, &[("facing", HORIZONTAL), ("powered", FLAG)])
                }
                Some((Family::Head(_), false)) if change == BlockChange::Same => (
                    Self::Vanilla,
                    &[("rotation", ZERO_TO_FIFTEEN), ("powered", FLAG)],
                ),
                _ => return Ok(Self::Literal),
            },
        };
        Self::validate(to, edits, schema)?;
        Ok(kind)
    }

    fn validate(to: &str, edits: &Tags, schema: Schema<'_>) -> Result<()> {
        for (key, value) in edits {
            let Some((_, choices)) = schema.iter().find(|(name, _)| key == name) else {
                let names = schema.iter().map(|&(name, _)| name).collect();
                return Err(
                    BlockPropertyError::new(to, key, PropertyProblem::Unknown(names)).into(),
                );
            };
            ensure!(
                value.as_str().is_some_and(|s| choices.contains(&s)),
                BlockPropertyError::new(to, key, PropertyProblem::Value(choices.to_vec()))
            );
        }
        Ok(())
    }

    // A piston head is a separate block. Never infer its type or move
    // it while patching the base. The moving piston has its own NBT.
    fn mechanism(to: &str, edits: &Tags) -> Result<Option<Self>> {
        const CONNECTION: &[&str] = &["none", "side", "up"];
        let (kind, schema): (_, Schema<'_>) = match to {
            "minecraft:observer" => (Self::Control, &[("facing", DIRECTIONS), ("powered", FLAG)]),
            "minecraft:piston" | "minecraft:sticky_piston" => {
                (Self::Simple, &[("facing", DIRECTIONS), ("extended", FLAG)])
            }
            "minecraft:piston_head" => (
                Self::Simple,
                &[
                    ("facing", DIRECTIONS),
                    ("type", &["normal", "sticky"]),
                    ("short", FLAG),
                ],
            ),
            "minecraft:end_portal_frame" => {
                (Self::Simple, &[("facing", HORIZONTAL), ("eye", FLAG)])
            }
            "minecraft:cocoa" => (
                Self::Simple,
                &[("facing", HORIZONTAL), ("age", &["0", "1", "2"])],
            ),
            // Preserve pending updates when turning a torch without
            // changing its light, or changing the same detector or wire.
            "minecraft:redstone_wall_torch" => (
                if edits.contains_key("lit") {
                    Self::Simple
                } else {
                    Self::Storage
                },
                &[("facing", HORIZONTAL), ("lit", FLAG)],
            ),
            "minecraft:daylight_detector" => (
                Self::Storage,
                &[("inverted", FLAG), ("power", ZERO_TO_FIFTEEN)],
            ),
            "minecraft:redstone_wire" => (
                Self::Storage,
                &[
                    ("power", ZERO_TO_FIFTEEN),
                    ("north", CONNECTION),
                    ("south", CONNECTION),
                    ("west", CONNECTION),
                    ("east", CONNECTION),
                ],
            ),
            _ => return Ok(None),
        };
        Self::validate(to, edits, schema)?;
        Ok(Some(kind))
    }

    fn attachments(to: &str, edits: &Tags) -> Result<Option<Self>> {
        // Vines have no lower face. Fire stores age in addition to
        // those same five faces. Lichen and sculk can also carry water.
        const FACES: Schema<'_> = &[
            ("north", FLAG),
            ("south", FLAG),
            ("east", FLAG),
            ("west", FLAG),
            ("up", FLAG),
            ("down", FLAG),
            ("waterlogged", FLAG),
        ];
        let (kind, schema): (_, Schema<'_>) = match to {
            "minecraft:vine" => (Self::Vanilla, &FACES[..5]),
            "minecraft:fire" => (
                Self::Vanilla,
                &[
                    ("north", FLAG),
                    ("south", FLAG),
                    ("east", FLAG),
                    ("west", FLAG),
                    ("up", FLAG),
                    ("age", ZERO_TO_FIFTEEN),
                ],
            ),
            "minecraft:chorus_plant"
            | "minecraft:mushroom_stem"
            | "minecraft:brown_mushroom_block"
            | "minecraft:red_mushroom_block" => (Self::Vanilla, &FACES[..6]),
            "minecraft:glow_lichen" | "minecraft:sculk_vein" | "minecraft:resin_clump" => {
                (Self::Vanilla, FACES)
            }
            "minecraft:ladder" => (
                Self::Vanilla,
                &[("facing", HORIZONTAL), ("waterlogged", FLAG)],
            ),
            "minecraft:scaffolding" => (
                Self::Vanilla,
                &[
                    ("bottom", FLAG),
                    ("distance", &["0", "1", "2", "3", "4", "5", "6", "7"]),
                    ("waterlogged", FLAG),
                ],
            ),
            "minecraft:pointed_dripstone" => (
                Self::Vanilla,
                &[
                    ("vertical_direction", &["up", "down"]),
                    (
                        "thickness",
                        &["tip_merge", "tip", "frustum", "middle", "base"],
                    ),
                    ("waterlogged", FLAG),
                ],
            ),
            "minecraft:bamboo" => (
                Self::Vanilla,
                &[
                    ("age", &["0", "1"]),
                    ("stage", &["0", "1"]),
                    ("leaves", &["none", "small", "large"]),
                ],
            ),
            _ => return Ok(None),
        };
        Self::validate(to, edits, schema)?;
        Ok(Some(kind))
    }

    // A material change already requires compatible vanilla blocks. A
    // same-name rule may refer to a mod with unrelated properties.
    fn controls(to: &str, edits: &Tags) -> Result<Option<Self>> {
        let schema: Schema<'_> = if to.ends_with("_button") || to == "minecraft:lever" {
            &[
                ("face", &["wall", "floor", "ceiling"]),
                ("facing", HORIZONTAL),
                ("powered", FLAG),
            ]
        } else if to == "minecraft:tripwire_hook" {
            &[
                ("facing", HORIZONTAL),
                ("attached", FLAG),
                ("powered", FLAG),
            ]
        } else if to == "minecraft:tripwire" {
            &[
                ("attached", FLAG),
                ("disarmed", FLAG),
                ("powered", FLAG),
                ("north", FLAG),
                ("south", FLAG),
                ("east", FLAG),
                ("west", FLAG),
            ]
        } else if to.ends_with("_weighted_pressure_plate") {
            &[("power", ZERO_TO_FIFTEEN)]
        } else if to.ends_with("_pressure_plate") {
            &[("powered", FLAG)]
        } else {
            return Ok(None);
        };
        if !crate::heights::known_block(to) {
            return Ok(None);
        }
        Self::validate(to, edits, schema)?;
        Ok(Some(Self::Control))
    }

    fn lighting(to: &str, edits: &Tags) -> Result<Option<Self>> {
        let (kind, schema): (_, Schema<'_>) = match surface(to) {
            Some(Surface::Candle) => (
                Self::Candle,
                &[
                    ("candles", &["1", "2", "3", "4"]),
                    ("lit", FLAG),
                    ("waterlogged", FLAG),
                ],
            ),
            Some(Surface::CandleCake) => (Self::Simple, &[("lit", FLAG)]),
            Some(Surface::Lantern) => (
                Self::Waterloggable,
                &[("hanging", FLAG), ("waterlogged", FLAG)],
            ),
            Some(Surface::Chain) => (
                Self::Waterloggable,
                &[("axis", &["x", "y", "z"]), ("waterlogged", FLAG)],
            ),
            Some(Surface::Bulb) => (Self::Simple, &[("lit", FLAG), ("powered", FLAG)]),
            _ if to
                .strip_prefix("minecraft:")
                .is_some_and(super::control_ticks::lightning_rod) =>
            {
                (
                    Self::Waterloggable,
                    &[
                        ("facing", DIRECTIONS),
                        ("powered", FLAG),
                        ("waterlogged", FLAG),
                    ],
                )
            }
            _ => return Ok(None),
        };
        Self::validate(to, edits, schema)?;
        Ok(Some(kind))
    }

    fn building(to: &str, edits: &Tags) -> Result<Option<Self>> {
        let mut kind = Self::Waterloggable;
        const HALF: &[&str] = &["bottom", "top"];
        let schema: Schema<'_> = if to.ends_with("_stairs") {
            &[
                ("facing", HORIZONTAL),
                ("half", HALF),
                (
                    "shape",
                    &[
                        "straight",
                        "inner_left",
                        "inner_right",
                        "outer_left",
                        "outer_right",
                    ],
                ),
                ("waterlogged", FLAG),
            ]
        } else if to.ends_with("_slab") {
            &[
                ("type", &["bottom", "top", "double"]),
                ("waterlogged", FLAG),
            ]
        } else if to.ends_with("_trapdoor") {
            &[
                ("facing", HORIZONTAL),
                ("half", HALF),
                ("open", FLAG),
                ("powered", FLAG),
                ("waterlogged", FLAG),
            ]
        } else if to.ends_with("_fence_gate") {
            kind = Self::Simple;
            &[
                ("facing", HORIZONTAL),
                ("open", FLAG),
                ("powered", FLAG),
                ("in_wall", FLAG),
            ]
        } else if to.ends_with("_wall") {
            // WallPropertyFix changed all four sides together. A single
            // rule may be applied to chunks written by different versions.
            let sides: &[&str] =
                if let Some(side) = HORIZONTAL.iter().find_map(|&key| edits.get(key)) {
                    let boolean = matches!(side.as_str(), Some("true" | "false"));
                    kind = Self::WallSides { boolean };
                    if boolean {
                        FLAG
                    } else {
                        &["none", "low", "tall"]
                    }
                } else {
                    FLAG
                };
            &[
                ("north", sides),
                ("south", sides),
                ("east", sides),
                ("west", sides),
                ("up", FLAG),
                ("waterlogged", FLAG),
            ]
        } else if to.ends_with("_fence") || to.ends_with("_pane") || to.ends_with("_bars") {
            &[
                ("north", FLAG),
                ("south", FLAG),
                ("east", FLAG),
                ("west", FLAG),
                ("waterlogged", FLAG),
            ]
        } else {
            return Ok(None);
        };
        if !crate::heights::known_block(to) {
            return Ok(None);
        }
        Self::validate(to, edits, schema)?;
        Ok(Some(kind))
    }

    pub(super) fn check_version(self, version: i64) -> Result<()> {
        if let Self::Cauldron(kind) = self
            && version != 0
        {
            match kind {
                Cauldron::LegacyLevel => ensure!(
                    version < 2681,
                    "cauldron has no level at DataVersion {version}. Use water_cauldron with level 1–3 or plain cauldron to empty it"
                ),
                Cauldron::Water | Cauldron::Lava => ensure!(
                    version >= 2681,
                    "water_cauldron and lava_cauldron require DataVersion 2681 or later, got {version}"
                ),
                Cauldron::PowderSnow => ensure!(
                    version >= 2682,
                    "powder_snow_cauldron requires DataVersion 2682 or later, got {version}"
                ),
            }
        }
        if matches!(self, Self::JukeboxPlaylist) {
            ensure!(
                version == 0 || version > 5023,
                "jukebox playlist_mode is unavailable through Minecraft 26.3, got DataVersion {version}"
            );
        }
        if let Self::Rail { edits_water: true } = self {
            ensure!(
                version == 0 || version >= 2681,
                "rail waterlogging requires DataVersion 2681 or later, got {version}"
            );
        }
        if let Self::Leaves {
            decay_flags,
            edits_water,
        } = self
        {
            ensure!(
                version == 0 || decay_flags == (version < 1497),
                "leaf properties at DataVersion {version} require {}",
                if version < 1497 {
                    "decayable or check_decay"
                } else {
                    "persistent or distance"
                }
            );
            ensure!(
                !edits_water || version == 0 || version >= 3082,
                "leaf waterlogging requires DataVersion 3082 or later, got {version}"
            );
        }
        if let Self::WallSides { boolean } = self {
            ensure!(
                version == 0 || boolean == (version < 2503),
                "wall sides at DataVersion {version} require {}",
                if version < 2503 {
                    "true or false"
                } else {
                    "none, low or tall"
                }
            );
        }
        Ok(())
    }

    pub(super) fn merge(self, original: &mut Tags, edits: &Tags) -> Result<()> {
        if matches!(self, Self::CreakingHeart) {
            placement::check_heart(original, edits)?;
        }
        // Early jigsaws stored only a facing. A partial update cannot
        // convert between that layout and the later composite orientation.
        if matches!(self, Self::Jigsaw) {
            for key in ["facing", "orientation"] {
                ensure!(
                    !original.contains_key(key) || edits.contains_key(key),
                    "jigsaw stores {key}, cannot mix facing and orientation"
                );
            }
        }
        if matches!(self, Self::Chest)
            && !edits.contains_key("type")
            && let Some(facing) = edits.get("facing").and_then(Value::as_str)
            && let Some(side @ ("left" | "right")) = original.get("type").and_then(Value::as_str)
        {
            // A half is left/right relative to the front. Reversing both
            // halves must keep each connected to the same neighboring block.
            let old = match original.get("facing") {
                Some(Value::String(s)) => s.as_str(),
                None => "north",
                _ => bail!("invalid double chest facing"),
            };
            if old != facing {
                ensure!(
                    matches!(
                        (old, facing),
                        ("north", "south")
                            | ("south", "north")
                            | ("east", "west")
                            | ("west", "east")
                    ),
                    "turning a double chest from {old} to {facing} would disconnect it. Set type:single to split the pair explicitly"
                );
                let reversed = if side == "left" { "right" } else { "left" };
                original.insert("type".into(), Value::String(reversed.into()));
            }
        }
        original.extend(edits.clone());
        // A missing flame defaults to on for campfires and off for candles.
        // Test the merged state so either property can be inherited.
        if matches!(self, Self::Campfire | Self::Candle)
            && (edits.contains_key("lit") || edits.contains_key("waterlogged"))
            && original.get("waterlogged").and_then(Value::as_str) == Some("true")
        {
            let candle = matches!(self, Self::Candle);
            let block = if candle { "candle" } else { "campfire" };
            ensure!(
                original.get("lit").and_then(Value::as_str) == Some("false")
                    || (candle && !original.contains_key("lit")),
                "a waterlogged {block} cannot be lit. Set lit:'false' to extinguish it or waterlogged:'false' to drain it"
            );
        }
        Ok(())
    }

    pub(super) fn can_inherit_water(self) -> bool {
        matches!(
            self,
            Self::Chest
                | Self::Vanilla
                | Self::Waterloggable
                | Self::WallSides { .. }
                | Self::Campfire
                | Self::Candle
                | Self::Rail { .. }
                | Self::Leaves { .. }
        )
    }

    pub(super) fn door(self) -> Option<doors::Patch> {
        if let Self::Door(patch) = self {
            Some(patch)
        } else {
            None
        }
    }
}

#[cfg(test)]
#[path = "sign_properties_tests.rs"]
mod sign_tests;

#[cfg(test)]
#[path = "placement_properties_tests.rs"]
mod placement_tests;

#[cfg(test)]
#[path = "mechanism_properties_tests.rs"]
mod mechanism_tests;

#[cfg(test)]
#[path = "control_properties_tests.rs"]
mod control_tests;

#[cfg(test)]
#[path = "rail_properties_tests.rs"]
mod rail_tests;

#[cfg(test)]
#[path = "leaf_properties_tests.rs"]
mod leaf_tests;

#[cfg(test)]
#[path = "building_properties_tests.rs"]
mod building_tests;

#[cfg(test)]
#[path = "chest_properties_tests.rs"]
mod chest_tests;

#[cfg(test)]
mod tests {
    use super::super::{Format, Records, Replacements, properties};
    use anyhow::Result;
    use fastnbt::{Value, nbt};

    #[test]
    fn partial_storage_edits_override_only_supplied_settings() -> Result<()> {
        for (from, to, edit, retained) in [
            (
                "bee_nest",
                "beehive",
                "honey_level:'0'",
                nbt!({"facing":"south","honey_level":"0","custom":"keep"}),
            ),
            (
                "campfire",
                "soul_campfire",
                "signal_fire:'true'",
                nbt!({"facing":"west","lit":"false","signal_fire":"true","waterlogged":"true"}),
            ),
            (
                "oak_shelf",
                "birch_shelf",
                "powered:'false'",
                nbt!({"facing":"west","side_chain":"right","powered":"false","waterlogged":"true"}),
            ),
            (
                "waxed_copper_golem_statue",
                "exposed_copper_golem_statue",
                "facing:south",
                nbt!({"facing":"south","copper_golem_pose":"running","waterlogged":"true"}),
            ),
            (
                "furnace",
                "furnace",
                "lit:'false'",
                nbt!({"facing":"west","lit":"false"}),
            ),
            (
                "smoker",
                "blast_furnace",
                "facing:west",
                nbt!({"facing":"west","lit":"true"}),
            ),
            (
                "hopper",
                "hopper",
                "facing:down",
                nbt!({"facing":"down","enabled":"false"}),
            ),
            (
                "dropper",
                "dispenser",
                "triggered:'false'",
                nbt!({"facing":"down","triggered":"false"}),
            ),
            (
                "barrel",
                "barrel",
                "open:'false'",
                nbt!({"facing":"up","open":"false"}),
            ),
            (
                "brewing_stand",
                "brewing_stand",
                "has_bottle_2:'true'",
                nbt!({"has_bottle_0":"false","has_bottle_1":"true","has_bottle_2":"true"}),
            ),
        ] {
            let rules =
                Replacements::parse(&format!("{from}={{Name:{to},Properties:{{{edit}}}}}"))?;
            let name = format!("minecraft:{from}");
            let target = &rules.named[&name];
            let mut original = retained.clone();
            let key = edit.split_once(':').unwrap().0;
            let Value::Compound(fields) = &mut original else {
                unreachable!()
            };
            fields.remove(key);
            for (fmt, state) in [
                (
                    Format::Classic,
                    nbt!({"Name":name.clone(),"Properties":original.clone()}),
                ),
                (
                    Format::Modern,
                    nbt!({"id":name.clone(),"properties":original.clone()}),
                ),
            ] {
                let output = target.value(fmt, &state)?;
                assert_eq!(properties(&output), Some(&retained), "{from}");
            }
        }
        Ok(())
    }

    #[test]
    fn turning_a_named_bed_preserves_each_half_and_occupancy() -> Result<()> {
        let rules = Replacements::parse("red_bed={Name:red_bed,Properties:{facing:east}}")?;
        let rule = &rules.named["minecraft:red_bed"];
        for part in ["foot", "head"] {
            let state = nbt!({"Name":"minecraft:red_bed","Properties":{
                "part":part,"occupied":"true","facing":"west"
            }});
            let output = rule.value(Format::Classic, &state)?;
            assert_eq!(
                properties(&output),
                Some(&nbt!({
                    "part":part,"occupied":"true","facing":"east"
                }))
            );
            assert!(rule.keeps_poi("minecraft:red_bed", properties(&state)));
        }
        Ok(())
    }

    #[test]
    fn face_and_growth_patches_validate_their_own_schema() -> Result<()> {
        for (id, field) in [
            ("observer", "facing:vertical"),
            ("ladder", "facing:up"),
            ("vine", "down:'true'"),
            ("fire", "age:'16'"),
            ("fire", "down:'true'"),
            ("chorus_plant", "waterlogged:'false'"),
            ("red_mushroom_block", "north:true"),
            ("mushroom_stem", "east:'1'"),
            ("sculk_vein", "distance:'1'"),
            ("glow_lichen", "south:side"),
            ("scaffolding", "distance:'8'"),
            ("pointed_dripstone", "vertical_direction:west"),
            ("pointed_dripstone", "thickness:top"),
            ("bamboo", "age:'2'"),
            ("bamboo", "leaves:medium"),
        ] {
            let rule = format!("{id}={{Name:{id},Properties:{{{field}}}}}");
            assert!(Replacements::parse(&rule).is_err(), "{rule}");
        }
        // Other namespaces and unrelated replacements still accept literal states.
        for from in ["mod:vine", "minecraft:stone"] {
            let to = if from == "mod:vine" {
                from
            } else {
                "minecraft:vine"
            };
            let rules = Replacements::parse(&format!(
                "'{from}'={{Name:'{to}',Properties:{{down:'true'}}}}"
            ))?;
            let old = nbt!({"Name":from,"Properties":{"east":"true"}});
            let output = rules.named[from].value(Format::Classic, &old)?;
            assert_eq!(properties(&output), Some(&nbt!({"down":"true"})));
        }
        Ok(())
    }

    #[test]
    fn campfire_edits_require_explicit_drainage_or_extinguishing() -> Result<()> {
        let change = |old: &Value, props: &str| -> Result<Value> {
            let rules = Replacements::parse(&format!(
                "campfire={{Name:campfire,Properties:{{{props}}}}}"
            ))?;
            rules.named["minecraft:campfire"].value(Format::Classic, old)
        };
        let dry =
            nbt!({"Name":"minecraft:campfire","Properties":{"waterlogged":"false","lit":"true"}});
        let wet =
            nbt!({"Name":"minecraft:campfire","Properties":{"waterlogged":"true","lit":"false"}});
        assert!(change(&wet, "lit:'true'").is_err());
        assert!(change(&dry, "waterlogged:'true'").is_err());
        assert!(change(&nbt!({"Name":"minecraft:campfire"}), "waterlogged:'true'").is_err());
        assert_eq!(change(&dry, "waterlogged:'true',lit:'false'")?, wet);
        assert_eq!(change(&wet, "waterlogged:'false',lit:'true'")?, dry);
        Ok(())
    }

    #[test]
    fn storage_edits_validate_faces_flags_and_block_families() -> Result<()> {
        for (name, prop) in [
            ("bee_nest", "honey_level:'6'"),
            ("beehive", "facing:down"),
            ("soul_campfire", "signal_fire:'1'"),
            ("oak_shelf", "side_chain:middle"),
            ("cherry_shelf", "facing:up"),
            (
                "waxed_exposed_copper_golem_statue",
                "copper_golem_pose:walking",
            ),
            ("hopper", "facing:up"),
            ("furnace", "facing:down"),
            ("smoker", "lit:'1'"),
            ("blast_furnace", "lit:'FALSE'"),
            ("dispenser", "powered:'true'"),
            ("dropper", "triggered:'on'"),
            ("barrel", "open:'yes'"),
            ("brewing_stand", "has_bottle_3:'false'"),
        ] {
            let rule = format!("{name}={{Name:{name},Properties:{{{prop}}}}}");
            assert!(Replacements::parse(&rule).is_err(), "{rule}");
        }
        for (from, to) in [
            ("mod:oak_shelf", "mod:oak_shelf"),
            ("minecraft:unknown_shelf", "minecraft:unknown_shelf"),
            ("campfire", "beehive"),
            ("beehive", "birch_shelf"),
            ("mod:furnace", "mod:furnace"),
            ("mod:hopper", "hopper"),
            ("dropper", "hopper"),
            ("barrel", "furnace"),
        ] {
            let rules = Replacements::parse(&format!(
                "'{from}'={{Name:'{to}',Properties:{{facing:south}}}}"
            ))?;
            let target = rules.named.values().next().unwrap();
            let old = nbt!({"Name":from,"Properties":{"facing":"east","custom":"foreign"}});
            let output = target.value(Format::Classic, &old)?;
            assert_eq!(properties(&output), Some(&nbt!({"facing":"south"})));
        }
        Ok(())
    }

    #[test]
    fn repeated_patch_preserves_unknown_tags_and_is_a_no_op() -> Result<()> {
        let rules = Replacements::parse("furnace={Name:furnace,Properties:{lit:'false'}}")?;
        let state = nbt!({"id":"minecraft:furnace","properties":{"lit":"true","facing":"east","custom":"value"},"extension":42});
        let Value::Compound(mut chunk) = nbt!({
            "sections":[{"Y":-1i8,"block_states":{"palette":[state]}}],
            "block_entities":[{"id":"minecraft:furnace","x":-1,"y":-1,"z":-1,"CookTime":12i16}]
        }) else {
            unreachable!()
        };
        let entities = chunk["block_entities"].clone();
        assert!(rules.replace(
            &mut chunk,
            5141,
            (-1, -1),
            false,
            &mut Records::default(),
            None
        )?);
        assert_eq!(chunk["block_entities"], entities);
        let expected = nbt!({"id":"minecraft:furnace","properties":{"lit":"false","facing":"east","custom":"value"},"extension":42});
        let Value::List(sections) = &chunk["sections"] else {
            unreachable!()
        };
        let states = super::super::get(&sections[0], "block_states").unwrap();
        assert_eq!(
            super::super::get(states, "palette"),
            Some(&nbt!([expected]))
        );
        let saved = chunk.clone();
        assert!(!rules.replace(
            &mut chunk,
            5141,
            (-1, -1),
            false,
            &mut Records::default(),
            None
        )?);
        assert_eq!(chunk, saved);
        Ok(())
    }
}
