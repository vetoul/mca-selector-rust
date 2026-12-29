//! Delete links only to terrain records removed by this operation. Unselected
//! chunks may carry references across the boundary of the edited region.
use super::LinkScope;
use crate::{
    nbt_wire::ReferenceTable,
    region::LIMIT,
    selection::{Mask, Region, Selection},
};
use anyhow::Result;
use std::{borrow::Borrow, collections::BTreeMap};

pub(super) const RADIUS: i32 = 8;

impl LinkScope {
    pub(super) fn affected(
        self,
        regions: &BTreeMap<Region, impl Borrow<Mask>>,
        selection: &Selection,
        region: Region,
        kept: Mask,
    ) -> Mask {
        match self {
            Self::Nearby => boundary(regions, selection, region, kept),
            Self::Dimension => kept,
        }
    }
}

/// Per-worker mask of surviving terrain within vanilla's square lookup range.
/// A region's 32 rows need only the eight adjacent region headers. No world-size
/// list of links or decoded start records is retained.
fn boundary(
    regions: &BTreeMap<Region, impl Borrow<Mask>>,
    selection: &Selection,
    region: Region,
    kept: Mask,
) -> Mask {
    if kept.is_empty() {
        return Mask::default();
    }
    let mut rows = [0u32; 32];
    for dz in -1..=1 {
        for dx in -1..=1 {
            let near = Region(region.0 + dx, region.1 + dz);
            let Some(terrain) = regions.get(&near) else {
                continue;
            };
            for slot in terrain.borrow().intersect(selection.mask(near)).indices() {
                let x = dx * 32 + (slot % 32) as i32;
                let z = dz * 32 + (slot / 32) as i32;
                if !(-RADIUS..32 + RADIUS).contains(&x) || !(-RADIUS..32 + RADIUS).contains(&z) {
                    continue;
                }
                let left = (x - RADIUS).max(0);
                let right = (x + RADIUS).min(31);
                let span = (u32::MAX << left) & (u32::MAX >> (31 - right));
                let top = (z - RADIUS).max(0) as usize;
                let bottom = (z + RADIUS).min(31) as usize;
                for row in &mut rows[top..=bottom] {
                    *row |= span;
                }
            }
        }
    }
    let affected = Mask(std::array::from_fn(|i| {
        u64::from(rows[2 * i]) | (u64::from(rows[2 * i + 1]) << 32)
    }));
    affected.intersect(kept)
}

pub(super) fn prune(
    scope: LinkScope,
    regions: &BTreeMap<Region, Mask>,
    selection: &Selection,
    at: (i32, i32),
    data: &mut Vec<u8>,
) -> Result<bool> {
    let mut budget = LIMIT;
    ReferenceTable::read(data, &mut budget)?.retain(data, |id| {
        let (sx, sz) = (id as i32, (id >> 32) as i32);
        if !scope.includes(at, (sx, sz)) {
            return true;
        }
        let (r, slot) = Region::at(sx, sz);
        !selection.contains(sx, sz) || !regions.get(&r).is_some_and(|m| m.contains(slot))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_boundary_includes_diagonal_neighbors_and_only_surviving_terrain() {
        let center = Region(-1, -2);
        let mut regions = BTreeMap::from([(center, Mask::FULL)]);
        let mut selected = Selection::default();
        let removed = [
            (-40, -72),
            (-33, -40),
            (-22, -45),
            (4, -70),
            (7, -25),
            (8, -48),
        ];
        for (x, z) in removed {
            let (r, slot) = Region::at(x, z);
            regions.entry(r).or_default().set(slot, true);
            selected.set(x, z, true);
        }
        selected.set(-20, -65, true); // selected but never generated
        for inverted in [false, true] {
            let mut choice = selected.clone();
            if inverted {
                choice.inverted = true;
                for (&r, &terrain) in &regions {
                    choice.set_mask(r, terrain.intersect(selected.mask(r)));
                }
            }
            let kept = regions[&center].intersect(choice.mask(center).inverted());
            let actual = boundary(&regions, &choice, center, kept);
            for i in 0..1024 {
                let (x, z) = center.chunk(i);
                let expected = kept.contains(i)
                    && removed
                        .iter()
                        .any(|&(sx, sz)| x.abs_diff(sx) <= 8 && z.abs_diff(sz) <= 8);
                assert_eq!(actual.contains(i), expected, "{x},{z} inverted={inverted}");
            }
        }
    }
}
