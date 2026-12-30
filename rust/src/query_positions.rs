//! Evaluate the position phase on 32 × 32 regions. Every definite match is
//! also a possible match. Only their difference needs to be read from disk.
use super::{
    Expr, Phase, Rule, Test,
    columns::{Decoded, matching_flags},
};
use crate::{
    region::Entry,
    selection::{Mask, Region},
};

/// Compile a CSV selection that depends only on region names and chunk
/// coordinates. Player predicates still require terrain occupancy. Delay all
/// external reads until the entire expression qualifies for this path.
pub struct CoordinateQuery(Expr);

impl CoordinateQuery {
    pub fn parse(input: &str) -> anyhow::Result<Option<Self>> {
        if input.trim_start().starts_with("Script:") {
            return Ok(None);
        }
        let rule = Rule::parse(input)?;
        if !every(&rule, is_position) {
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
        let files = WorldFiles::resolve(path, dimension, paths, &|| Ok(()))?;
        let revision = &files.revision;
        let mut selected = Selection::default();
        for pos in revision.selected_regions(limit) {
            let within = limit.map_or(Mask::FULL, |l| l.mask(pos));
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
            .map(|(&pos, mask)| {
                let terrain = Reader::occupancy(&files.layers.region, pos)?;
                Ok(u64::from(terrain.intersect(**mask).len()))
            })
            .sum::<anyhow::Result<u64>>()?;
        Ok((selected, present))
    }
}

fn every(rule: &Rule, matches: fn(&str) -> bool) -> bool {
    match rule {
        Rule::Check(field, ..) => matches(field.name),
        Rule::Not(child) => every(child, matches),
        Rule::And(a, b) | Rule::Or(a, b) => every(a, matches) && every(b, matches),
    }
}

fn is_position(field: &str) -> bool {
    matches!(field, "Circle" | "Rectangle" | "Selection")
}

/// CSV-only fast paths. No cached occupancy can escape into an editing API.
pub struct CsvQuery(CsvPlan);

enum CsvPlan {
    Positions(CoordinateQuery),
    Stored(super::Query),
}

impl CsvQuery {
    pub fn parse(input: &str) -> anyhow::Result<Option<Self>> {
        if input.trim_start().starts_with("Script:") {
            return Ok(None);
        }
        let rule = Rule::parse(input)?;
        if every(&rule, is_position) {
            let expr = rule.compile(&mut super::Sources::default())?;
            return Ok(Some(Self(CsvPlan::Positions(CoordinateQuery(expr)))));
        }
        // Avoid opening external sources or running scripts during planning.
        if every(&rule, |name| {
            !matches!(
                name,
                "xPos"
                    | "zPos"
                    | "Timestamp"
                    | "InhabitedTime"
                    | "LastUpdate"
                    | "Status"
                    | "DataVersion"
                    | "yPos"
                    | "LightPopulated"
            )
        }) || !every(&rule, |name| {
            !matches!(
                name,
                "PlayerLocation" | "PlayerSpawn" | "Custom" | "Compression"
            )
        }) {
            return Ok(None);
        }
        let query = super::Query::from_expr(rule.compile(&mut super::Sources::default())?)?;
        Ok(Some(Self(CsvPlan::Stored(query))))
    }

    pub fn select(
        &self,
        path: &std::path::Path,
        dimension: Option<&str>,
        paths: crate::world::Overrides<'_>,
        limit: Option<&crate::selection::Selection>,
        radius: i32,
        progress: &super::Progress,
    ) -> anyhow::Result<(crate::selection::Selection, u64, usize)> {
        use super::coordinates::Checks;
        match &self.0 {
            CsvPlan::Positions(query) => {
                let (selection, count) = query.select(path, dimension, paths, limit, radius)?;
                Ok((selection, count, 0))
            }
            CsvPlan::Stored(query) => {
                let check = || super::Query::check_cancelled(Some(progress));
                let files = crate::world::WorldFiles::resolve(path, dimension, paths, &check)?;
                // A timestamp search without stored fields needs a live
                // header anyway. Read it once and keep the same file open
                // for any remaining palette, structure or list predicates.
                let checks = if query.needs.fields {
                    Checks::for_csv(&files, query)
                } else {
                    None
                };
                let reused = checks.as_ref().map_or(0, Checks::reused_headers);
                let (world, selected) = if query.needs.neighbors
                    || reused == files.revision.regions("region").len()
                {
                    let world =
                        files.index_with(check, || {}, |pos| checks.as_ref()?.occupancy(pos))?;
                    let selected = query.run_checked(
                        super::ScanInput::Indexed(&world),
                        limit,
                        true,
                        Some(progress),
                        None,
                        checks.as_ref(),
                    )?;
                    (world, selected)
                } else {
                    let mut regions = Default::default();
                    let selected = query.run_checked(
                        super::ScanInput::Csv(&files, &mut regions),
                        limit,
                        true,
                        Some(progress),
                        None,
                        checks.as_ref(),
                    )?;
                    (files.with_index(regions), selected)
                };
                super::Query::publish_checks(&world, Some(progress), checks)?;
                let selected = selected.expand_within(radius, limit)?;
                let present = world.count_selected(&selected);
                Ok((selected, present, reused))
            }
        }
    }
}

struct Bounds {
    definite: Mask,
    possible: Mask,
    // Reached entity predicates can invalidate a match even under NOT.
    pending_lists: Mask,
}

impl Bounds {
    fn exact(positive: bool, hits: Mask) -> Self {
        let set = if positive { hits } else { hits.inverted() };
        Self {
            definite: set,
            possible: set,
            pending_lists: Mask::default(),
        }
    }
}

impl Expr {
    pub(super) fn positions(&self, region: Region, terrain: Mask, within: Mask) -> (Mask, Mask) {
        self.classify::<false>(region, terrain, within, &Decoded::default(), None)
    }

    /// Resolve physical positions and live timestamps without treating
    /// unverified X/Z tags as known.
    pub(super) fn header_positions(
        &self,
        region: Region,
        terrain: Mask,
        within: Mask,
        header: &[Entry; 1024],
    ) -> (Mask, Mask) {
        self.classify::<false>(region, terrain, within, &Decoded::default(), Some(header))
    }

    /// Only occupied slots in a checked region can treat stored X/Z as
    /// positions. Empty slots still follow the CSV and sidecar rules.
    pub(super) fn verified_positions(
        &self,
        region: Region,
        terrain: Mask,
        within: Mask,
        cached: &Decoded,
        header: Option<&[Entry; 1024]>,
    ) -> (Mask, Mask) {
        debug_assert_eq!(within.intersect(terrain), within);
        self.classify::<true>(region, terrain, within, cached, header)
    }

    fn classify<const VERIFIED: bool>(
        &self,
        region: Region,
        terrain: Mask,
        within: Mask,
        cached: &Decoded,
        header: Option<&[Entry; 1024]>,
    ) -> (Mask, Mask) {
        let bounds = self.bounds::<VERIFIED>(region, &terrain, cached, header);
        let selected = within
            .intersect(bounds.definite)
            .intersect(bounds.pending_lists.inverted());
        let pending = within
            .intersect(bounds.possible)
            .intersect(selected.inverted());
        (selected, pending)
    }

    fn bounds<const VERIFIED: bool>(
        &self,
        region: Region,
        terrain: &Mask,
        cached: &Decoded,
        header: Option<&[Entry; 1024]>,
    ) -> Bounds {
        if let Some(slots) = header
            && let Self::Test(Phase::Header, Test::Number(name, op, threshold)) = self
            && name == "timestamp"
        {
            let mut hits = Mask::default();
            for i in terrain.indices() {
                hits.set(
                    i,
                    op.compare(i64::from(slots[i].epoch_seconds()), *threshold),
                );
            }
            return Bounds::exact(true, hits);
        }
        if let Some(row) = &cached.status
            && let Self::Test(Phase::Metadata, Test::Stages(stages)) = self
        {
            let mut hits = Mask::default();
            for i in terrain.indices() {
                hits.set(i, stages.matches(i64::from(row[i])));
            }
            return Bounds::exact(true, hits);
        }
        if let Self::Test(Phase::Metadata, Test::Number(name, op, threshold)) = self {
            if name == "lightpopulated"
                && let Some(ones) = &cached.light
            {
                return Bounds::exact(
                    true,
                    matching_flags(ones, *terrain, |n| op.compare(n, *threshold)),
                );
            }
            let mut hits = Mask::default();
            let ticks = match name.as_str() {
                "inhabitedtime" => cached.activity.as_ref(),
                "lastupdate" => cached.last_update.as_ref(),
                _ => None,
            };
            if let Some(row) = ticks {
                for i in terrain.indices() {
                    hits.set(i, op.compare(row[i], *threshold));
                }
                return Bounds::exact(true, hits);
            }
            let integers = match name.as_str() {
                "dataversion" => cached.data_version.as_ref(),
                "ypos" => cached.y_pos.as_ref(),
                _ => None,
            };
            if let Some(row) = integers {
                for i in terrain.indices() {
                    hits.set(i, row.get(i).is_some_and(|n| op.compare(n, *threshold)));
                }
                return Bounds::exact(true, hits);
            }
        }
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
            Self::Test(_, Test::Rectangle(on, rectangles)) => {
                let mut hits = Mask::default();
                for rect in rectangles {
                    hits = hits.union(rect.mask(region));
                    if hits == Mask::FULL {
                        break;
                    }
                }
                Bounds::exact(*on, hits)
            }
            Self::Test(Phase::Position, _) => unreachable!("unknown positional filter"),
            Self::Test(Phase::Metadata, Test::Number(name, ..))
                if VERIFIED && matches!(name.as_str(), "xpos" | "zpos") =>
            {
                Bounds::exact(
                    true,
                    super::index::aligned(region, *terrain, *terrain, self, Decoded::default()),
                )
            }
            Self::Test(_, test) => Bounds {
                definite: Mask::default(),
                possible: Mask::FULL,
                pending_lists: if test.requires_entity_list() {
                    *terrain
                } else {
                    Mask::default()
                },
            },
            Self::Not(child) => {
                let inner = child.bounds::<VERIFIED>(region, terrain, cached, header);
                Bounds {
                    definite: inner.possible.inverted(),
                    possible: inner.definite.inverted(),
                    pending_lists: inner.pending_lists,
                }
            }
            Self::And(left, right) => {
                let a = left.bounds::<VERIFIED>(region, terrain, cached, header);
                if a.possible.is_empty() {
                    return a;
                }
                let b = right.bounds::<VERIFIED>(region, terrain, cached, header);
                Bounds {
                    definite: a.definite.intersect(b.definite),
                    possible: a.possible.intersect(b.possible),
                    pending_lists: a.pending_lists.union(b.pending_lists.intersect(a.possible)),
                }
            }
            Self::Or(left, right) => {
                let a = left.bounds::<VERIFIED>(region, terrain, cached, header);
                if a.definite == Mask::FULL {
                    return a;
                }
                let b = right.bounds::<VERIFIED>(region, terrain, cached, header);
                Bounds {
                    definite: a.definite.union(b.definite),
                    possible: a.possible.union(b.possible),
                    pending_lists: a
                        .pending_lists
                        .union(b.pending_lists.intersect(a.definite.inverted())),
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
    fn rectangle_masks_match_points_including_reversed_and_extreme_corners() {
        for input in [
            "Rectangle contains -53;-51;46;48",
            "Rectangle !contains 46;-51;-53;48",
            r#"Rectangle contains "-32;-1;-32;-1,32;32;-1;0,0;0;1;1""#,
            "Rectangle contains 2147483647;-2147483648;-2147483648;2147483647",
            "Rectangle contains -2147483648;-2147483648;-1;0",
            "Rectangle contains 31;31;2147483647;2147483647",
        ] {
            let expr = Query::parse(input).unwrap().expr;
            let Expr::Test(Phase::Position, test) = &expr else {
                panic!("expected a position test");
            };
            for rx in -3..=3 {
                for rz in -3..=3 {
                    let region = Region(rx, rz);
                    let (hits, pending) = expr.positions(region, Mask::default(), Mask::FULL);
                    assert!(pending.is_empty());
                    for index in 0..1024 {
                        let (x, z) = region.chunk(index);
                        assert_eq!(
                            hits.contains(index),
                            test.position(x, z),
                            "{input} at {x},{z}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn malformed_shape_specs_do_not_select_partial_results() {
        for spec in [
            "Rectangle contains 0;0;1",
            "Rectangle contains 0;0;1;1;1",
            "Rectangle contains 0;0;1;1,",
            "Rectangle contains 0;0;1;1,0;0;0;2147483648",
            "Rectangle contains 1;;0;3",
            "Circle contains 1;2;-1",
            "Circle contains 1;2;3;4",
        ] {
            assert!(Query::parse(spec).is_err(), "{spec}");
            assert!(CoordinateQuery::parse(spec).is_err(), "{spec}");
        }
    }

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
    fn verified_axes_only_decide_slots_independent_of_unread_data() {
        let terrain = Mask([0x8234_750e_db75_9120; 16]);
        let ticks: super::super::index::Row = std::array::from_fn(|i| i as i64 * 5 - 725);
        let mut slots = [Entry::default(); 1024];
        for (i, slot) in slots.iter_mut().enumerate() {
            slot.timestamp = [i32::MIN, -1, 0, 12, i32::MAX][i % 5] as u32;
        }
        for source in [
            "InhabitedTime < 0 AND Status = full",
            "!(LightPopulated = 0 OR (LastUpdate < 40 AND Palette contains stone))",
            "LightPopulated != 1 AND (xPos < -5 OR Status != full)",
            "!(LastUpdate > 300 OR (InhabitedTime < 100 AND Palette contains stone))",
            "DataVersion >= 3000 AND (xPos < 0 OR Palette contains stone)",
            "yPos != -4 AND (DataVersion >= 3000 OR Palette contains stone)",
            "!(yPos < 1 OR xPos > -10) AND Status = full",
            "!(DataVersion != 3000 AND (InhabitedTime > 0 OR Status = full))",
            "!(Status = full OR InhabitedTime >= 0)",
            "InhabitedTime < 20 OR (Palette contains stone AND InhabitedTime > 600)",
            "xPos > -20 AND InhabitedTime < 600",
            "zPos != 2 OR (Palette contains stone AND xPos = -1)",
            "!(Status != full OR (xPos <= -12 AND zPos < 6))",
            "(xPos > -10 AND zPos < 8) OR !(Circle contains -10;15;12 AND #Entities = 0)",
            "xPos >= -2147483648 AND (zPos = 2147483647 OR Timestamp > 10)",
            "!(Timestamp < 0 OR (InhabitedTime >= 1200 AND zPos = -5))",
            "Timestamp <= -1 AND (Status = full OR Palette contains stone)",
            "!(Timestamp = -1 OR xPos = -2) AND Rectangle contains -20;0;15;11",
            "Timestamp >= 0 AND (zPos < 0 OR Timestamp = 12)",
            "xPos = 0 OR (Timestamp < 12 AND InhabitedTime = 0)",
            "(Timestamp = 0 OR DataVersion < 4) AND (Timestamp != 12 OR yPos < 2)",
            "!(zPos > 5 AND InhabitedTime > 0) AND Rectangle contains -30;2;5;9",
        ] {
            let expr = Query::parse(source).unwrap().expr;
            for region in [Region(-1, 0), Region(0, -1), Region(1, 2)] {
                for active in [
                    terrain,
                    terrain.intersect(Mask([0x58e7_9253_1d8a_f63b; 16])),
                ] {
                    // Before verification only the header and physical area
                    // are known. In particular, neither stored axis is known.
                    let (hits, pending) = expr.header_positions(region, terrain, active, &slots);
                    for (i, slot) in slots.iter().enumerate() {
                        let (x, z) = region.chunk(i);
                        let expected = expr
                            .resolve(&|phase, test| {
                                Ok(match test {
                                    Test::Number(name, op, n) if name == "timestamp" => {
                                        Some(op.compare(i64::from(slot.timestamp as i32), *n))
                                    }
                                    _ if phase == Phase::Position => Some(test.position(x, z)),
                                    _ => None,
                                })
                            })
                            .unwrap();
                        assert_eq!(
                            hits.contains(i),
                            active.contains(i) && expected == Some(true),
                            "header for {source} at {x},{z}"
                        );
                        assert_eq!(
                            pending.contains(i),
                            active.contains(i) && expected.is_none(),
                            "header for {source} at {x},{z}"
                        );
                    }
                    for flags in 0..12 {
                        let cached = super::Decoded {
                            activity: (flags & 1 != 0).then(|| Box::new(ticks)),
                            last_update: (flags & 2 != 0).then(|| Box::new(ticks.map(|v| -v))),
                            light: (flags & 1 == 0)
                                .then(|| Box::new(Mask([0x5555_3333_7777_0000; 16]))),
                            data_version: (flags >= 4).then(|| {
                                let mut versions = super::super::columns::OptionalInts::new();
                                for i in 0..1024 {
                                    let present = flags < 8 || i % 3 != 0;
                                    versions.record(i, present.then_some(2998 + (i % 5) as i32));
                                }
                                versions
                            }),
                            y_pos: (flags & 2 != 0).then(|| {
                                let mut heights = super::super::columns::OptionalInts::new();
                                for i in 0..1024 {
                                    heights.record(i, (i % 3 != 1).then_some((i % 7) as i32 - 4));
                                }
                                heights
                            }),
                            status: (flags & 2 != 0)
                                .then(|| Box::new(std::array::from_fn(|i| (i % 4) as u8))),
                        };
                        let header = (flags & 1 != 0).then_some(&slots);
                        let (hits, pending) =
                            expr.verified_positions(region, terrain, active, &cached, header);
                        for i in 0..1024 {
                            let (x, z) = region.chunk(i);
                            let expected = expr
                                .resolve(&|phase, test| {
                                    Ok(match test {
                                        Test::Number(name, op, n) if name == "timestamp" => header
                                            .map(|row| {
                                                op.compare(i64::from(row[i].timestamp as i32), *n)
                                            }),
                                        Test::Number(name, op, n) if name == "inhabitedtime" => {
                                            cached
                                                .activity
                                                .as_ref()
                                                .map(|row| op.compare(row[i], *n))
                                        }
                                        Test::Number(name, op, n) if name == "lastupdate" => cached
                                            .last_update
                                            .as_ref()
                                            .map(|row| op.compare(row[i], *n)),
                                        Test::Number(name, op, n) if name == "dataversion" => {
                                            (flags >= 4).then(|| {
                                                (flags < 8 || i % 3 != 0)
                                                    && op.compare(2998 + (i % 5) as i64, *n)
                                            })
                                        }
                                        Test::Number(name, op, n) if name == "ypos" => {
                                            (flags & 2 != 0).then(|| {
                                                i % 3 != 1 && op.compare((i % 7) as i64 - 4, *n)
                                            })
                                        }
                                        Test::Number(name, op, n) if name == "lightpopulated" => {
                                            cached.light.as_ref().map(|ones| {
                                                op.compare(i64::from(ones.contains(i)), *n)
                                            })
                                        }
                                        Test::Stages(stages) => cached
                                            .status
                                            .as_ref()
                                            .map(|row| stages.matches(i64::from(row[i]))),
                                        Test::Number(name, op, n) if name == "xpos" => {
                                            Some(op.compare(x.into(), *n))
                                        }
                                        Test::Number(name, op, n) if name == "zpos" => {
                                            Some(op.compare(z.into(), *n))
                                        }
                                        _ if phase == Phase::Position => Some(test.position(x, z)),
                                        _ => None,
                                    })
                                })
                                .unwrap();
                            assert_eq!(
                                hits.contains(i),
                                active.contains(i) && expected == Some(true),
                                "{source} at {x},{z}"
                            );
                            assert_eq!(
                                pending.contains(i),
                                active.contains(i) && expected.is_none(),
                                "{source} at {x},{z}"
                            );
                        }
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
            and(
                Query::parse("Rectangle !contains -25;18;-20;26")
                    .unwrap()
                    .expr,
                unknown(),
            ),
            or(
                omit(),
                Query::parse("Rectangle contains -31;25;-16;11")
                    .unwrap()
                    .expr,
            ),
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
