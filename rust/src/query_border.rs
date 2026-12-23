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
