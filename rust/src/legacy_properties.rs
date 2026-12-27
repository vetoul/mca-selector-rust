//! Resolve explicit named properties into pre-flattening IDs and metadata.
//! The caller supplies the usual placement (including inherited facing).
//! Accept only properties independently stored by a single legacy block.
//! Neighbor-derived properties such as stair shape cannot be written here.
use super::Tags;
use crate::legacy::tiles;

const HORIZONTAL: [&str; 4] = ["south", "west", "north", "east"];
const SIDES: [&str; 4] = ["north", "south", "west", "east"];
const FACES: [&str; 6] = ["down", "up", "north", "south", "west", "east"];
const STAIRS: [&str; 4] = ["east", "west", "south", "north"];
const AXES: [&str; 3] = ["y", "x", "z"];
const TRACKS: [&str; 10] = [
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

fn flag(value: &str) -> Option<u16> {
    index(&["false", "true"], value)
}

fn slab(base: u16, targets: &[u16], value: &str) -> Option<u16> {
    let &first = targets.first()?;
    if !matches!(first >> 4, 44 | 126 | 182 | 205) {
        return None;
    }
    // The grouped wooden_slab alias includes six species in both halves.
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
    if let Some(kind) = props.get("type") {
        if props.len() != 1 {
            return None;
        }
        return slab(base, targets, kind.as_str()?);
    }
    let block = base >> 4;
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
            (155, "axis") if matches!(meta, 2 | 3 | 4 | 6 | 10) => (15, 2 + index(&AXES, value)?),
            (90, "axis") => (15, 1 + index(&["x", "z"], value)?),
            (18 | 161, "persistent") => (4, flag(value)? << 2),
            (23 | 137 | 158 | 198 | 210 | 211 | 218..=234, "facing") => (7, index(&FACES, value)?),
            (154, "facing") if value != "up" => (7, index(&FACES, value)?),
            (154, "enabled") => (8, (1 - flag(value)?) << 3),
            (23 | 158, "triggered")
            | (137 | 210 | 211, "conditional")
            | (27 | 28 | 107 | 157 | 183..=187 | 218, "powered") => (8, flag(value)? << 3),
            (27 | 28 | 157, "shape") => (7, index(&TRACKS[..6], value)?),
            (66, "shape") => (15, index(&TRACKS, value)?),
            (46, "unstable") | (70 | 72, "powered") => (1, flag(value)?),
            (50 | 75 | 76, "facing") if meta != 5 => (15, 1 + index(&STAIRS, value)?),
            (51 | 81 | 83, "age") | (55 | 147 | 148 | 151 | 178, "power") | (63, "rotation") => {
                (15, number(value, 0, 15)?)
            }
            (id, name) if crate::legacy::STAIR_IDS.contains(&id) => {
                if meta & 8 != 0 {
                    return None;
                }
                match name {
                    "half" => (4, index(&["bottom", "top"], value)? << 2),
                    "facing" => (3, index(&STAIRS, value)?),
                    _ => return None,
                }
            }
            (54 | 61 | 62 | 65 | 68 | 130 | 146, "facing") => (15, 2 + index(&SIDES, value)?),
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
    if matches!(id, 137 | 210 | 211) && meta & 7 >= 6
        || id == 154 && meta & 7 == 1
        || id == 120 && meta & 8 != 0
    {
        return None;
    }
    let state = id * 16 + meta;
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
            ("leaves", "leaves", "persistent:'true'", 18, 18, 4, 4),
            ("wooden_slab", "wooden_slab", "type:top", 126, 126, 8, 8),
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
    fn partial_properties_cannot_publish_reserved_metadata() -> Result<()> {
        for (name, prop, state) in [
            ("oak_stairs", "facing:east", 53 * 16 + 9),
            ("command_block", "conditional:'true'", 137 * 16 + 6),
            ("hopper", "enabled:'true'", 154 * 16 + 1),
            ("end_portal_frame", "eye:'true'", 120 * 16 + 8),
            ("cake", "bites:'07'", 92 * 16),
            ("wheat", "age:'+2'", 59 * 16),
        ] {
            let rule = format!("{name}={{Name:{name},Properties:{{{prop}}}}}");
            let parsed = Replacements::parse(&rule)?;
            let table = parsed.numeric_rules()?;
            assert_eq!(table.states[state].as_ref().unwrap().state, None, "{rule}");
        }
        Ok(())
    }
}
