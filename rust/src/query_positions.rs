//! Evaluate the position phase on 32 × 32 regions. Every definite match is
//! also a possible match. Only their difference needs to be read from disk.
use super::{Expr, Phase, Test};
use crate::selection::{Mask, Region};

/// Compile a CSV selection that depends only on region names and chunk
/// coordinates. Player predicates still require terrain occupancy. Delay all
/// external reads until the entire expression qualifies for this path.
pub struct CoordinateQuery(Expr);

impl CoordinateQuery {
    pub fn parse(input: &str) -> anyhow::Result<Option<Self>> {
        use super::Rule;
        fn coordinate_only(rule: &Rule) -> bool {
            match rule {
                Rule::Check(field, ..) => matches!(field.name, "Circle" | "Selection"),
                Rule::Not(child) => coordinate_only(child),
                Rule::And(a, b) | Rule::Or(a, b) => coordinate_only(a) && coordinate_only(b),
            }
        }
        if input.trim_start().starts_with("Script:") {
            return Ok(None);
        }
        let rule = Rule::parse(input)?;
        if !coordinate_only(&rule) {
            return Ok(None);
        }
        Ok(Some(Self(rule.compile(&mut super::Sources::default())?)))
    }

    /// CSVs include empty coordinates and regions containing only sidecars.
    /// Validate the terrain header of every hit before reporting the number
    /// of generated chunks. Never expose a partially indexed World.
    pub fn select(
        &self,
        path: &std::path::Path,
        dimension: Option<&str>,
        paths: crate::world::Overrides<'_>,
        limit: Option<&crate::selection::Selection>,
        radius: i32,
    ) -> anyhow::Result<(crate::selection::Selection, u64)> {
        use crate::{region::Reader, selection::Selection, world::WorldFiles};
        use rayon::prelude::*;
        use std::collections::BTreeSet;
        let files = WorldFiles::resolve(path, dimension, paths, &|| Ok(()))?;
        let revision = &files.revision;
        let candidates = revision
            .regions("region")
            .chain(revision.sidecar_regions())
            .collect::<BTreeSet<_>>();
        let mut selected = Selection::default();
        for pos in candidates {
            let within = limit.map_or(Mask::FULL, |l| l.mask(pos));
            if within.is_empty() {
                continue;
            }
            let (mask, pending) = self.0.positions(pos, Mask::default(), within);
            debug_assert!(pending.is_empty());
            if !mask.is_empty() {
                selected.set_mask(pos, mask);
            }
        }
        let selected = selected.expand_within(radius, limit)?;
        let present = selected
            .regions
            .par_iter()
            .filter(|(pos, _)| revision.has_region("region", **pos))
            .map(|(&pos, &mask)| {
                let terrain = Reader::occupancy(&files.layers.region, pos)?;
                Ok(u64::from(terrain.intersect(mask).len()))
            })
            .sum::<anyhow::Result<u64>>()?;
        Ok((selected, present))
    }
}

struct Bounds {
    definite: Mask,
    possible: Mask,
}

impl Bounds {
    fn exact(positive: bool, hits: Mask) -> Self {
        let set = if positive { hits } else { hits.inverted() };
        Self {
            definite: set,
            possible: set,
        }
    }
}

impl Expr {
    pub(super) fn positions(&self, region: Region, terrain: Mask, within: Mask) -> (Mask, Mask) {
        let bounds = self.bounds(region, &terrain);
        let selected = within.intersect(bounds.definite);
        let pending = within
            .intersect(bounds.possible)
            .intersect(selected.inverted());
        (selected, pending)
    }

    fn bounds(&self, region: Region, terrain: &Mask) -> Bounds {
        match self {
            Self::Test(_, Test::Selection(on, selection)) => {
                Bounds::exact(*on, selection.mask(region))
            }
            Self::Test(_, Test::Player(on, players)) => {
                Bounds::exact(*on, players.mask(region).intersect(*terrain))
            }
            Self::Test(_, Test::Circle(on, circles)) => {
                Bounds::exact(*on, rasterize(region, circles))
            }
            Self::Test(Phase::Position, _) => unreachable!("unknown positional filter"),
            Self::Test(..) => Bounds {
                definite: Mask::default(),
                possible: Mask::FULL,
            },
            Self::Not(child) => {
                let inner = child.bounds(region, terrain);
                Bounds {
                    definite: inner.possible.inverted(),
                    possible: inner.definite.inverted(),
                }
            }
            Self::And(left, right) => {
                let a = left.bounds(region, terrain);
                if a.possible.is_empty() {
                    return a;
                }
                let b = right.bounds(region, terrain);
                Bounds {
                    definite: a.definite.intersect(b.definite),
                    possible: a.possible.intersect(b.possible),
                }
            }
            Self::Or(left, right) => {
                let a = left.bounds(region, terrain);
                if a.definite == Mask::FULL {
                    return a;
                }
                let b = right.bounds(region, terrain);
                Bounds {
                    definite: a.definite.union(b.definite),
                    possible: a.possible.union(b.possible),
                }
            }
        }
    }
}

// Java accepts distances up to radius + 0.3. Distances squared are integers.
// Widen before multiplication, including the radius adjustment.
pub(super) fn radius_squared(radius: i32) -> i128 {
    (10 * i128::from(radius) + 3).pow(2) / 100
}

fn rasterize(region: Region, circles: &[(i32, i32, i32)]) -> Mask {
    let (x0, z0) = region.chunk(0);
    let mut hits = Mask::default();
    for &(x, z, radius) in circles {
        let x = i128::from(x) - i128::from(x0);
        let z = i128::from(z) - i128::from(z0);
        let limit = radius_squared(radius);
        let nearest = |p: i128| (p - p.clamp(0, 31)).pow(2);
        let farthest = |p: i128| p.abs().max((p - 31).abs()).pow(2);
        if nearest(x) + nearest(z) > limit {
            continue;
        }
        if farthest(x) + farthest(z) <= limit {
            return Mask::FULL;
        }
        // Only boundary regions need individual rows. Each 64-bit mask
        // word holds two rows, each intersecting a disk in one interval.
        for row in 0..32 {
            let remaining = limit - (z - row as i128).pow(2);
            if remaining < 0 {
                continue;
            }
            let reach = remaining.isqrt();
            let start = (x - reach).max(0);
            let end = (x + reach).min(31);
            if start <= end {
                let bits = (1_u64 << (end - start + 1)) - 1;
                hits.0[row / 2] |= bits << (start as usize + 32 * (row % 2));
            }
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        query::{Op, Query},
        selection::Selection,
    };

    #[test]
    fn circle_rows_agree_with_individual_points_on_both_sides_of_zero() {
        for circles in [
            vec![(0, 0, 0)],
            vec![(-32, 31, 1), (31, -32, 2)],
            vec![(-1, 0, 7), (16, 17, 8), (29, 17, 11)],
            vec![(0, 0, 31)],
            vec![(32, -32, 32), (64, 32, 18)],
            vec![(40, 16, 127)],
            vec![(i32::MIN, i32::MAX, i32::MAX)],
            vec![(i32::MAX, 0, i32::MAX)],
            vec![(0, i32::MIN, i32::MAX)],
            vec![(0, 0, i32::MAX)],
        ] {
            let test = Test::Circle(true, circles.clone());
            for rx in -5..=5 {
                for rz in -5..=5 {
                    let r = Region(rx, rz);
                    let mask = rasterize(r, &circles);
                    for i in 0..1024 {
                        let (x, z) = r.chunk(i);
                        assert_eq!(
                            mask.contains(i),
                            test.position(x, z),
                            "{x},{z} in {circles:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn region_logic_matches_three_valued_evaluation_with_sparse_terrain_and_limits() {
        let region = Region(-1, 0);
        let terrain = Mask([0x8234_750e_db75_9120; 16]);
        let mut set = Selection {
            inverted: true,
            ..Selection::default()
        };
        set.set_mask(region, Mask([0x5adedafe_234fea65; 16]));
        let player = || {
            Expr::Test(
                Phase::Position,
                Test::Player(true, std::sync::Arc::new(set.clone())),
            )
        };
        let omit = || Expr::Test(Phase::Position, Test::Selection(false, set.clone()));
        let unknown = || Expr::Test(Phase::Metadata, Test::Number("xpos".into(), Op::Le, 0));
        let circle = || {
            Query::parse(r#"Circle !contains "-16;16;10""#)
                .unwrap()
                .expr
        };
        let and = |a, b| Expr::And(Box::new(a), Box::new(b));
        let or = |a, b| Expr::Or(Box::new(a), Box::new(b));
        let not = |a| Expr::Not(Box::new(a));
        for expr in [
            player(),
            not(player()),
            omit(),
            circle(),
            unknown(),
            and(omit(), unknown()),
            or(unknown(), circle()),
            not(or(and(unknown(), player()), and(omit(), circle()))),
            and(or(not(player()), unknown()), not(and(omit(), unknown()))),
        ] {
            for within in [
                Mask::FULL,
                terrain,
                Mask([0xfcc8_0041_8220_fd51; 16]),
                Mask::default(),
            ] {
                let (selected, pending) = expr.positions(region, terrain, within);
                for i in 0..1024 {
                    let (x, z) = region.chunk(i);
                    let expected = expr
                        .resolve(&|phase, test| {
                            Ok(match test {
                                Test::Player(on, _) if !terrain.contains(i) => Some(!on),
                                _ if phase == Phase::Position => Some(test.position(x, z)),
                                _ => None,
                            })
                        })
                        .unwrap();
                    assert_eq!(
                        selected.contains(i),
                        within.contains(i) && expected == Some(true)
                    );
                    assert_eq!(
                        pending.contains(i),
                        within.contains(i) && expected.is_none()
                    );
                }
            }
        }
    }
}
