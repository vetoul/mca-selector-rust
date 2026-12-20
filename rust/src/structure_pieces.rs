//! Additional links between structure starts and occupied chunk columns.
//! Store one rectangle per piece, never a list of every cell in a box.
use super::{check, packed};
use crate::{
    query::Progress,
    selection::{Mask, Region},
};
use anyhow::{Context, Result};
use fastnbt::IntArray;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Deserialize)]
pub(super) struct DetailedStart {
    pub id: Option<String>,
    #[serde(rename = "BB")]
    bounds: Option<IntArray>,
    #[serde(rename = "Children", alias = "children")]
    children: Option<Vec<Child>>,
}

#[derive(Deserialize)]
struct Child {
    #[serde(rename = "BB")]
    bounds: Option<IntArray>,
}

impl DetailedStart {
    pub fn append(self, start: i64, pieces: &mut Vec<Piece>) -> Result<()> {
        let children = self.children.unwrap_or_default();
        if children.is_empty() {
            if let Some(bounds) = self.bounds {
                pieces.push(Piece::new(start, &bounds)?);
            }
        } else {
            // A start's outer box can include gaps between distant children.
            for child in children {
                let bounds = child
                    .bounds
                    .context("structure piece missing a bounding box")?;
                pieces.push(Piece::new(start, &bounds)?);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Piece {
    pub start: i64,
    x0: i32,
    z0: i32,
    x1: i32,
    z1: i32,
}

impl Piece {
    fn new(start: i64, bounds: &[i32]) -> Result<Self> {
        let [x0, _, z0, x1, _, z1] = crate::structures::box_coordinates(bounds)?;
        Ok(Self {
            start,
            x0: x0 >> 4,
            z0: z0 >> 4,
            x1: x1 >> 4,
            z1: z1 >> 4,
        })
    }

    pub fn visit(
        self,
        regions: &BTreeMap<Region, Mask>,
        progress: &Progress,
        mut link: impl FnMut(i64) -> Result<()>,
    ) -> Result<()> {
        let (first, _) = Region::at(self.x0, self.z0);
        let (last, _) = Region::at(self.x1, self.z1);
        let mut visit_region = |&r: &Region, mask: &Mask| -> Result<()> {
            check(progress)?;
            let (x, z) = r.chunk(0);
            let lo = (self.x0 - x).max(0);
            let hi = (self.x1 - x).min(31);
            let columns = (u32::MAX << lo) & (u32::MAX >> (31 - hi));
            for row in (self.z0 - z).max(0)..=(self.z1 - z).min(31) {
                let mut occupied = columns & (mask.0[row as usize / 2] >> ((row & 1) * 32)) as u32;
                while occupied != 0 {
                    link(packed((x + occupied.trailing_zeros() as i32, z + row)))?;
                    occupied &= occupied - 1;
                }
            }
            Ok(())
        };
        // Bound the work by the region index even for an enormous, sparse
        // rectangle. Normal pieces need only one or two short range queries.
        if (last.0 - first.0) as usize >= regions.len() {
            for (r, mask) in regions.range(first..=last) {
                check(progress)?;
                if (first.1..=last.1).contains(&r.1) {
                    visit_region(r, mask)?;
                }
            }
        } else {
            for x in first.0..=last.0 {
                check(progress)?;
                for (r, mask) in regions.range(Region(x, first.1)..=Region(x, last.1)) {
                    visit_region(r, mask)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn boxes_match_block_intersections_in_sparse_negative_regions() -> Result<()> {
        let mut regions = BTreeMap::<Region, Mask>::new();
        for x in [-67, -33, -32, -31, -1, 0, 1, 31, 32, 64] {
            for z in [-65, -32, -1, 0, 31, 32, 33] {
                let (r, i) = Region::at(x, z);
                regions.entry(r).or_default().set(i, true);
            }
        }
        let progress = Progress::default();
        for (lo, hi) in [
            (-1040, -512),
            (-513, -512),
            (-16, -1),
            (-1, 0),
            (0, 0),
            (15, 16),
            (511, 512),
            (1023, 1024),
            (i32::MIN, i32::MAX),
        ] {
            for (bottom, top) in [
                (-512, -1),
                (-1, 0),
                (0, 511),
                (512, 512),
                (i32::MIN, i32::MAX),
            ] {
                let piece = Piece::new(0, &[lo, -10, bottom, hi, 20, top])?;
                let mut found = BTreeSet::new();
                piece.visit(&regions, &progress, |chunk| {
                    assert!(found.insert(chunk));
                    Ok(())
                })?;
                let mut expected = BTreeSet::new();
                for (r, mask) in &regions {
                    for i in mask.indices() {
                        let (x, z) = r.chunk(i);
                        if x * 16 <= hi
                            && x * 16 + 15 >= lo
                            && z * 16 <= top
                            && z * 16 + 15 >= bottom
                        {
                            expected.insert(packed((x, z)));
                        }
                    }
                }
                assert_eq!(found, expected);
            }
        }
        progress.cancel();
        let piece = Piece::new(0, &[i32::MIN, 0, 0, i32::MAX, 1, 1])?;
        assert!(
            piece
                .visit(&regions, &progress, |_| panic!("cancelled"))
                .is_err()
        );
        Ok(())
    }
}
