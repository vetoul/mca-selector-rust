//! Preserve scheduled block updates and water ticks in waterlogged blocks.
//! Index only positions with relevant saved ticks. Verify the actual
//! source block before redirecting a tick, even for simultaneous swaps.
use super::{
    BlockChange, ChunkRules, NumericRules, Point, PropertyEdit, States, Tags, Target, get, name,
};
use crate::legacy;
use anyhow::Result;
use fastnbt::Value;
use std::{collections::HashMap, sync::Arc};

#[derive(PartialEq)]
enum Kind {
    Button,
    Plate,
    Weighted,
    Wire,
    Hook,
    Device,
    Repeater,
    Comparator,
    DetectorRail,
    Leaves,
    Brushable,
    LightningRod,
}

pub(super) fn brushable(id: &str) -> bool {
    matches!(
        id.strip_prefix("minecraft:").unwrap_or(id),
        "suspicious_sand" | "suspicious_gravel"
    )
}

pub(super) fn lightning_rod(name: &str) -> bool {
    matches!(
        name.strip_prefix("waxed_").unwrap_or(name),
        "lightning_rod"
            | "exposed_lightning_rod"
            | "weathered_lightning_rod"
            | "oxidized_lightning_rod"
    )
}

fn kind(id: &str) -> Option<Kind> {
    match id.strip_prefix("minecraft:").unwrap_or(id) {
        "tripwire" => Some(Kind::Wire),
        "tripwire_hook" => Some(Kind::Hook),
        "detector_rail" => Some(Kind::DetectorRail),
        "dispenser" | "dropper" => Some(Kind::Device),
        "repeater" | "powered_repeater" | "unpowered_repeater" => Some(Kind::Repeater),
        "comparator" | "powered_comparator" | "unpowered_comparator" => Some(Kind::Comparator),
        _ if brushable(id) => Some(Kind::Brushable),
        name if lightning_rod(name) => Some(Kind::LightningRod),
        _ if id.ends_with("_leaves") => Some(Kind::Leaves),
        _ if id.ends_with("_button") => Some(Kind::Button),
        _ if id.ends_with("_weighted_pressure_plate") => Some(Kind::Weighted),
        _ if id.ends_with("_pressure_plate") => Some(Kind::Plate),
        _ => None,
    }
}

pub(super) fn compatible(from: &str, to: &str) -> bool {
    kind(from).is_some_and(|group| Some(group) == kind(to))
}

// Numeric saves store some devices under different registry keys and
// metadata aliases. Keep this grouping out of named palette conversions.
#[derive(PartialEq)]
enum NumericControl {
    Detector,
    Torch,
    Dust,
}

fn numeric_control(id: &str) -> Option<NumericControl> {
    match id.strip_prefix("minecraft:").unwrap_or(id) {
        "daylight_detector" | "daylight_detector_inverted" => Some(NumericControl::Detector),
        "redstone_torch" | "redstone_wall_torch" | "unlit_redstone_torch" => {
            Some(NumericControl::Torch)
        }
        "redstone_wire" | "redstone_dust" => Some(NumericControl::Dust),
        _ => None,
    }
}

// An observer schedules both edges of a pulse. An update on another
// vanilla block may also be independent of the particular field we edit.
// Do not transfer these ticks between IDs or to a replacement block entity.
fn keeps_own_update(rule: &Target) -> bool {
    rule.change == BlockChange::Same
        && rule.state.tile.is_none()
        && (matches!(rule.edit, PropertyEdit::Vanilla)
            || (matches!(rule.edit, PropertyEdit::Control)
                && rule.state.name == "minecraft:observer"))
}

pub(super) fn needs_index(from: &str, to: &Target) -> bool {
    if keeps_own_update(to) {
        return true;
    }
    if let Some(control) = numeric_control(from) {
        return numeric_control(&to.state.name) == Some(control);
    }
    compatible(from, &to.state.name)
        && (to.state.props.is_none()
            || matches!(
                kind(from),
                Some(
                    Kind::Button
                        | Kind::Plate
                        | Kind::Weighted
                        | Kind::Wire
                        | Kind::Hook
                        | Kind::Repeater
                        | Kind::Comparator
                        | Kind::DetectorRail
                        | Kind::Leaves
                        | Kind::LightningRod
                )
            ))
}

// An explicit edit can change the mount of a pressed control without
// releasing it. Only an existing, still-active control can pass an update
// to its replacement. Never synthesize a timer for a newly powered block.
fn active_state(state: u16) -> bool {
    let bits = state & 15;
    match state >> 4 {
        28 | 77 | 131 | 143 => bits & 8 != 0,
        70 | 72 | 132 => bits & 1 != 0,
        147 | 148 => bits != 0,
        _ => false,
    }
}

fn active_properties(id: &str, props: Option<&Value>) -> bool {
    let Some(props) = props.filter(|_| crate::heights::known_block(id)) else {
        return false;
    };
    match kind(id) {
        Some(
            Kind::Button
            | Kind::Plate
            | Kind::Wire
            | Kind::Hook
            | Kind::DetectorRail
            | Kind::LightningRod,
        ) => get(props, "powered").and_then(Value::as_str) == Some("true"),
        Some(Kind::Weighted) => get(props, "power")
            .and_then(Value::as_str)
            .and_then(|v| v.parse::<u8>().ok())
            .is_some_and(|n| (1..=15).contains(&n)),
        _ => false,
    }
}

fn stays_active(from: &str, props: Option<&Value>, rule: &Target) -> bool {
    if !active_properties(from, props) {
        return false;
    }
    let edits = rule.state.props.as_ref();
    // A partial mount, connection, water or rail edit inherits the old signal.
    // A complete replacement must supply its own signal. In particular,
    // a weighted plate uses "power" and an explicit zero cancels its tick.
    if rule.merges_properties()
        && edits.is_some_and(|p| get(p, "powered").is_none() && get(p, "power").is_none())
    {
        return true;
    }
    active_properties(&rule.state.name, edits)
}

pub(super) fn keep_named_update(from: &str, props: Option<&Value>, rule: &Target) -> bool {
    if keeps_own_update(rule) {
        return true;
    }
    if !compatible(from, &rule.state.name) {
        return false;
    }
    // Diodes and leaves may have pending updates independent of power or water.
    rule.inherits_placement()
        || matches!(rule.edit, PropertyEdit::Diode | PropertyEdit::Leaves { .. })
        || stays_active(from, props, rule)
}

enum Change {
    Named { from: Box<str>, to: Arc<Target> },
    Numeric { from: u16, to: u16 },
}

// Before flattening the registry used wooden_ instead of oak_.
fn old_name(id: u16) -> Option<&'static str> {
    Some(match id {
        23 => "dispenser",
        28 => "detector_rail",
        51 => "fire",
        55 => "redstone_wire",
        70 => "stone_pressure_plate",
        72 => "wooden_pressure_plate",
        75 => "unlit_redstone_torch",
        76 => "redstone_torch",
        77 => "stone_button",
        93 => "unpowered_repeater",
        94 => "powered_repeater",
        131 => "tripwire_hook",
        132 => "tripwire",
        137 => "command_block",
        143 => "wooden_button",
        147 => "light_weighted_pressure_plate",
        148 => "heavy_weighted_pressure_plate",
        149 => "unpowered_comparator",
        150 => "powered_comparator",
        151 => "daylight_detector",
        158 => "dropper",
        178 => "daylight_detector_inverted",
        210 => "repeating_command_block",
        211 => "chain_command_block",
        218 => "observer",
        _ => return None,
    })
}

fn keep_numeric_update(state: u16, next: u16, explicit: bool) -> bool {
    let (from, to) = (state >> 4, next >> 4);
    // Metadata edits can leave a pending update on the same block.
    // Switching a torch's lit ID or a command block's mode changes its ID.
    if from == to && matches!(from, 51 | 55 | 75 | 76 | 137 | 210 | 211 | 218) {
        return true;
    }
    // Daylight detectors and diodes can have a pending update even when unpowered.
    // Keep only the original device's update, including across ID changes.
    if matches!(
        (from, to),
        (151 | 178, 151 | 178) | (93 | 94, 93 | 94) | (149 | 150, 149 | 150)
    ) {
        return true;
    }
    (!explicit || (active_state(state) && active_state(next)))
        && old_name(from)
            .zip(old_name(to))
            .is_some_and(|(a, b)| compatible(a, b))
}

#[derive(Default)]
struct Updates {
    block: Option<Change>,
    keep_water: bool,
}

fn water_tick(tick: &Value) -> bool {
    matches!(
        get(tick, "i").and_then(Value::as_str),
        Some("minecraft:water" | "water")
    )
}

pub(super) fn waterlogged(props: Option<&Value>) -> bool {
    props
        .and_then(|p| get(p, "waterlogged"))
        .and_then(Value::as_str)
        == Some("true")
}

// A water tick belongs to the fluid at this position. A partial state
// edit can inherit the wet flag even when other properties are explicit.
pub(super) fn carries_water(rule: &Target) -> bool {
    rule.inherits_placement()
        || waterlogged(rule.state.props.as_ref())
        || (rule.edit.can_inherit_water()
            && rule
                .state
                .props
                .as_ref()
                .and_then(|p| get(p, "waterlogged"))
                .is_none())
}

#[derive(Default)]
pub(super) struct ControlTicks(HashMap<i32, HashMap<usize, Updates>>);

impl ControlTicks {
    pub fn read(t: &Tags, chunk: Point, rules: &ChunkRules<'_>) -> Self {
        let mut ticks = Self::default();
        for key in ["TileTicks", "block_ticks", "LiquidTicks", "fluid_ticks"] {
            let fluid = matches!(key, "LiquidTicks" | "fluid_ticks");
            if (fluid && !rules.check_water_ticks) || (!fluid && !rules.changes_controls) {
                continue;
            }
            let Some(Value::List(records)) = t.get(key) else {
                continue;
            };
            for record in records {
                let relevant = if fluid {
                    water_tick(record)
                } else {
                    match get(record, "i") {
                        Some(Value::String(id)) => {
                            // Restrict the index to edited IDs, plus historical
                            // aliases. Bare IDs get verified against the actual
                            // block when the tick is applied.
                            !id.contains(':')
                                || rules.get(id).is_some()
                                || kind(id).is_some()
                                || numeric_control(id).is_some()
                        }
                        Some(Value::Int(id)) => {
                            u16::try_from(*id).ok().and_then(old_name).is_some()
                        }
                        _ => false,
                    }
                };
                if !relevant {
                    continue;
                }
                let coord = |k| i32::try_from(get(record, k)?.as_i64()?).ok();
                let (Some(x), Some(y), Some(z)) = (coord("x"), coord("y"), coord("z")) else {
                    continue;
                };
                if (x >> 4, z >> 4) == chunk {
                    let i = ((y & 15) * 256 + (z & 15) * 16 + (x & 15)) as usize;
                    ticks.0.entry(y >> 4).or_default().entry(i).or_default();
                }
            }
        }
        ticks
    }

    pub fn named(
        &mut self,
        y: i32,
        states: &States<'_>,
        rules: &[Option<(&Arc<Target>, bool)>],
    ) -> Result<()> {
        if let Some(slots) = self.0.get_mut(&y) {
            for (&i, change) in slots {
                let old = states.index(i)?;
                if let Some((rule, _)) = rules[old]
                    && let Some(from) = name(&states.palette[old])
                {
                    let props = super::properties(&states.palette[old]);
                    change.keep_water = waterlogged(props) && carries_water(rule);
                    if keep_named_update(from, props, rule) {
                        change.block = Some(Change::Named {
                            from: from.into(),
                            to: rule.clone(),
                        });
                    }
                }
            }
        }
        Ok(())
    }

    pub fn numeric(&mut self, y: i32, section: &legacy::Section<'_>, rules: &NumericRules) {
        if let Some(slots) = self.0.get_mut(&y) {
            for (&i, change) in slots {
                let state = section.state(i);
                let from = state >> 4;
                if let Some(rule) = rules.states.get(state as usize).and_then(Option::as_ref)
                    && let Some(next) = rule.state
                    && rule.target.state.tile.is_none()
                    && keep_numeric_update(state, next, rule.target.state.props.is_some())
                {
                    change.block = Some(Change::Numeric {
                        from,
                        to: next >> 4,
                    });
                }
            }
        }
    }

    pub fn keep_water(&self, section: i32, slot: usize, tick: &Value) -> bool {
        self.0
            .get(&section)
            .and_then(|slots| slots.get(&slot))
            .is_some_and(|updates| updates.keep_water && water_tick(tick))
    }

    pub fn redirect(&self, section: i32, slot: usize, tick: &mut Value) -> bool {
        let Some(change) = self
            .0
            .get(&section)
            .and_then(|slots| slots.get(&slot))
            .and_then(|updates| updates.block.as_ref())
        else {
            return false;
        };
        let Value::Compound(tags) = tick else {
            return false;
        };
        match (change, tags.get_mut("i")) {
            (Change::Numeric { from, to }, Some(Value::Int(id))) if *id == i32::from(*from) => {
                *id = i32::from(*to);
            }
            (Change::Numeric { from, to }, Some(Value::String(id))) => {
                // A filter group like "repeater" covers two numeric IDs.
                // Its placement default cannot identify an old scheduled tick.
                // The registry key "daylight_detector" identifies ID 151
                // in a saved tick, even though the filter spans both IDs.
                if old_name(*from) != Some(id.strip_prefix("minecraft:").unwrap_or(id)) {
                    let variants = legacy::variants(id);
                    if variants.is_empty() || variants.iter().any(|state| state >> 4 != *from) {
                        return false;
                    }
                }
                if from == to {
                    return true;
                }
                let Some(target) = old_name(*to) else {
                    return false;
                };
                *id = format!("minecraft:{target}");
            }
            (Change::Named { from, to }, Some(Value::String(id)))
                if id.strip_prefix("minecraft:").unwrap_or(id)
                    == from.strip_prefix("minecraft:").unwrap_or(from) =>
            {
                id.clone_from(&to.state.name);
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Records, Replacements};
    use super::*;
    use fastnbt::{ByteArray, nbt};

    #[test]
    fn brushable_swaps_keep_loot_and_redirect_only_matching_updates() -> Result<()> {
        let sand = "minecraft:suspicious_sand";
        let gravel = "minecraft:suspicious_gravel";
        let state = |id: &str| nbt!({"Name":id,"Properties":{"dusted":"2"}});
        let tick = |x: i32, id: &str| nbt!({"i":id,"x":x,"y":-1,"z":15,"t":7,"p":-1});
        let tiles = nbt!([
            {"id":"minecraft:brushable_block","x":-2,"y":-1,"z":15,
             "LootTable":"minecraft:archaeology/desert_pyramid","LootTableSeed":4294967299i64},
            {"id":"minecraft:brushable_block","x":-1,"y":-1,"z":15,
             "item":{"id":"minecraft:diamond","count":1}}
        ]);
        let mut words = vec![0i64; 256];
        words[255] = 0x2100_0000_0000_0000;
        let Value::Compound(mut body) = nbt!({
            "sections":[{"Y":-1i8,"block_states":{
                "palette":[{"Name":"minecraft:air"},state(sand),state(gravel)],
                "data":fastnbt::LongArray::new(words)
            }}],
            "block_entities":tiles.clone(),
            "block_ticks":[tick(-2,"suspicious_sand"),tick(-2,gravel),tick(-1,gravel),tick(-1,"mod:suspicious_gravel"),tick(-3,sand)]
        }) else {
            unreachable!()
        };
        let swap = Replacements::parse(
            "suspicious_sand=suspicious_gravel,suspicious_gravel=suspicious_sand",
        )?;
        for (first, second) in [(gravel, sand), (sand, gravel)] {
            assert!(swap.replace(
                &mut body,
                4189,
                (-1, 0),
                false,
                &mut Records::default(),
                None
            )?);
            assert_eq!(body["block_entities"], tiles);
            assert_eq!(
                body["block_ticks"],
                nbt!([tick(-2, first), tick(-1, second), tick(-3, sand)])
            );
        }
        let plain = Replacements::parse("suspicious_sand=sand,suspicious_gravel=gravel")?;
        assert!(plain.replace(
            &mut body,
            4189,
            (-1, 0),
            false,
            &mut Records::default(),
            None
        )?);
        assert_eq!(body["block_ticks"], nbt!([tick(-3, sand)]));
        assert!(matches!(&body["block_entities"], Value::List(tiles) if tiles.is_empty()));
        Ok(())
    }

    #[test]
    fn weathering_a_rod_keeps_both_updates_without_accepting_stale_ticks() -> Result<()> {
        let old = "minecraft:lightning_rod";
        let new = "minecraft:waxed_weathered_lightning_rod";
        let tick = |id: &str| nbt!({"i":id,"x":-1,"y":-1,"z":15,"t":7,"p":-1,"custom":42i64});
        let water = tick("minecraft:water");
        let Value::Compound(mut body) = nbt!({
            "sections":[{"Y":-1i8,"block_states":{"palette":[{
                "Name":old,"Properties":{"facing":"west","powered":"true","waterlogged":"true"}
            }]}}],
            "block_ticks":[tick(old),tick(new),tick("mod:lightning_rod")],
            "fluid_ticks":[water.clone(),tick("mod:water"),tick("minecraft:lava")]
        }) else {
            unreachable!()
        };
        let edit = Replacements::parse("lightning_rod=waxed_weathered_lightning_rod")?;
        assert!(edit.replace(
            &mut body,
            4671,
            (-1, 0),
            false,
            &mut Records::default(),
            None
        )?);
        assert_eq!(body["block_ticks"], nbt!([tick(new)]));
        assert_eq!(body["fluid_ticks"], nbt!([water]));
        let edit = Replacements::parse("waxed_weathered_lightning_rod=stone")?;
        assert!(edit.replace(
            &mut body,
            4671,
            (-1, 0),
            false,
            &mut Records::default(),
            None
        )?);
        assert_eq!(body["block_ticks"], nbt!([]));
        assert_eq!(body["fluid_ticks"], nbt!([]));
        Ok(())
    }

    #[test]
    fn water_updates_follow_the_fluid_across_explicit_and_inherited_edits() -> Result<()> {
        let tick = nbt!({"i":"water","x":0,"y":0,"z":0,"t":3,"p":1,"extra":4294967299i64});
        let normal = Replacements::parse("lantern=soul_lantern")?;
        let dry = Replacements::parse(
            r#"lantern={Name:"minecraft:soul_lantern",Properties:{waterlogged:"false"}}"#,
        )?;
        let wet_swap =
            Replacements::parse("lantern={Name:soul_lantern,Properties:{waterlogged:'true'}}")?;
        let same = Replacements::parse(
            "lantern={Name:lantern,Properties:{hanging:'false',waterlogged:'true'}}",
        )?;
        let other = Replacements::parse(
            "lantern={Name:oak_slab,Properties:{type:top,waterlogged:'true'}}",
        )?;
        let omitted = Replacements::parse("lantern={Name:lantern,Properties:{hanging:'false'}}")?;
        let changed =
            Replacements::parse("lantern={Name:soul_lantern,Properties:{hanging:'false'}}")?;
        let slab = Replacements::parse("lantern={Name:oak_slab,Properties:{type:top}}")?;
        for (wet, edit, kept) in [
            ("true", &normal, true),
            ("false", &normal, false),
            ("true", &dry, false),
            ("true", &wet_swap, true),
            ("true", &same, true),
            ("true", &other, true),
            ("false", &same, false),
            ("false", &wet_swap, false),
            ("false", &other, false),
            // Omitting water inherits it only within the lantern family.
            ("true", &omitted, true),
            ("false", &omitted, false),
            ("true", &changed, true),
            ("false", &changed, false),
            ("true", &slab, false),
        ] {
            let Value::Compound(mut body) = nbt!({
                "sections":[{"Y":0i8,"block_states":{"palette":[{
                    "Name":"minecraft:lantern","Properties":{"hanging":"true","waterlogged":wet}
                }]}}],
                "fluid_ticks":[tick.clone(),{"i":"minecraft:lava","x":0,"y":0,"z":0},
                    {"i":"mod:water","x":0,"y":0,"z":0}]
            }) else {
                unreachable!()
            };
            assert!(edit.replace(
                &mut body,
                3465,
                (0, 0),
                false,
                &mut Records::default(),
                None
            )?);
            let expected = if kept { nbt!([tick.clone()]) } else { nbt!([]) };
            assert_eq!(body["fluid_ticks"], expected);
        }
        Ok(())
    }

    #[test]
    fn only_the_original_control_can_redirect_a_tick() -> Result<()> {
        let tick = |id: &str| nbt!({"i":id,"x":-1,"y":-1,"z":15,"t":11,"p":-2,"custom":13i64});
        let neighbor = nbt!({"i":"minecraft:oak_button","x":0,"y":-1,"z":15,"t":2,"p":1});
        let Value::Compound(mut body) = nbt!({
            "sections":[{"Y":-1i8,"block_states":{"palette":[{
                "Name":"minecraft:oak_button","Properties":{"face":"wall","facing":"east","powered":"true"}
            }]}}],
            "block_ticks":[tick("minecraft:stone_button"),tick("oak_button"),tick("mod:oak_button"),neighbor.clone()],
            "fluid_ticks":[tick("minecraft:water")]
        }) else {
            unreachable!()
        };
        let swap = Replacements::parse("oak_button=stone_button,stone_button=oak_button")?;
        assert!(swap.replace(
            &mut body,
            3465,
            (-1, 0),
            false,
            &mut Records::default(),
            None
        )?);
        assert_eq!(
            body["block_ticks"],
            nbt!([tick("minecraft:stone_button"), neighbor.clone()])
        );
        assert_eq!(body["fluid_ticks"], nbt!([]));
        let explicit = Replacements::parse(
            r#"stone_button={Name:"minecraft:oak_button",Properties:{powered:"false"}}"#,
        )?;
        assert!(explicit.replace(
            &mut body,
            3465,
            (-1, 0),
            false,
            &mut Records::default(),
            None
        )?);
        assert_eq!(body["block_ticks"], nbt!([neighbor]));
        Ok(())
    }

    #[test]
    fn turning_a_sensor_preserves_its_phase_signal_water_and_pending_updates() -> Result<()> {
        let id = "minecraft:calibrated_sculk_sensor";
        let tick = |name: &str| nbt!({"i":name,"x":0,"y":0,"z":0,"t":11,"p":1});
        let sensor = nbt!({"id":"minecraft:calibrated_sculk_sensor","x":0,"y":0,"z":0,
            "listener":{"event_delay":7}});
        let Value::Compound(mut body) = nbt!({
            "sections":[{"Y":0i8,"block_states":{"palette":[{
                "id":id,"properties":{"facing":"north","power":"8","sculk_sensor_phase":"active","waterlogged":"true"}
            }]}}],
            "block_entities":[sensor.clone()],
            "block_ticks":[tick(id),tick("minecraft:sculk_sensor")],
            "fluid_ticks":[tick("minecraft:water")]
        }) else {
            unreachable!()
        };
        let rules = Replacements::parse(
            "calibrated_sculk_sensor={Name:calibrated_sculk_sensor,Properties:{facing:east}}",
        )?;
        assert!(rules.replace(
            &mut body,
            5141,
            (0, 0),
            false,
            &mut Records::default(),
            None
        )?);
        assert_eq!(body["block_ticks"], nbt!([tick(id)]));
        assert_eq!(body["fluid_ticks"], nbt!([tick("minecraft:water")]));
        assert_eq!(body["block_entities"], nbt!([sensor]));
        let Value::List(sections) = &body["sections"] else {
            unreachable!()
        };
        let state = get(&sections[0], "block_states").unwrap();
        assert_eq!(
            get(state, "palette"),
            Some(&nbt!([{
                "id":id,"properties":{"facing":"east","power":"8","sculk_sensor_phase":"active","waterlogged":"true"}
            }]))
        );
        Ok(())
    }

    #[test]
    fn draining_scaffolding_only_cancels_the_fluid_update() -> Result<()> {
        let id = "minecraft:scaffolding";
        let tick = |name: &str| nbt!({"i":name,"x":-1,"y":-1,"z":-1,"t":9,"p":-2,"extra":7i64});
        let Value::Compound(mut body) = nbt!({
            "sections":[{"Y":-1i8,"block_states":{"palette":[{
                "Name":id,"Properties":{"bottom":"true","distance":"5","waterlogged":"true"}
            }]}}],
            "block_ticks":[tick(id),tick("minecraft:observer"),tick("mod:scaffolding")],
            "fluid_ticks":[tick("minecraft:water"),tick("minecraft:lava")]
        }) else {
            unreachable!()
        };
        for (replacement, blocks, fluids) in [
            (
                "{Name:scaffolding,Properties:{distance:'7'}}",
                nbt!([tick(id)]),
                nbt!([tick("minecraft:water")]),
            ),
            (
                "{Name:scaffolding,Properties:{waterlogged:'false'}}",
                nbt!([tick(id)]),
                nbt!([]),
            ),
            (
                "{Name:observer,Properties:{facing:east}}",
                nbt!([]),
                nbt!([]),
            ),
        ] {
            let rules = Replacements::parse(&format!("scaffolding={replacement}"))?;
            assert!(rules.replace(
                &mut body,
                4189,
                (-1, -1),
                false,
                &mut Records::default(),
                None
            )?);
            assert_eq!(body["block_ticks"], blocks);
            assert_eq!(body["fluid_ticks"], fluids);
        }
        Ok(())
    }

    #[test]
    fn numeric_observers_keep_both_pulse_edges_and_reject_unrelated_ticks() -> Result<()> {
        let mut blocks = vec![0i8; 4096];
        blocks[..2].fill(218u8 as i8);
        let mut meta = vec![0i8; 2048];
        meta[0] = 0xa1u8 as i8;
        let tick = |x: i32, id: Value| nbt!({"x":x,"y":0,"z":0,"i":id,"t":x+1,"p":-1});
        let rise = tick(0, Value::Int(218));
        let fall = tick(1, Value::String("minecraft:observer".into()));
        let Value::Compound(mut body) = nbt!({
            "Sections":[{"Y":0i8,"Blocks":ByteArray::new(blocks),"Data":ByteArray::new(meta)}],
            "TileTicks":[rise.clone(),tick(0,Value::Int(51)),fall.clone(),tick(1,Value::String("mod:observer".into()))]
        }) else {
            unreachable!()
        };
        let rules = Replacements::parse("observer={Name:observer,Properties:{facing:east}}")?;
        assert!(rules.replace(&mut body, 1343, (0, 0), true, &mut Records::default(), None)?);
        assert_eq!(body["TileTicks"], nbt!([rise, fall]));
        let Value::List(sections) = &body["Sections"] else {
            unreachable!()
        };
        let section = &sections[0];
        let Some(Value::ByteArray(data)) = get(section, "Data") else {
            unreachable!()
        };
        assert_eq!(data[0] as u8, 0xd5);
        Ok(())
    }

    #[test]
    fn numeric_torch_and_wire_edits_keep_updates_only_for_the_same_device() -> Result<()> {
        let mut blocks = vec![0i8; 4096];
        blocks[..6].copy_from_slice(&[75, 76, 55, 75, 76, 55]);
        let mut meta = vec![0i8; 2048];
        meta[..3].copy_from_slice(&[0x22, 0x3f, 0x64]);
        let tick = |slot: i32, id: Value| nbt!({"x":slot-16,"y":0,"z":0,"i":id,"t":slot+27,"p":-2});
        let named = |slot, key: &str| tick(slot, Value::String(key.to_owned()));
        let expected = nbt!([
            tick(0, Value::Int(75)),
            tick(1, Value::Int(76)),
            tick(2, Value::Int(55)),
            named(3, "unlit_redstone_torch"),
            named(4, "minecraft:redstone_torch"),
            named(5, "minecraft:redstone_wire")
        ]);
        let Value::List(mut timers) = expected.clone() else {
            unreachable!()
        };
        timers.extend([
            named(0, "redstone_torch"),
            tick(1, Value::Int(75)),
            named(2, "tripwire"),
            named(3, "mod:unlit_redstone_torch"),
            named(4, "redstone_wire"),
            named(5, "minecraft:unlit_redstone_torch"),
        ]);
        let Value::Compound(mut body) = nbt!({
            "Sections":[{"Y":0i8,"Blocks":ByteArray::new(blocks),"Data":ByteArray::new(meta)}],
            "TileTicks":timers
        }) else {
            unreachable!()
        };
        let change = Replacements::parse(
            "redstone_wall_torch={Name:redstone_wall_torch,Properties:{facing:east}},redstone_dust={Name:redstone_wire,Properties:{power:'0'}}",
        )?;
        assert!(change.replace(
            &mut body,
            1343,
            (-1, 0),
            true,
            &mut Records::default(),
            None
        )?);
        assert_eq!(body["TileTicks"], expected);
        let remove = Replacements::parse("redstone_wall_torch=wall_torch,redstone_wire=air")?;
        assert!(remove.replace(
            &mut body,
            1343,
            (-1, 0),
            true,
            &mut Records::default(),
            None
        )?);
        assert_eq!(body["TileTicks"], nbt!([]));
        Ok(())
    }

    #[test]
    fn detector_inversion_preserves_signal_tile_and_only_the_matching_update() -> Result<()> {
        let section = |id: u8, power: u8| {
            let mut blocks = vec![0i8; 4096];
            blocks[..2].fill(id as i8);
            let mut data = vec![0i8; 2048];
            data[0] = power as i8;
            nbt!([{"Y":0i8,"Blocks":ByteArray::new(blocks),"Data":ByteArray::new(data)}])
        };
        let tiles = nbt!([
            {"x":-16,"y":0,"z":0,"id":"minecraft:daylight_detector","extra":48i64},
            {"x":-15,"y":0,"z":0,"id":"DLDetector","extra":[1,2,3]}
        ]);
        let tick = |x: i32, id: Value| nbt!({"x":x,"y":0,"z":0,"i":id,"t":179,"p":-2});
        let named = |id: &str| tick(-15, Value::String(id.to_owned()));
        let Value::Compound(mut body) = nbt!({
            "Sections":section(151,0xf0), "TileEntities":tiles.clone(),
            "TileTicks":[tick(-16,Value::Int(151)), named("daylight_detector"),
                tick(-16,Value::Int(178)), named("minecraft:daylight_detector_inverted"),
                named("mod:daylight_detector"),named("minecraft:comparator")]
        }) else {
            unreachable!()
        };
        for (rule, id, power, key) in [
            (
                "daylight_detector=daylight_detector_inverted",
                178,
                0xf0,
                "minecraft:daylight_detector_inverted",
            ),
            (
                "daylight_detector={Name:daylight_detector,Properties:{power:'4'}}",
                178,
                0x44,
                "minecraft:daylight_detector_inverted",
            ),
            (
                "daylight_detector={Name:daylight_detector,Properties:{inverted:'false',power:'0'}}",
                151,
                0,
                "minecraft:daylight_detector",
            ),
        ] {
            assert!(Replacements::parse(rule)?.replace(
                &mut body,
                1343,
                (-1, 0),
                true,
                &mut Records::default(),
                None
            )?);
            assert_eq!(body["Sections"], section(id, power));
            assert_eq!(body["TileEntities"], tiles);
            assert_eq!(
                body["TileTicks"],
                nbt!([tick(-16, Value::Int(i32::from(id))), named(key)])
            );
        }
        assert!(Replacements::parse("daylight_detector=stone")?.replace(
            &mut body,
            1343,
            (-1, 0),
            true,
            &mut Records::default(),
            None
        )?);
        assert_eq!(body["TileEntities"], nbt!([]));
        assert_eq!(body["TileTicks"], nbt!([]));
        Ok(())
    }

    #[test]
    fn named_diode_patches_preserve_settings_records_and_matching_ticks() -> Result<()> {
        let comparator = "minecraft:comparator";
        let repeater = "minecraft:repeater";
        let tick = |x, id: &str| nbt!({"x":x,"y":0,"z":0,"i":id,"t":13,"p":-1});
        let tiles = nbt!([{"id":comparator,"x":0,"y":0,"z":0,"OutputSignal":9,"extra":23i64}]);
        let mut words = vec![0i64; 256];
        words[0] = 0x21;
        let Value::Compound(mut body) = nbt!({
            "sections":[{"Y":0i8,"block_states":{
                "palette":[{"Name":"minecraft:air"},
                    {"Name":comparator,"Properties":{"mode":"subtract","facing":"east","powered":"false"},"ext":4i64},
                    {"Name":repeater,"Properties":{"delay":"4","locked":"true","facing":"west","powered":"true"}}],
                "data":fastnbt::LongArray::new(words)
            }}],
            "block_entities":tiles.clone(),
            "block_ticks":[tick(0,"comparator"),tick(1,repeater),tick(1,comparator),
                tick(0,"mod:comparator"),tick(2,"stone")]
        }) else {
            unreachable!()
        };
        let rules = Replacements::parse(
            "comparator={Name:comparator,Properties:{mode:compare}},\
             repeater={Name:repeater,Properties:{delay:'2',powered:'false'}}",
        )?;
        assert!(rules.replace(
            &mut body,
            3465,
            (0, 0),
            false,
            &mut Records::default(),
            None
        )?);
        let Value::List(sections) = &body["sections"] else {
            unreachable!()
        };
        let Value::Compound(section) = &sections[0] else {
            unreachable!()
        };
        let states = States::read(section)?.unwrap();
        assert_eq!(
            states.palette[states.index(0)?],
            nbt!({
                "Name":comparator,"Properties":{"mode":"compare","facing":"east","powered":"false"},"ext":4i64
            })
        );
        assert_eq!(
            states.palette[states.index(1)?],
            nbt!({
                "Name":repeater,"Properties":{"delay":"2","locked":"true","facing":"west","powered":"false"}
            })
        );
        assert_eq!(body["block_entities"], tiles);
        assert_eq!(
            body["block_ticks"],
            nbt!([tick(0, comparator), tick(1, repeater), tick(2, "stone")])
        );
        let edited = body.clone();
        assert!(!rules.replace(
            &mut body,
            3465,
            (0, 0),
            false,
            &mut Records::default(),
            None
        )?);
        assert_eq!(body, edited);
        Ok(())
    }

    #[test]
    fn diode_property_validation_is_limited_to_the_matching_vanilla_block() {
        for (block, prop) in [
            ("comparator", "mode:off"),
            ("comparator", "delay:'1'"),
            ("repeater", "powered:yes"),
            ("repeater", "facing:up"),
            ("repeater", "delay:'5'"),
            ("repeater", "mode:compare"),
        ] {
            let rule = format!("{block}={{Name:{block},Properties:{{{prop}}}}}");
            assert!(Replacements::parse(&rule).is_err(), "{rule}");
        }
        assert!(
            Replacements::parse("mod:repeater={Name:'mod:repeater',Properties:{delay:'5'}}")
                .is_ok()
        );
    }

    #[test]
    fn numeric_diode_swaps_keep_settings_records_and_matching_ticks() -> Result<()> {
        let mut blocks = vec![0i8; 4096];
        blocks[..4].copy_from_slice(&[93, 94, 149u8 as i8, 150u8 as i8]);
        // Delay 4 and delay 2, then subtract mode with both flag values.
        let mut data = vec![0i8; 2048];
        data[..2].copy_from_slice(&[0x7d, 0xf4u8 as i8]);
        let section = |ids| nbt!([{"Y":0i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(data.clone())}]);
        let tile = |x: i32| nbt!({"x":x,"y":0,"z":0,"id":"minecraft:comparator","OutputSignal":x+5,"extra":23i64});
        let tiles = nbt!([tile(-14), tile(-13)]);
        let tick = |x: i32, id: Value| nbt!({"x":x,"y":0,"z":0,"i":id,"t":4,"p":-2});
        let named = |x, id: &str| tick(x, Value::String(format!("minecraft:{id}")));
        let Value::Compound(mut body) = nbt!({
            "Sections":section(blocks.clone()),"TileEntities":tiles.clone(),
            "TileTicks":[tick(-16,Value::Int(93)),named(-15,"powered_repeater"),
                named(-14,"unpowered_comparator"),tick(-13,Value::Int(150)),
                tick(-16,Value::Int(94)),named(-14,"powered_comparator"),
                named(-16,"repeater"),named(-14,"comparator"),
                tick(-13,Value::String("mod:powered_comparator".into()))]
        }) else {
            unreachable!()
        };
        let swap = Replacements::parse(
            "unpowered_repeater=powered_repeater,powered_repeater=unpowered_repeater,\
             unpowered_comparator=powered_comparator,powered_comparator=unpowered_comparator",
        )?;
        for (first, second, third, fourth) in [
            (94, "unpowered_repeater", "powered_comparator", 149),
            (93, "powered_repeater", "unpowered_comparator", 150),
        ] {
            assert!(swap.replace(
                &mut body,
                1343,
                (-1, 0),
                true,
                &mut Records::default(),
                None
            )?);
            blocks.swap(0, 1);
            blocks.swap(2, 3);
            assert_eq!(body["Sections"], section(blocks.clone()));
            assert_eq!(body["TileEntities"], tiles);
            assert_eq!(
                body["TileTicks"],
                nbt!([
                    tick(-16, Value::Int(first)),
                    named(-15, second),
                    named(-14, third),
                    tick(-13, Value::Int(fourth))
                ])
            );
        }
        // Both rising and falling edges can have scheduled updates.
        // Preserve the original comparator outputs even when clearing power.
        for (power, id, bits, target) in [
            ("true", 150, 0xfcu8, "powered_comparator"),
            ("false", 149, 0x74, "unpowered_comparator"),
        ] {
            let mut edited = body.clone();
            let rule = Replacements::parse(&format!(
                "comparator={{Name:comparator,Properties:{{powered:'{power}'}}}},\
                 repeater={{Name:repeater,Properties:{{delay:'1'}}}}"
            ))?;
            assert!(rule.replace(
                &mut edited,
                1343,
                (-1, 0),
                true,
                &mut Records::default(),
                None
            )?);
            let mut ids = blocks.clone();
            ids[2..4].fill(id as i8);
            let mut expected = data.clone();
            expected[..2].copy_from_slice(&[0x31, bits as i8]);
            assert_eq!(
                edited["Sections"],
                nbt!([{
                    "Y":0i8,"Blocks":ByteArray::new(ids),"Data":ByteArray::new(expected)
                }])
            );
            assert_eq!(edited["TileEntities"], tiles);
            assert_eq!(
                edited["TileTicks"],
                nbt!([
                    tick(-16, Value::Int(93)),
                    named(-15, "powered_repeater"),
                    named(-14, target),
                    tick(-13, Value::Int(id))
                ])
            );
        }
        let grouped =
            Replacements::parse("repeater=powered_repeater,comparator=unpowered_comparator")?;
        assert!(grouped.replace(
            &mut body,
            1343,
            (-1, 0),
            true,
            &mut Records::default(),
            None
        )?);
        blocks[0] = 94;
        blocks[3] = 149u8 as i8;
        assert_eq!(body["Sections"], section(blocks));
        assert_eq!(body["TileEntities"], tiles);
        assert_eq!(
            body["TileTicks"],
            nbt!([
                tick(-16, Value::Int(94)),
                named(-15, "powered_repeater"),
                named(-14, "unpowered_comparator"),
                tick(-13, Value::Int(149))
            ])
        );

        // An unrelated circuit element cannot inherit the old device's scheduled tick.
        let other = Replacements::parse("repeater=stone,comparator=powered_repeater")?;
        assert!(other.replace(
            &mut body,
            1343,
            (-1, 0),
            true,
            &mut Records::default(),
            None
        )?);
        assert_eq!(body["TileEntities"], nbt!([]));
        assert_eq!(body["TileTicks"], nbt!([]));
        Ok(())
    }

    #[test]
    fn numeric_reorientation_keeps_only_pending_releases() -> Result<()> {
        let mut blocks = vec![1i8; 4096];
        blocks[..6].copy_from_slice(&[77, 77, 77, 131u8 as i8, 132u8 as i8, 147u8 as i8]);
        let mut data = vec![0i8; 2048];
        // Pressed, idle, pressed, powered hook, powered wire, signal strength 7.
        data[..3].copy_from_slice(&[0x19, 0x9au8 as i8, 0x75]);
        let tick = |x: i32, id: Value| nbt!({"x":x,"y":0,"z":0,"i":id,"t":4,"p":1,"extra":9i64});
        let hook = tick(3, nbt!("tripwire_hook"));
        let wire = tick(4, nbt!(132));
        let Value::Compound(mut body) = nbt!({
            "Sections":[{"Y":0i8,"Blocks":ByteArray::new(blocks),"Data":ByteArray::new(data)}],
            "TileTicks":[tick(0,nbt!(77)),tick(0,nbt!(143)),tick(1,nbt!(77)),
                tick(2,nbt!("stone_button")),hook.clone(),wire.clone(),tick(5,nbt!(147))]
        }) else {
            unreachable!()
        };
        let edit = Replacements::parse(
            "stone_button={Name:oak_button,Properties:{facing:north,powered:'true'}},\
             tripwire_hook={Name:tripwire_hook,Properties:{attached:'true'}},\
             tripwire={Name:tripwire,Properties:{disarmed:'true'}},\
             light_weighted_pressure_plate={Name:heavy_weighted_pressure_plate,Properties:{power:'4'}}",
        )?;
        assert!(edit.replace(&mut body, 1343, (0, 0), true, &mut Records::default(), None)?);
        assert_eq!(
            body["TileTicks"],
            nbt!([
                tick(0, nbt!(143)),
                tick(2, nbt!("minecraft:wooden_button")),
                hook,
                wire,
                tick(5, nbt!(148))
            ])
        );
        let off = Replacements::parse(
            "oak_button={Name:oak_button,Properties:{powered:'false'}},\
             tripwire_hook={Name:tripwire_hook,Properties:{powered:'false'}},\
             tripwire={Name:tripwire,Properties:{powered:'false'}},\
             heavy_weighted_pressure_plate={Name:heavy_weighted_pressure_plate,Properties:{power:'0'}}",
        )?;
        assert!(off.replace(&mut body, 1343, (0, 0), true, &mut Records::default(), None)?);
        assert_eq!(body["TileTicks"], nbt!([]));
        Ok(())
    }

    #[test]
    fn a_pressed_button_keeps_its_release_when_only_the_mount_changes() -> Result<()> {
        for (was_on, now_on) in [("true", "true"), ("false", "true"), ("true", "false")] {
            let tick = nbt!({"x":0,"y":0,"z":0,"i":"minecraft:oak_button","t":9,"p":-1});
            let Value::Compound(mut body) = nbt!({
                "sections":[{"Y":0i8,"block_states":{"palette":[{
                    "Name":"minecraft:oak_button","Properties":{"face":"wall","facing":"east","powered":was_on}
                }]}}],
                "block_ticks":[tick.clone()]
            }) else {
                unreachable!()
            };
            let edit = Replacements::parse(&format!(
                "oak_button={{Name:oak_button,Properties:{{face:wall,facing:north,powered:'{now_on}'}}}}"
            ))?;
            assert!(edit.replace(
                &mut body,
                3465,
                (0, 0),
                false,
                &mut Records::default(),
                None
            )?);
            let expected = if was_on == "true" && now_on == "true" {
                nbt!([tick])
            } else {
                nbt!([])
            };
            assert_eq!(body["block_ticks"], expected);
        }
        Ok(())
    }

    #[test]
    fn numeric_ticks_respect_aliases_integer_ids_and_extended_blocks() -> Result<()> {
        let mut blocks = vec![0i8; 4096];
        blocks[..4].copy_from_slice(&[77, 143u8 as i8, 77, 147u8 as i8]);
        let mut data = vec![0i8; 2048];
        data[..2].copy_from_slice(&[0xadu8 as i8, 0xfbu8 as i8]);
        let mut add = vec![0i8; 2048];
        add[1] = 1;
        let array = |v| Value::ByteArray(ByteArray::new(v));
        let tick = |x: i32, id: Value| nbt!({"x":x,"y":0,"z":0,"i":id,"t":4,"p":1});
        let extended = tick(2, Value::Int(77));
        let Value::Compound(mut body) = nbt!({
            "Sections":[{"Y":0i8,"Blocks":array(blocks.clone()),"Data":array(data.clone()),"Add":array(add.clone())}],
            "TileTicks":[tick(0,Value::String("stone_button".into())),tick(0,Value::Int(143)),
                tick(1,Value::Int(143)),extended.clone(),tick(3,Value::String("minecraft:light_weighted_pressure_plate".into()))]
        }) else {
            unreachable!()
        };
        let edits = Replacements::parse(
            "stone_button=wooden_button,oak_button=stone_button,light_weighted_pressure_plate=stone_pressure_plate",
        )?;
        assert!(edits.replace(&mut body, 1343, (0, 0), true, &mut Records::default(), None)?);
        blocks.swap(0, 1);
        blocks[3] = 70;
        data[1] = 11;
        assert_eq!(
            body["Sections"],
            nbt!([{"Y":0i8,"Blocks":array(blocks),"Data":array(data),"Add":array(add)}])
        );
        assert_eq!(
            body["TileTicks"],
            nbt!([
                tick(0, Value::String("minecraft:wooden_button".into())),
                tick(1, Value::Int(77)),
                extended
            ])
        );
        Ok(())
    }
}
