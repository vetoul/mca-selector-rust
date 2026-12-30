//! Resolve explicit named properties into pre-flattening IDs and metadata.
//! The caller supplies the usual placement (including inherited facing).
//! Accept only properties independently stored by a single legacy block.
//! Neighbor-derived properties such as stair shape cannot be written here.
use super::Tags;
use super::block_properties::{STRAIGHT_TRACKS, TRACKS};
use crate::legacy::tiles;

const HORIZONTAL: [&str; 4] = ["south", "west", "north", "east"];
const SIDES: [&str; 4] = ["north", "south", "west", "east"];
const FACES: [&str; 6] = ["down", "up", "north", "south", "west", "east"];
const WALL_FACES: [&str; 4] = ["east", "west", "south", "north"];
const AXES: [&str; 3] = ["y", "x", "z"];

fn index(options: &[&str], value: &str) -> Option<u16> {
    options
        .iter()
        .position(|&name| name == value)
        .map(|i| i as u16)
}

fn number(value: &str, min: u16, max: u16) -> Option<u16> {
    if !matches!(value.as_bytes(), [b'0'..=b'9'] | [b'1', b'0'..=b'5']) {
        return None;
    }
    let n = value.parse::<u16>().ok()?;
    (min..=max).contains(&n).then_some(n)
}

pub(super) fn head_orientation(wall: bool, props: &Tags) -> Option<u16> {
    if props.len() != 1 {
        return None;
    }
    if wall {
        Some(2 + index(&SIDES, props.get("facing")?.as_str()?)?)
    } else {
        number(props.get("rotation")?.as_str()?, 0, 15)
    }
}

fn flag(value: &str) -> Option<u16> {
    index(&["false", "true"], value)
}

// Follow FACES order. Cap tiles 1 through 9 run from northwest to
// southeast. A side-only stem uses 10, and 14 and 15 expose all faces.
fn mushroom_faces(state: u16) -> Option<[bool; 6]> {
    match state & 15 {
        0 => Some([false; 6]),
        n @ 1..=9 => {
            let (row, col) = ((n - 1) / 3, (n - 1) % 3);
            Some([false, true, row == 0, row == 2, col == 0, col == 2])
        }
        10 => Some([false, false, true, true, true, true]),
        14 | 15 => Some([true; 6]),
        _ => None,
    }
}

fn mushroom_state(base: u16, targets: &[u16], props: &Tags) -> Option<u16> {
    let mut faces = mushroom_faces(base)?;
    for (key, value) in props {
        faces[usize::from(index(&FACES, key)?)] = flag(value.as_str()?)? != 0;
    }
    // The target list keeps caps and stems separate. Both numeric IDs
    // can store stems, so keep the original ID for a stem property edit.
    targets
        .iter()
        .copied()
        .find(|&state| state >> 4 == base >> 4 && mushroom_faces(state) == Some(faces))
}

fn slab(source: Option<u16>, base: u16, targets: &[u16], value: &str) -> Option<u16> {
    let &first = targets.first()?;
    if !matches!(first >> 4, 44 | 126 | 182 | 205) {
        return None;
    }
    // The wooden_slab alias groups all six species, but its doubles
    // live under a separate ID. Moving between IDs must not turn every
    // double into oak. Specific targets still select their own material.
    if first >> 4 == 126 && targets == crate::legacy::variants("wooden_slab") {
        let species = match source {
            Some(old) if matches!(old >> 4, 125 | 126) && old & 7 < 6 => old & 7,
            _ => first & 7,
        };
        return match value {
            "bottom" => Some(126 * 16 + species),
            "top" => Some(126 * 16 + species + 8),
            "double" => Some(125 * 16 + species),
            _ => None,
        };
    }
    let single = if base >> 4 == first >> 4 { base } else { first };
    match value {
        "bottom" if targets.contains(&(single & !8)) => Some(single & !8),
        "top" => Some(single | 8),
        "double" if matches!(base >> 4, 43 | 125 | 181 | 204) => Some(base),
        "double" => targets
            .iter()
            .copied()
            .find(|s| matches!(s >> 4, 43 | 125 | 181 | 204)),
        _ => None,
    }
}

// Face and facing share three bits. Resolve both together so compound
// iteration order cannot affect the mount. Off the wall, buttons have no
// direction and levers store an axis (north or east after flattening).
fn control_state(base: u16, props: &Tags) -> Option<u16> {
    let lever = base >> 4 == 69;
    let mount = base & 7;
    let mut face = match mount {
        0 | 7 => "ceiling",
        1..=4 => "wall",
        _ => "floor",
    };
    let mut facing = None;
    let mut power = base & 8;
    for (key, raw) in props {
        let value = raw.as_str()?;
        match key.as_str() {
            "face" => face = value,
            "facing" => facing = Some(value),
            "powered" => power = flag(value)? << 3,
            _ => return None,
        }
    }
    let position = match face {
        "wall" => match facing {
            Some(direction) => 1 + index(&WALL_FACES, direction)?,
            None if (1..=4).contains(&mount) => mount,
            _ => return None,
        },
        "floor" | "ceiling" if lever => {
            let east = match facing {
                Some("east") => true,
                Some("north") => false,
                None => matches!(mount, 1 | 2 | 5 | 7),
                _ => return None,
            };
            match (face, east) {
                ("floor", true) => 5,
                ("floor", false) => 6,
                (_, true) => 7,
                (_, false) => 0,
            }
        }
        "floor" if facing.is_none() => 5,
        "ceiling" if facing.is_none() => 0,
        _ => return None,
    };
    Some((base & !15) | power | position)
}

/// Start from the source when it already belongs to the target family.
/// A partial override of a lit east-facing furnace must keep its other bit.
pub(super) fn resolve(
    source: Option<u16>,
    placement: u16,
    targets: &[u16],
    props: &Tags,
) -> Option<u16> {
    if props.is_empty() {
        return None;
    }
    let base = source
        .and_then(|old| {
            if targets.contains(&old) {
                Some(old)
            } else {
                tiles::remap_state(old, placement)
            }
        })
        .unwrap_or(placement);
    let block = base >> 4;
    if block != 34
        && let Some(kind) = props.get("type")
    {
        if props.len() != 1 {
            return None;
        }
        return slab(source, base, targets, kind.as_str()?);
    }
    if matches!(block, 69 | 77 | 143) {
        return control_state(base, props).filter(|state| targets.contains(state));
    }
    if matches!(block, 99 | 100) {
        return mushroom_state(base, targets, props);
    }
    let mut id = block;
    let mut meta = base & 15;
    for (key, raw) in props {
        let value = raw.as_str()?;
        // Match on the original ID. Distinct properties write disjoint
        // bits, so the result is independent of compound iteration order.
        let (mask, bits) = match (block, key.as_str()) {
            (6, "stage") => (8, number(value, 0, 1)? << 3),
            (8..=11, "level") => (15, number(value, 0, 15)?),
            (17 | 162, "axis") if base & 12 != 12 => (12, index(&AXES, value)? << 2),
            (170 | 202 | 216, "axis") => (15, index(&AXES, value)? << 2),
            (155, "axis") if matches!(meta, 2..=4) => (15, 2 + index(&AXES, value)?),
            (90, "axis") => (15, 1 + index(&["x", "z"], value)?),
            (18 | 161, "persistent") if !props.contains_key("decayable") => (4, flag(value)? << 2),
            (18 | 161, "decayable") => (4, (1 - flag(value)?) << 2),
            (18 | 161, "check_decay") => (8, flag(value)? << 3),
            (23 | 29 | 33 | 34 | 137 | 158 | 198 | 210 | 211 | 218..=234, "facing") => {
                (7, index(&FACES, value)?)
            }
            (34, "type") => (8, index(&["normal", "sticky"], value)? << 3),
            (154, "facing") if value != "up" => (7, index(&FACES, value)?),
            (154, "enabled") => (8, (1 - flag(value)?) << 3),
            (23 | 158, "triggered")
            | (29 | 33, "extended")
            | (137 | 210 | 211, "conditional")
            | (27 | 28 | 107 | 131 | 157 | 183..=187 | 218, "powered")
            | (132, "disarmed") => (8, flag(value)? << 3),
            (131 | 132, "attached") => (4, flag(value)? << 2),
            (27 | 28 | 157, "shape") => (7, index(STRAIGHT_TRACKS, value)?),
            (66, "shape") => (15, index(&TRACKS, value)?),
            (46, "unstable") | (70 | 72 | 132, "powered") | (84, "has_record") => (1, flag(value)?),
            // The presence flags are stored independently of the item NBT.
            (117, bottle) => {
                let bit = index(&["has_bottle_0", "has_bottle_1", "has_bottle_2"], bottle)?;
                (1 << bit, flag(value)? << bit)
            }
            (50 | 75 | 76, "facing") if meta != 5 => (15, 1 + index(&WALL_FACES, value)?),
            (51 | 81 | 83, "age")
            | (55 | 147 | 148 | 151 | 178, "power")
            | (63 | 176, "rotation") => (15, number(value, 0, 15)?),
            (id, name) if crate::legacy::STAIR_IDS.contains(&id) => {
                if meta & 8 != 0 {
                    return None;
                }
                match name {
                    "half" => (4, index(&["bottom", "top"], value)? << 2),
                    "facing" => (3, index(&WALL_FACES, value)?),
                    _ => return None,
                }
            }
            (54 | 61 | 62 | 65 | 68 | 130 | 146 | 177, "facing") => (15, 2 + index(&SIDES, value)?),
            (59 | 104 | 105 | 141 | 142, "age") | (60, "moisture") => (7, number(value, 0, 7)?),
            (115 | 207 | 212, "age") | (118, "level") => (3, number(value, 0, 3)?),
            (200, "age") => (15, number(value, 0, 5)?),
            (78, "layers") => (7, number(value, 1, 8)? - 1),
            (92, "bites") => (15, number(value, 0, 6)?),
            (
                86 | 91 | 93 | 94 | 107 | 120 | 127 | 131 | 145 | 149 | 150 | 183..=187 | 235..=250,
                "facing",
            ) => (3, index(&HORIZONTAL, value)?),
            (93 | 94, "delay") => (12, (number(value, 1, 4)? - 1) << 2),
            (96 | 167, "facing") => (3, index(&SIDES, value)?),
            (96 | 167, "half") => (8, index(&["bottom", "top"], value)? << 3),
            (96 | 107 | 167 | 183..=187, "open") | (120, "eye") => (4, flag(value)? << 2),
            (106, side) => {
                let bit = index(&HORIZONTAL, side)?;
                (1 << bit, flag(value)? << bit)
            }
            (127, "age") => (12, number(value, 0, 2)? << 2),
            (149 | 150, "mode") => (4, index(&["compare", "subtract"], value)? << 2),
            // 1.12 stores a comparator's powered flag in metadata as well
            // as having two registry IDs. Minecraft's upgrade reads bit 3
            // even on ID 150. Keep both in sync on explicit power edits.
            (149 | 150, "powered") => {
                let powered = flag(value)?;
                id = 149 + powered;
                (8, powered << 3)
            }
            // Some states change the block ID and leave the metadata alone.
            (61 | 62, "lit")
            | (73 | 74, "lit")
            | (75 | 76, "lit")
            | (123 | 124, "lit")
            | (93 | 94, "powered")
            | (151 | 178, "inverted") => {
                let (off, on) = match block {
                    61 | 62 => (61, 62),
                    73 | 74 => (73, 74),
                    75 | 76 => (75, 76),
                    123 | 124 => (123, 124),
                    93 | 94 => (93, 94),
                    _ => (151, 178),
                };
                id = if flag(value)? == 0 { off } else { on };
                continue;
            }
            _ => return None,
        };
        meta = (meta & !mask) | bits;
    }
    // Older query tables include reserved metadata. A partial update must
    // not carry an invalid direction or unused high bit into a new state.
    let state = id * 16 + meta;
    if crate::legacy::reserved_facing(state)
        || id == 154 && meta & 7 == 1
        || id == 120 && meta & 8 != 0
        || id == 132 && meta & 2 != 0
    {
        return None;
    }
    // An explicit alias such as lit_furnace cannot express lit=false.
    // Farmland's fully hydrated state has a separate historic query name.
    (targets.contains(&state) || (state == 60 * 16 + 7 && targets.contains(&(60 * 16))))
        .then_some(state)
}

#[cfg(test)]
mod tests {
    use super::super::Replacements;
    use anyhow::Result;

    #[test]
    fn partial_properties_keep_the_other_bits() -> Result<()> {
        for (from, to, prop, id, dest, mask, bits) in [
            ("furnace", "furnace", "lit:'false'", 62, 61, 0, 0),
            ("furnace", "furnace", "facing:east", 62, 62, 15, 5),
            ("dispenser", "dropper", "triggered:'false'", 23, 158, 8, 0),
            (
                "powered_rail",
                "activator_rail",
                "shape:ascending_south",
                27,
                157,
                7,
                5,
            ),
            ("oak_stairs", "brick_stairs", "half:top", 53, 108, 4, 4),
            ("repeater", "repeater", "delay:'3'", 94, 94, 12, 8),
            ("repeater", "repeater", "powered:'true'", 93, 94, 0, 0),
            ("comparator", "comparator", "mode:compare", 150, 150, 4, 0),
            ("comparator", "comparator", "powered:'true'", 149, 150, 8, 8),
            (
                "comparator",
                "comparator",
                "powered:'false'",
                150,
                149,
                8,
                0,
            ),
            ("leaves", "leaves", "persistent:'true'", 18, 18, 4, 4),
            ("leaves", "leaves", "decayable:'true'", 18, 18, 4, 0),
            ("leaves2", "leaves2", "check_decay:'true'", 161, 161, 8, 8),
            (
                "leaves",
                "leaves",
                "decayable:'false',check_decay:'false'",
                18,
                18,
                12,
                4,
            ),
            ("lever", "lever", "powered:'true'", 69, 69, 8, 8),
            ("jukebox", "jukebox", "has_record:'false'", 84, 84, 1, 0),
            (
                "brewing_stand",
                "brewing_stand",
                "has_bottle_1:'true'",
                117,
                117,
                2,
                2,
            ),
            (
                "stone_button",
                "oak_button",
                "powered:'false'",
                77,
                143,
                8,
                0,
            ),
            (
                "tripwire_hook",
                "tripwire_hook",
                "attached:'true'",
                131,
                131,
                4,
                4,
            ),
            ("wooden_slab", "wooden_slab", "type:top", 126, 126, 8, 8),
            ("wooden_slab", "wooden_slab", "type:double", 126, 125, 8, 0),
            (
                "double_wooden_slab",
                "wooden_slab",
                "type:top",
                125,
                126,
                8,
                8,
            ),
            (
                "double_wooden_slab",
                "wooden_slab",
                "type:bottom",
                125,
                126,
                8,
                0,
            ),
        ] {
            let rule = format!("{from}={{Name:{to},Properties:{{{prop}}}}}");
            let parsed = Replacements::parse(&rule)?;
            let table = parsed.numeric_rules()?;
            let mut seen = 0;
            for &state in crate::legacy::variants(from) {
                if state >> 4 != id || (id == 53 && state & 8 != 0) {
                    continue;
                }
                let expected = dest * 16 + (state & 15 & !mask) + bits;
                assert_eq!(
                    table.states[state as usize].as_ref().unwrap().state,
                    Some(expected),
                    "{rule} on {state}"
                );
                seen += 1;
            }
            assert!(seen > 0, "{rule}");
        }
        Ok(())
    }

    #[test]
    fn mushroom_faces_must_fit_the_target_kind() -> Result<()> {
        let brown = "brown_mushroom_block";
        let red = "red_mushroom_block";
        let stem = "mushroom_stem";
        for (from, to, prop, source, expected) in [
            (brown, red, "west:'false'", 99 * 16 + 1, Some(100 * 16 + 2)),
            (red, red, "up:'false'", 100 * 16 + 5, Some(100 * 16)),
            (red, red, "down:'true'", 100 * 16 + 5, None),
            (brown, brown, "up:'false',down:'false'", 99 * 16 + 14, None),
            (
                stem,
                stem,
                "up:'true',down:'true'",
                100 * 16 + 10,
                Some(100 * 16 + 15),
            ),
            (stem, stem, "west:'false'", 99 * 16 + 10, None),
        ] {
            let rule = format!("{from}={{Name:{to},Properties:{{{prop}}}}}");
            let parsed = Replacements::parse(&rule)?;
            let table = parsed.numeric_rules()?;
            assert_eq!(
                table.states[source].as_ref().unwrap().state,
                expected,
                "{rule}"
            );
        }
        Ok(())
    }

    #[test]
    fn control_mounts_keep_only_stored_directions() -> Result<()> {
        for (name, prop, source, expected) in [
            ("lever", "face:floor", 10, Some(13)),
            ("lever", "face:ceiling", 11, Some(8)),
            ("lever", "facing:east", 14, Some(13)),
            ("lever", "facing:east,face:wall", 14, Some(9)),
            ("lever", "face:wall,facing:east", 14, Some(9)),
            ("lever", "face:floor,facing:south", 9, None),
            ("oak_button", "face:ceiling", 9, Some(8)),
            ("stone_button", "face:wall", 5, None),
            ("stone_button", "facing:north", 5, None),
            ("stone_button", "face:wall,facing:west", 5, Some(2)),
            ("stone_button", "face:floor,facing:north", 9, None),
            ("tripwire", "attached:'true'", 9, Some(13)),
            ("tripwire", "disarmed:'false'", 13, Some(5)),
            ("tripwire", "powered:'false'", 13, Some(12)),
        ] {
            let rule = format!("{name}={{Name:{name},Properties:{{{prop}}}}}");
            let parsed = Replacements::parse(&rule)?;
            let table = parsed.numeric_rules()?;
            let id = crate::legacy::variants(name)[0] & !15;
            let state = table.states[usize::from(id | source)]
                .as_ref()
                .unwrap()
                .state;
            assert_eq!(state, expected.map(|meta| id | meta), "{rule}");
        }
        Ok(())
    }

    #[test]
    fn partial_properties_cannot_publish_reserved_metadata() -> Result<()> {
        // Invalid in every format, so reject this before building numeric rules.
        for rule in [
            "piston_head={Name:piston_head,Properties:{type:double}}",
            "cake={Name:cake,Properties:{bites:'07'}}",
            "wheat={Name:wheat,Properties:{age:'+2'}}",
        ] {
            assert!(Replacements::parse(rule).is_err(), "{rule}");
        }
        // Literal changes between unrelated blocks still reach the legacy
        // encoder. Check that it rejects the same invalid numbers on its own.
        for target in [
            "cake,Properties:{bites:'07'}",
            "wheat,Properties:{age:'+2'}",
        ] {
            let parsed = Replacements::parse(&format!("stone={{Name:{target}}}"))?;
            let table = parsed.numeric_rules()?;
            assert_eq!(table.states[16].as_ref().unwrap().state, None, "{target}");
        }
        for (name, prop, state) in [
            ("oak_stairs", "facing:east", 53 * 16 + 9),
            ("sticky_piston", "extended:'true'", 29 * 16 + 6),
            ("piston", "extended:'false'", 33 * 16 + 7),
            ("piston_head", "type:sticky", 34 * 16 + 6),
            ("piston_head", "short:'true'", 34 * 16),
            ("moving_piston", "facing:east", 36 * 16),
            ("command_block", "conditional:'true'", 137 * 16 + 6),
            ("hopper", "enabled:'true'", 154 * 16 + 1),
            ("end_portal_frame", "eye:'true'", 120 * 16 + 8),
            ("tripwire", "attached:'true'", 132 * 16 + 2),
        ] {
            let rule = format!("{name}={{Name:{name},Properties:{{{prop}}}}}");
            let parsed = Replacements::parse(&rule)?;
            let table = parsed.numeric_rules()?;
            assert_eq!(table.states[state].as_ref().unwrap().state, None, "{rule}");
        }
        Ok(())
    }
}
