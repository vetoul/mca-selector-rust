//! Block-state transitions for named palettes. Only known vanilla pairs
//! share a block entity. A suffix alone cannot establish compatibility.
use super::{Tags, Target, container_changes::ContainerChange, get, properties};
use anyhow::{Context, Result, ensure};
use fastnbt::Value;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Family<'a> {
    Command,
    Shulker,
    Shelf,
    Campfire,
    Hive,
    CopperStatue,
    Bed,
    Banner,
    Sign,
    HangingSign,
    Head(&'a str),
}

pub(super) fn family(id: &str) -> Option<(Family<'_>, bool)> {
    let name = id.strip_prefix("minecraft:")?;
    let kind = if matches!(
        name,
        "command_block" | "repeating_command_block" | "chain_command_block"
    ) {
        Family::Command
    } else if name == "shulker_box" || name.ends_with("_shulker_box") {
        Family::Shulker
    } else if name.ends_with("_shelf") {
        Family::Shelf
    } else if matches!(name, "campfire" | "soul_campfire") {
        Family::Campfire
    } else if matches!(name, "beehive" | "bee_nest") {
        Family::Hive
    } else if name.ends_with("copper_golem_statue") {
        Family::CopperStatue
    } else if name.ends_with("_bed")
        && matches!(super::Variant::named(name), Some(super::Variant::Bed(_)))
    {
        Family::Bed
    } else if name.ends_with("_banner") {
        Family::Banner
    } else if name.ends_with("_hanging_sign") {
        Family::HangingSign
    } else if name == "sign" || name.ends_with("_sign") {
        Family::Sign
    } else {
        let stem = name
            .strip_suffix("_head")
            .or_else(|| name.strip_suffix("_skull"))?;
        Family::Head(stem.strip_suffix("_wall").unwrap_or(stem))
    };
    let wall = name == "wall_sign" || name.contains("_wall_");
    crate::heights::known_block(id).then_some((kind, wall))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum BlockChange {
    Same,
    Compatible,
    // Keep the shape and placement, never an unrelated block entity.
    Material,
    Rail { plain: bool },
    WallTorch { redstone: bool },
    Container(ContainerChange),
    Mount { wall: bool, hanging: bool },
    Replace,
}

// Only vanilla blocks whose sole state property is the X, Y or Z axis.
// A stem suffix alone also matches crops, and smooth basalt has no axis.
fn pillar(id: &str) -> bool {
    let Some(name) = id.strip_prefix("minecraft:") else {
        return false;
    };
    name.ends_with("_log")
        || name.ends_with("_wood")
        || matches!(
            name,
            "quartz_pillar"
                | "purpur_pillar"
                | "calcite_pillar"
                | "bone_block"
                | "hay_block"
                | "basalt"
                | "polished_basalt"
                | "deepslate"
                | "infested_deepslate"
                | "bamboo_block"
                | "stripped_bamboo_block"
                | "muddy_mangrove_roots"
                | "crimson_stem"
                | "stripped_crimson_stem"
                | "warped_stem"
                | "stripped_warped_stem"
                | "crimson_hyphae"
                | "stripped_crimson_hyphae"
                | "warped_hyphae"
                | "stripped_warped_hyphae"
                | "ochre_froglight"
                | "verdant_froglight"
                | "pearlescent_froglight"
        )
}

// These plant states carry only their half. Pitcher crops and small
// dripleaves have other properties that must not transfer to a flower.
fn double_plant(id: &str) -> bool {
    matches!(
        id,
        "minecraft:sunflower"
            | "minecraft:lilac"
            | "minecraft:rose_bush"
            | "minecraft:peony"
            | "minecraft:tall_grass"
            | "minecraft:large_fern"
            | "minecraft:tall_seagrass"
            | "minecraft:pitcher_plant"
    )
}

// Only these plants share a complete state layout. A beetroot stops at
// age 3, bamboo saplings have no stage, and propagules can hang in water.
#[derive(PartialEq)]
enum PlantState {
    Age0To7,
    SaplingStage,
    AttachedFacing,
}

fn plant_state(id: &str) -> Option<PlantState> {
    match id.strip_prefix("minecraft:")? {
        "wheat" | "carrots" | "potatoes" | "melon_stem" | "pumpkin_stem" => {
            Some(PlantState::Age0To7)
        }
        "oak_sapling" | "spruce_sapling" | "birch_sapling" | "jungle_sapling"
        | "acacia_sapling" | "dark_oak_sapling" | "cherry_sapling" | "pale_oak_sapling"
        | "poplar_sapling" => Some(PlantState::SaplingStage),
        "attached_melon_stem" | "attached_pumpkin_stem" => Some(PlantState::AttachedFacing),
        _ => None,
    }
}

// Membership here means a change of material preserves *all* properties.
// In particular a jack o'lantern faces horizontally, and an empty or
// lava-filled cauldron has no level.
#[derive(PartialEq)]
enum Surface {
    Snowy,
    MushroomCap,
    FilledCauldron,
    Lantern,
    Chain,
    Grate,
    Bulb,
}

fn surface(id: &str) -> Option<Surface> {
    match id.strip_prefix("minecraft:")? {
        "grass_block" | "podzol" | "mycelium" => Some(Surface::Snowy),
        "brown_mushroom_block" | "red_mushroom_block" => Some(Surface::MushroomCap),
        "water_cauldron" | "powder_snow_cauldron" => Some(Surface::FilledCauldron),
        "lantern" | "soul_lantern" => Some(Surface::Lantern),
        "chain" | "iron_chain" => Some(Surface::Chain),
        name => {
            let name = name.strip_prefix("waxed_").unwrap_or(name);
            let plain = ["exposed_", "weathered_", "oxidized_"]
                .iter()
                .find_map(|age| name.strip_prefix(age))
                .unwrap_or(name);
            match plain {
                "copper_lantern" => Some(Surface::Lantern),
                "copper_chain" => Some(Surface::Chain),
                "copper_grate" => Some(Surface::Grate),
                "copper_bulb" => Some(Surface::Bulb),
                _ => None,
            }
        }
    }
}

impl BlockChange {
    pub(super) fn between(from: &str, to: &str) -> Self {
        if from == to {
            return Self::Same;
        }
        if let Some(change) = ContainerChange::between(from, to) {
            return Self::Container(change);
        }
        // Both archaeology blocks store the same hidden item or loot table.
        if super::control_ticks::brushable(from) && super::control_ticks::brushable(to) {
            return Self::Compatible;
        }
        // A missing level defaults to a source, including for falling fluid.
        if matches!(
            (from, to),
            ("minecraft:water", "minecraft:lava") | ("minecraft:lava", "minecraft:water")
        ) {
            return Self::Material;
        }
        let wall_torch = |id: &str| {
            matches!(
                id,
                "minecraft:wall_torch"
                    | "minecraft:redstone_wall_torch"
                    | "minecraft:soul_wall_torch"
                    | "minecraft:copper_wall_torch"
            )
        };
        if wall_torch(from) && wall_torch(to) {
            return Self::WallTorch {
                redstone: to == "minecraft:redstone_wall_torch",
            };
        }
        let input_rail =
            |id: &str| matches!(id, "minecraft:powered_rail" | "minecraft:activator_rail");
        let rail =
            |id: &str| input_rail(id) || matches!(id, "minecraft:rail" | "minecraft:detector_rail");
        if rail(from) && rail(to) {
            if input_rail(from) && input_rail(to) {
                return Self::Material;
            }
            return Self::Rail {
                plain: to == "minecraft:rail",
            };
        }
        let anvil = |id: &str| {
            matches!(
                id,
                "minecraft:anvil" | "minecraft:chipped_anvil" | "minecraft:damaged_anvil"
            )
        };
        let pumpkin =
            |id: &str| matches!(id, "minecraft:carved_pumpkin" | "minecraft:jack_o_lantern");
        let piston = |id: &str| matches!(id, "minecraft:piston" | "minecraft:sticky_piston");
        if (anvil(from) && anvil(to))
            || (piston(from) && piston(to))
            || surface(from).is_some_and(|state| surface(to) == Some(state))
            || (double_plant(from) && double_plant(to))
            || plant_state(from).is_some_and(|state| plant_state(to) == Some(state))
            || (pumpkin(from) && pumpkin(to))
        {
            return Self::Material;
        }
        // A candle on a cake carries only the flame. It cannot inherit
        // a cluster's count or waterlogging, even for the same dye.
        let candle = |id: &str| id == "minecraft:candle" || id.ends_with("_candle");
        let cake = |id: &str| id == "minecraft:candle_cake" || id.ends_with("_candle_cake");
        if ((pillar(from) && pillar(to))
            || super::control_ticks::compatible(from, to)
            || (candle(from) && candle(to))
            || (cake(from) && cake(to))
            || [
                "_door",
                "_trapdoor",
                "_fence_gate",
                "_stairs",
                "_slab",
                "_fence",
                "_wall",
                "_pane",
                "_bars",
                "_leaves",
                "_glazed_terracotta",
            ]
            .iter()
            .any(|suffix| from.ends_with(suffix) && to.ends_with(suffix)))
            && crate::heights::known_block(from)
            && crate::heights::known_block(to)
        {
            return Self::Material;
        }
        if let Some((kind, was_wall)) = family(from)
            && let Some((target, wall)) = family(to)
            && kind == target
        {
            if wall == was_wall {
                return Self::Compatible;
            }
            return Self::Mount {
                wall,
                hanging: kind == Family::HangingSign,
            };
        }
        Self::Replace
    }

    pub(super) fn inherited(self, original: &Value) -> Result<Option<Value>> {
        if let Self::WallTorch { redstone } = self {
            // A changed facing can leave the torch with no supporting block.
            // Only a redstone target understands the lit property.
            let props = match properties(original) {
                Some(Value::Compound(props)) => props,
                None => return Ok(None),
                _ => anyhow::bail!("invalid wall torch properties"),
            };
            let mut state = Tags::new();
            if let Some(facing) = props.get("facing") {
                ensure!(
                    matches!(facing.as_str(), Some("north" | "east" | "south" | "west")),
                    "invalid wall torch facing"
                );
                state.insert("facing".into(), facing.clone());
            }
            if redstone {
                state.insert("lit".into(), Value::String("true".into()));
            }
            return Ok(Some(Value::Compound(state)));
        }
        if let Self::Rail { plain } = self {
            let props = match properties(original) {
                Some(Value::Compound(props)) => props,
                None => return Ok(None),
                _ => anyhow::bail!("invalid rail properties"),
            };
            let mut state = Tags::new();
            if let Some(wet) = props.get("waterlogged") {
                state.insert("waterlogged".into(), wet.clone());
            }
            if let Some(shape) = props.get("shape") {
                let shape = match shape.as_str() {
                    Some(
                        "north_south" | "east_west" | "ascending_east" | "ascending_west"
                        | "ascending_north" | "ascending_south",
                    ) => shape.clone(),
                    // Only ordinary rails can turn. Use the target's
                    // default axis if the old shape cannot be represented.
                    _ => Value::String("north_south".into()),
                };
                state.insert("shape".into(), shape);
            }
            // Detector power measures occupancy, independent of input power.
            if !plain {
                state.insert("powered".into(), Value::String("false".into()));
            }
            return Ok(Some(Value::Compound(state)));
        }
        let Self::Mount { .. } = self else {
            return Ok(match self {
                Self::Compatible | Self::Material | Self::Container(_) => {
                    properties(original).cloned()
                }
                _ => None,
            });
        };
        let mut props = match properties(original) {
            None => Tags::new(),
            Some(Value::Compound(t)) => t.clone(),
            _ => anyhow::bail!("invalid properties for a change of mount"),
        };
        self.remount(&mut props, None)?;
        Ok(Some(Value::Compound(props)))
    }

    pub(super) fn remount(self, props: &mut Tags, edits: Option<&Tags>) -> Result<()> {
        let Self::Mount { wall, hanging } = self else {
            return Ok(());
        };
        // An explicit target direction can repair an invalid source. Still
        // remove properties that have no meaning on the new mount.
        if hanging {
            if wall {
                props.remove("attached");
            } else {
                props.insert("attached".into(), Value::String("false".into()));
            }
        }
        if edits.is_some_and(|e| e.contains_key(if wall { "facing" } else { "rotation" })) {
            props.remove(if wall { "rotation" } else { "facing" });
            return Ok(());
        }
        // Numeric and named rotations both count clockwise from south.
        const DIRECTIONS: [&str; 4] = ["south", "west", "north", "east"];
        if wall {
            let rotation = match props.remove("rotation") {
                Some(value) => value
                    .as_str()
                    .and_then(|s| s.parse::<usize>().ok())
                    .context("invalid rotation for a change of mount")?,
                None => 0,
            };
            ensure!(rotation < 16, "rotation must be between 0 and 15");
            let facing = DIRECTIONS[(rotation + 2) / 4 % 4];
            props.insert("facing".into(), Value::String(facing.into()));
        } else {
            let facing = props.remove("facing");
            let facing = match &facing {
                Some(value) => value.as_str().context("invalid wall facing")?,
                None => "north",
            };
            let index = DIRECTIONS
                .iter()
                .position(|&d| facing == d)
                .context("invalid wall facing")?;
            props.insert("rotation".into(), Value::String((index * 4).to_string()));
        }
        Ok(())
    }
}

// Minecraft indexes every state of each of these blocks under one POI type.
// A bed is different: only its head is a home. Unknown blocks still take the
// normal removal and section rescan path, including modded lookalikes.
fn poi_group(id: &str) -> Option<&str> {
    let name = id.strip_prefix("minecraft:")?;
    match name {
        "cauldron" | "water_cauldron" | "powder_snow_cauldron" | "lava_cauldron" => {
            Some("cauldron")
        }
        _ if super::control_ticks::lightning_rod(name) => Some("lightning_rod"),
        "barrel"
        | "blast_furnace"
        | "brewing_stand"
        | "cartography_table"
        | "composter"
        | "fletching_table"
        | "grindstone"
        | "lectern"
        | "loom"
        | "smithing_table"
        | "smoker"
        | "stonecutter"
        | "bell"
        | "beehive"
        | "bee_nest"
        | "lodestone"
        | "nether_portal"
        | "test_instance_block" => Some(name),
        _ => None,
    }
}

impl Target {
    pub(super) fn keeps_poi(&self, source: &str, props: Option<&Value>) -> bool {
        if let Some(group) = poi_group(source) {
            return poi_group(&self.state.name) == Some(group);
        }
        if !matches!(self.change, BlockChange::Same | BlockChange::Compatible)
            || !matches!(family(source), Some((Family::Bed, _)))
        {
            return false;
        }
        let Some(part) = props.and_then(|p| get(p, "part")).and_then(Value::as_str) else {
            return false;
        };
        matches!(part, "head" | "foot")
            && self
                .state
                .props
                .as_ref()
                .is_none_or(|new| match get(new, "part") {
                    Some(value) => value.as_str() == Some(part),
                    None => self.merges_properties(),
                })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Destination, PropertyEdit};
    use super::*;
    use fastnbt::nbt;

    #[test]
    fn only_related_finishes_inherit_the_state() {
        for (from, to) in [
            ("mycelium", "podzol"),
            ("grass_block", "mycelium"),
            ("water_cauldron", "powder_snow_cauldron"),
            ("soul_lantern", "waxed_exposed_copper_lantern"),
            ("lantern", "oxidized_copper_lantern"),
            ("iron_chain", "waxed_copper_chain"),
            ("chain", "iron_chain"),
            ("copper_grate", "weathered_copper_grate"),
            ("oxidized_copper_bulb", "waxed_weathered_copper_bulb"),
            ("waxed_exposed_lightning_rod", "lightning_rod"),
        ] {
            let a = format!("minecraft:{from}");
            let b = format!("minecraft:{to}");
            assert_eq!(BlockChange::between(&a, &b), BlockChange::Material);
            assert_eq!(BlockChange::between(&b, &a), BlockChange::Material);
            assert_eq!(
                BlockChange::between(&a, &format!("mod:{to}")),
                BlockChange::Replace
            );
        }
    }

    #[test]
    fn wall_torches_transfer_the_mount_but_only_redstone_has_power() -> Result<()> {
        let redstone = "minecraft:redstone_wall_torch";
        for name in [
            "minecraft:wall_torch",
            "minecraft:soul_wall_torch",
            "minecraft:copper_wall_torch",
        ] {
            let normal = BlockChange::between(redstone, name);
            let powered = BlockChange::between(name, redstone);
            for face in ["north", "south", "east", "west"] {
                let off = nbt!({"Properties": {"facing": face, "lit": "false"}});
                assert_eq!(normal.inherited(&off)?, Some(nbt!({"facing": face})));
                let wall = nbt!({"properties": {"facing": face}});
                assert_eq!(
                    powered.inherited(&wall)?,
                    Some(nbt!({"facing": face, "lit": "true"}))
                );
            }
            assert!(
                normal
                    .inherited(&nbt!({"Properties": {"facing": "up"}}))
                    .is_err()
            );
        }
        Ok(())
    }

    #[test]
    fn only_matching_vanilla_families_share_data() {
        for (a, b) in [
            ("minecraft:glass_pane", "mod:glass_pane"),
            ("minecraft:oak_slab", "minecraft:fake_slab"),
            ("minecraft:oak_slab", "minecraft:oak_stairs"),
            ("minecraft:oak_fence", "minecraft:oak_fence_gate"),
            ("minecraft:oak_fence", "minecraft:brick_wall"),
            ("minecraft:glass_pane", "minecraft:iron_bars"),
            ("minecraft:oak_door", "mod:oak_door"),
            ("minecraft:unknown_stairs", "minecraft:brick_stairs"),
            ("minecraft:iron_door", "minecraft:iron_trapdoor"),
            ("minecraft:oak_log", "minecraft:oak_stairs"),
            ("minecraft:oak_log", "minecraft:fake_log"),
            ("minecraft:oak_log", "mod:quartz_pillar"),
            ("minecraft:crimson_stem", "minecraft:melon_stem"),
            ("minecraft:basalt", "minecraft:smooth_basalt"),
            ("minecraft:oak_button", "minecraft:oak_pressure_plate"),
            ("minecraft:oak_button", "mod:stone_button"),
            ("minecraft:fake_button", "minecraft:stone_button"),
            (
                "minecraft:stone_pressure_plate",
                "minecraft:heavy_weighted_pressure_plate",
            ),
            (
                "minecraft:light_weighted_pressure_plate",
                "minecraft:oak_pressure_plate",
            ),
            ("minecraft:candle", "minecraft:blue_candle_cake"),
            ("minecraft:red_candle_cake", "minecraft:red_candle"),
            ("minecraft:blue_candle_cake", "minecraft:cake"),
            ("minecraft:red_candle", "minecraft:fake_candle"),
            ("mod:blue_candle", "minecraft:yellow_candle"),
            ("minecraft:water", "mod:lava"),
            ("minecraft:water", "minecraft:water_cauldron"),
            ("minecraft:lava_cauldron", "minecraft:water_cauldron"),
            ("minecraft:cauldron", "minecraft:powder_snow_cauldron"),
            ("minecraft:jack_o_lantern", "minecraft:lantern"),
            ("minecraft:copper_lantern", "minecraft:sea_lantern"),
            ("minecraft:grass_block", "minecraft:dirt"),
            ("minecraft:lightning_rod", "minecraft:fake_lightning_rod"),
            ("minecraft:copper_bulb", "minecraft:copper_grate"),
            ("minecraft:iron_chain", "minecraft:oak_log"),
            ("minecraft:lava_cauldron", "minecraft:lava"),
            ("minecraft:water", "minecraft:bubble_column"),
            ("minecraft:peony", "minecraft:pitcher_crop"),
            ("minecraft:wheat", "minecraft:beetroots"),
            ("minecraft:potatoes", "minecraft:torchflower_crop"),
            ("minecraft:melon_stem", "minecraft:attached_pumpkin_stem"),
            ("minecraft:melon_stem", "minecraft:warped_stem"),
            ("minecraft:pumpkin_stem", "minecraft:oak_sapling"),
            ("minecraft:wheat", "mod:carrots"),
            ("minecraft:oak_sapling", "minecraft:bamboo_sapling"),
            ("minecraft:oak_sapling", "minecraft:potted_birch_sapling"),
            ("minecraft:oak_sapling", "minecraft:mangrove_propagule"),
            ("minecraft:oak_sapling", "mod:birch_sapling"),
            ("minecraft:large_fern", "minecraft:small_dripleaf"),
            ("minecraft:tall_grass", "minecraft:short_grass"),
            ("minecraft:lilac", "mod:sunflower"),
            ("minecraft:oak_leaves", "mod:birch_leaves"),
            ("minecraft:oak_leaves", "minecraft:oak_log"),
            ("minecraft:fake_leaves", "minecraft:oak_leaves"),
            ("minecraft:wall_torch", "minecraft:torch"),
            ("minecraft:wall_torch", "mod:wall_torch"),
            ("minecraft:soul_wall_torch", "minecraft:fake_wall_torch"),
            ("minecraft:pumpkin", "minecraft:jack_o_lantern"),
            ("minecraft:anvil", "minecraft:custom_anvil"),
            ("minecraft:chipped_anvil", "mod:damaged_anvil"),
            (
                "minecraft:white_glazed_terracotta",
                "minecraft:white_terracotta",
            ),
            ("minecraft:chest", "mod:trapped_chest"),
            ("minecraft:suspicious_sand", "minecraft:sand"),
            ("minecraft:gravel", "minecraft:suspicious_gravel"),
            ("mod:suspicious_sand", "minecraft:suspicious_gravel"),
            ("minecraft:copper_chest", "minecraft:ender_chest"),
            ("minecraft:chest", "minecraft:fake_copper_chest"),
            ("mod:copper_chest", "minecraft:copper_chest"),
            ("minecraft:chest", "minecraft:smoker"),
            ("minecraft:blast_furnace", "minecraft:dispenser"),
            ("minecraft:smoker", "minecraft:campfire"),
            ("minecraft:oak_shelf", "minecraft:chiseled_bookshelf"),
            ("minecraft:oak_shelf", "minecraft:fake_shelf"),
            ("minecraft:campfire", "mod:soul_campfire"),
            ("minecraft:beehive", "mod:bee_nest"),
            (
                "minecraft:copper_golem_statue",
                "minecraft:fake_copper_golem_statue",
            ),
            ("minecraft:trapped_chest", "minecraft:ender_chest"),
            ("minecraft:barrel", "minecraft:chest"),
            ("minecraft:dispenser", "mod:dropper"),
            ("mod:dispenser", "minecraft:dropper"),
            ("minecraft:dropper", "minecraft:hopper"),
            ("minecraft:oak_sign", "mod:oak_sign"),
            ("minecraft:unknown_sign", "minecraft:birch_sign"),
            ("minecraft:oak_sign", "minecraft:oak_hanging_sign"),
            ("minecraft:oak_wall_sign", "minecraft:blue_wall_banner"),
            ("minecraft:player_head", "minecraft:dragon_wall_head"),
            ("minecraft:piston_head", "minecraft:player_head"),
            ("minecraft:piston", "minecraft:piston_head"),
            ("minecraft:moving_piston", "minecraft:piston"),
            ("mod:piston", "minecraft:sticky_piston"),
            ("minecraft:straw_bed", "minecraft:white_bed"),
            ("minecraft:red_bed", "minecraft:red_banner"),
            ("minecraft:shulker_box", "minecraft:fake_shulker_box"),
        ] {
            assert_eq!(
                BlockChange::between(a, b),
                BlockChange::Replace,
                "{a} to {b}"
            );
        }
        for (a, b) in [
            ("sign", "wall_sign"),
            ("cherry_sign", "oak_wall_sign"),
            ("black_banner", "white_wall_banner"),
            ("player_head", "player_wall_head"),
            ("wither_skeleton_skull", "wither_skeleton_wall_skull"),
        ] {
            let change = BlockChange::between(&format!("minecraft:{a}"), &format!("minecraft:{b}"));
            assert_eq!(
                change,
                BlockChange::Mount {
                    wall: true,
                    hanging: false
                }
            );
        }
    }

    #[test]
    fn material_only_changes_keep_the_state_without_preserving_block_entities() {
        for (a, b) in [
            ("oak_slab", "petrified_oak_slab"),
            ("oak_log", "quartz_pillar"),
            ("oak_button", "stone_button"),
            ("piston", "sticky_piston"),
            (
                "crimson_pressure_plate",
                "polished_blackstone_pressure_plate",
            ),
            (
                "heavy_weighted_pressure_plate",
                "light_weighted_pressure_plate",
            ),
            ("candle", "red_candle"),
            ("blue_candle", "white_candle"),
            ("candle_cake", "red_candle_cake"),
            ("blue_candle_cake", "green_candle_cake"),
            ("water", "lava"),
            ("lilac", "peony"),
            ("wheat", "carrots"),
            ("brown_mushroom_block", "red_mushroom_block"),
            ("potatoes", "pumpkin_stem"),
            ("melon_stem", "wheat"),
            ("attached_melon_stem", "attached_pumpkin_stem"),
            ("oak_sapling", "cherry_sapling"),
            ("pale_oak_sapling", "poplar_sapling"),
            ("large_fern", "pitcher_plant"),
            ("stripped_warped_hyphae", "crimson_stem"),
            ("stripped_bamboo_block", "muddy_mangrove_roots"),
            ("pearlescent_froglight", "infested_deepslate"),
            ("quartz_slab", "waxed_oxidized_cut_copper_slab"),
            ("oak_fence", "spruce_fence"),
            ("cobblestone_wall", "mossy_stone_brick_wall"),
            ("glass_pane", "red_stained_glass_pane"),
            ("white_stained_glass_pane", "green_stained_glass_pane"),
            ("iron_bars", "oxidized_copper_bars"),
            ("oak_leaves", "azalea_leaves"),
            ("mangrove_leaves", "red_poplar_leaves"),
            ("anvil", "damaged_anvil"),
            ("chipped_anvil", "damaged_anvil"),
            ("white_glazed_terracotta", "red_glazed_terracotta"),
        ] {
            for (from, to) in [(a, b), (b, a)] {
                assert_eq!(
                    BlockChange::between(&format!("minecraft:{from}"), &format!("minecraft:{to}")),
                    BlockChange::Material,
                    "{from} to {to}"
                );
            }
        }
    }

    fn literal_target(from: &str, to: &str, props: Option<Value>) -> Target {
        Target {
            state: Destination {
                name: to.to_owned(),
                props,
                tile: None,
            }
            .into(),
            change: BlockChange::between(from, to),
            edit: PropertyEdit::Literal,
        }
    }

    #[test]
    fn explicit_crop_age_overrides_inherited_growth() -> Result<()> {
        use super::super::Format;
        let target = literal_target("minecraft:wheat", "minecraft:carrots", None);
        let mature = nbt!({"id":"minecraft:wheat","properties":{"age":"7"}});
        assert_eq!(
            target.value(Format::Modern, &mature)?,
            nbt!({"id":"minecraft:carrots","properties":{"age":"7"}})
        );
        let target = literal_target(
            "minecraft:wheat",
            "minecraft:carrots",
            Some(nbt!({"age":"0"})),
        );
        assert_eq!(
            target.value(Format::Modern, &mature)?,
            nbt!({"id":"minecraft:carrots","properties":{"age":"0"}})
        );
        Ok(())
    }

    #[test]
    fn fluid_level_override_can_still_request_a_source() -> Result<()> {
        use super::super::Format;
        let target = literal_target("minecraft:water", "minecraft:lava", None);
        let old = nbt!({"Name":"minecraft:water","Properties":{"level":"11"}});
        assert_eq!(
            target.value(Format::Classic, &old)?,
            nbt!({"Name":"minecraft:lava","Properties":{"level":"11"}})
        );
        let target = literal_target(
            "minecraft:water",
            "minecraft:lava",
            Some(nbt!({"level":"0"})),
        );
        assert_eq!(
            target.value(Format::Classic, &old)?,
            nbt!({"Name":"minecraft:lava","Properties":{"level":"0"}})
        );
        Ok(())
    }

    #[test]
    fn every_double_plant_swap_keeps_both_halves() -> Result<()> {
        use super::super::Format;
        let plants = [
            "sunflower",
            "lilac",
            "rose_bush",
            "peony",
            "tall_grass",
            "large_fern",
            "tall_seagrass",
            "pitcher_plant",
        ]
        .map(|id| format!("minecraft:{id}"));
        for from in &plants {
            for to in plants.iter().filter(|to| *to != from) {
                let target = literal_target(from, to, None);
                for half in ["lower", "upper"] {
                    let old = nbt!({"Name":from.as_str(),"Properties":{"half":half}});
                    let expected = nbt!({"Name":to.as_str(),"Properties":{"half":half}});
                    assert_eq!(
                        target.value(Format::Classic, &old)?,
                        expected,
                        "{from} to {to}"
                    );
                    let old = nbt!({"id":from.as_str(),"properties":{"half":half}});
                    let expected = nbt!({"id":to.as_str(),"properties":{"half":half}});
                    assert_eq!(
                        target.value(Format::Modern, &old)?,
                        expected,
                        "{from} to {to}"
                    );
                }
                let old = nbt!({"Name":from.as_str(),"Properties":{"half":"upper"}});
                let target = literal_target(from, to, Some(nbt!({"half":"lower"})));
                assert_eq!(
                    target.value(Format::Classic, &old)?,
                    nbt!({"Name":to.as_str(),"Properties":{"half":"lower"}})
                );
            }
        }
        Ok(())
    }

    #[test]
    fn bed_occupancy_keeps_placement_and_home_even_when_recoloring() -> Result<()> {
        let source = "minecraft:red_bed";
        let target = |name: &str, props| {
            Target::resolve(
                source,
                Destination {
                    name: name.into(),
                    props: Some(props),
                    tile: None,
                }
                .into(),
            )
        };
        for name in [source, "minecraft:blue_bed"] {
            let edit = target(name, nbt!({"occupied":"false"}))?;
            assert_eq!(edit.settings_only(), name == source);
            for part in ["head", "foot"] {
                let old = nbt!({"id":source,"properties":{
                    "part":part,"occupied":"true","facing":"west","extension":"keep"
                }});
                let new = edit.value(super::super::Format::Modern, &old)?;
                assert_eq!(
                    new,
                    nbt!({"id":name,"properties":{
                        "part":part,"occupied":"false","facing":"west","extension":"keep"
                    }})
                );
                assert!(edit.keeps_poi(source, properties(&old)));
                assert!(!edit.changes_properties(properties(&new)));
            }
            assert!(!edit.keeps_poi(source, None));
            assert!(target(name, nbt!({"occupied":"yes"})).is_err());
            assert!(target(name, nbt!({"occupied":1})).is_err());
        }
        // Explicit placement and unrelated targets retain literal semantics.
        for name in [source, "mod:red_bed"] {
            let edit = target(name, nbt!({"part":"foot","occupied":"false"}))?;
            assert!(!edit.merges_properties());
            assert!(!edit.keeps_poi(source, Some(&nbt!({"part":"head"}))));
        }
        assert!(!target("mod:red_bed", nbt!({"occupied":"false"}))?.merges_properties());
        Ok(())
    }

    #[test]
    fn only_known_point_of_interest_states_can_share_records() {
        let same = |from: &str, to: &str| {
            let source = format!("minecraft:{from}");
            let name = format!("minecraft:{to}");
            literal_target(&source, &name, None).keeps_poi(&source, None)
        };
        assert!(same("water_cauldron", "powder_snow_cauldron"));
        assert!(same("waxed_oxidized_lightning_rod", "lightning_rod"));
        assert!(same("bell", "bell"));
        assert!(!same("beehive", "bee_nest"));
        assert!(!same("barrel", "lectern"));
        assert!(!same("red_bed", "blue_bed")); // missing bed part
        assert!(!same("unknown_cauldron", "cauldron"));
        assert!(!same("custom", "custom"));
    }

    #[test]
    fn malformed_mounts_cannot_silently_choose_a_direction() {
        let to_wall = BlockChange::between("minecraft:oak_sign", "minecraft:oak_wall_sign");
        let standing = BlockChange::between("minecraft:oak_wall_sign", "minecraft:oak_sign");
        for props in [nbt!({"rotation":"16"}), nbt!({"rotation":0}), nbt!("bad")] {
            assert!(to_wall.inherited(&nbt!({"Properties":props})).is_err());
        }
        assert!(
            standing
                .inherited(&nbt!({"properties":{"facing":"up"}}))
                .is_err()
        );
    }
}
