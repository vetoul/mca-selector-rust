//! Count missing slots in a chunk's 3×3 neighborhood from region headers.
use crate::selection::{Mask, Region};
use std::collections::BTreeMap;

pub(super) fn missing_neighbors(regions: &BTreeMap<Region, Mask>, x: i32, z: i32) -> i64 {
    // In the 30×30 interior all nine slots share one region. Two rows fit
    // in a mask word, so none of the three horizontal spans crosses a word.
    if (1..31).contains(&(x & 31)) && (1..31).contains(&(z & 31)) {
        let (region, slot) = Region::at(x, z);
        let Some(mask) = regions.get(&region) else {
            return 9;
        };
        let present = |start: usize| ((mask.0[start / 64] >> (start % 64)) & 7).count_ones();
        return 9 - i64::from(present(slot - 33) + present(slot - 1) + present(slot + 31));
    }
    let mut empty = 0;
    for nz in z - 1..=z + 1 {
        for nx in x - 1..=x + 1 {
            let (r, i) = Region::at(nx, nz);
            if !regions.get(&r).is_some_and(|m| m.contains(i)) {
                empty += 1;
            }
        }
    }
    empty
}

// If both possible results for a surrounded chunk agree, that part of
// the query can be answered from the headers alone. A completed center
// has zero missing neighbors. Every other generation stage reports nine.
// Resolve the whole expression for each case, so e.g. Border > 0 AND
// Border < 9 can be ruled out even though neither test suffices alone.
pub(super) fn surrounded_result(expr: &super::Expr) -> anyhow::Result<Option<bool>> {
    let evaluate = |missing| -> anyhow::Result<Option<bool>> {
        expr.resolve_occupied(&|_, test| match test {
            super::Test::Number(field, op, value) if field == "border" => {
                Ok(Some(op.compare(missing, *value)))
            }
            _ => Ok(None),
        })
    };
    let Some(complete) = evaluate(0)? else {
        return Ok(None);
    };
    Ok(evaluate(9)?.filter(|&other| other == complete))
}

/// All centers with an occupied 3×3 neighborhood, including those that
/// straddle region boundaries. The selection limit never hides a neighbor.
pub(super) fn surrounded(
    regions: &BTreeMap<Region, Mask>,
    Region(x, z): Region,
    terrain: &Mask,
) -> Mask {
    fn row(mask: &Mask, z: usize) -> u32 {
        (mask.0[z / 2] >> (32 * (z % 2))) as u32
    }
    fn horizontal(west: &Mask, center: &Mask, east: &Mask, z: usize) -> u32 {
        let bits = row(center, z);
        let left = (bits << 1) | (row(west, z) >> 31);
        let right = (bits >> 1) | (row(east, z) << 31);
        left & bits & right
    }

    let empty = Mask::default();
    let at = |dx, dz| regions.get(&Region(x + dx, z + dz)).unwrap_or(&empty);
    let west = at(-1, 0);
    let east = at(1, 0);
    let mut rows = [0u32; 34];
    rows[0] = horizontal(at(-1, -1), at(0, -1), at(1, -1), 31);
    rows[33] = horizontal(at(-1, 1), at(0, 1), at(1, 1), 0);
    for (z, bits) in rows[1..33].iter_mut().enumerate() {
        *bits = horizontal(west, terrain, east, z);
    }
    let mut result = Mask::default();
    for (z, triple) in rows.windows(3).enumerate() {
        let centers = triple[0] & triple[1] & triple[2];
        result.0[z / 2] |= u64::from(centers) << (32 * (z % 2));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference(regions: &BTreeMap<Region, Mask>, x: i32, z: i32) -> i64 {
        let mut missing = 0;
        for dz in -1..=1 {
            for dx in -1..=1 {
                let (region, slot) = Region::at(x + dx, z + dz);
                if !regions.get(&region).is_some_and(|mask| mask.contains(slot)) {
                    missing += 1;
                }
            }
        }
        missing
    }

    #[test]
    fn surrounded_rows_match_individual_slots_across_region_seams() {
        for mut seed in [0, 0xb294_9001_u64] {
            let mut regions = BTreeMap::new();
            for x in -2..=1 {
                for z in -2..=1 {
                    if (x, z) == (0, -1) {
                        continue;
                    }
                    let mut mask = Mask::FULL;
                    if seed != 0 {
                        for word in &mut mask.0 {
                            seed ^= seed << 13;
                            seed ^= seed >> 7;
                            seed ^= seed << 17;
                            *word = seed | seed.rotate_left(19) | seed.rotate_left(46);
                        }
                    }
                    regions.insert(Region(x, z), mask);
                }
            }
            for (&region, mask) in &regions {
                let interior = surrounded(&regions, region, mask);
                for i in 0..1024 {
                    let (x, z) = region.chunk(i);
                    assert_eq!(
                        interior.contains(i),
                        reference(&regions, x, z) == 0,
                        "{x} {z}"
                    );
                }
            }
        }
    }

    #[test]
    fn only_skip_payloads_when_both_possible_stages_agree() {
        for (filter, result) in [
            ("Border = 3", Some(false)),
            ("Border != 3", Some(true)),
            ("Border > 0 AND Border < 9", Some(false)),
            ("!(Border > 0 AND Border < 9)", Some(true)),
            ("Border = 0 OR Border = 9", Some(true)),
            ("Status = full AND Border = 4", Some(false)),
            ("Status = full OR Border != 4", Some(true)),
            ("Status = full OR Border = 4", None),
            ("Border > 0", None),
            ("Border = 0", None),
            ("Border = 9", None),
            ("Status = full", None),
        ] {
            let query = super::super::Query::parse(filter).unwrap();
            assert_eq!(query.needs.surrounded, result, "{filter}");
        }
    }

    #[test]
    fn sparse_rows_corners_and_missing_regions_match_individual_slots() {
        let mut regions = BTreeMap::new();
        let mut seed = 215u64;
        for x in -2..=1 {
            for z in -2..=1 {
                if (x, z) == (0, -1) {
                    continue;
                }
                let mut mask = Mask::default();
                for word in &mut mask.0 {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    *word = seed;
                }
                regions.insert(Region(x, z), mask);
            }
        }
        for x in -65..=64 {
            for z in -65..=64 {
                assert_eq!(
                    missing_neighbors(&regions, x, z),
                    reference(&regions, x, z),
                    "{x} {z}"
                );
            }
        }
    }
}
