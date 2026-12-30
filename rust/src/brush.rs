//! Chunk and whole-region brush strokes, including zoom changes mid-drag.
use super::{Mask, Region, Selection, SelectionEdit, World, positions};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    Terrain,
    Positions,
    Rejected,
}

/// Keep only the cells touched by this stroke. Preview masks are combined on
/// visible tiles. A completed stroke creates one undo step independent of the
/// number of pointer events received during the drag.
pub struct Stroke {
    last: (i32, i32),
    pub(super) whole: bool,
    add: bool,
    scope: Scope,
    touched: Selection,
}
impl Stroke {
    pub fn new(cell: (i32, i32), whole: bool, add: bool, world: &World) -> Self {
        Self::begin(cell, whole, add, world, Scope::Terrain)
    }

    pub fn positions(cell: (i32, i32), whole: bool, add: bool, world: &World) -> Self {
        Self::begin(cell, whole, add, world, Scope::Positions)
    }

    fn begin(cell: (i32, i32), whole: bool, add: bool, world: &World, scope: Scope) -> Self {
        let mut stroke = Self {
            last: cell,
            whole,
            add,
            scope,
            touched: Selection::default(),
        };
        stroke.paint_to(cell, world);
        stroke
    }
    pub fn adds_chunks(&self) -> bool {
        self.add
    }

    pub fn rejected(&self) -> bool {
        self.scope == Scope::Rejected
    }

    pub fn extend(&mut self, cell: (i32, i32), world: &World) -> bool {
        if self.rejected() || cell == self.last {
            return false;
        }
        self.paint_to(cell, world);
        true
    }

    fn paint_to(&mut self, cell: (i32, i32), world: &World) {
        let shift = if self.whole { 5 } else { 0 };
        let start = (self.last.0 >> shift, self.last.1 >> shift);
        let target = (cell.0 >> shift, cell.1 >> shift);
        self.last = cell;

        // A user can zoom out or fit the entire world during a chunk stroke.
        // Keep its starting granularity, but skip large gaps between outposts.
        let steps = start.0.abs_diff(target.0).max(start.1.abs_diff(target.1));
        if self.scope == Scope::Positions {
            if steps as usize <= positions::LIMIT && positions::valid(cell) {
                self.walk(start, target, world);
                if self.touched.regions.len() <= positions::LIMIT {
                    return;
                }
            }
            // Reject the entire stroke, including segments already previewed.
            self.touched = Selection::default();
            self.scope = Scope::Rejected;
        } else if steps > 2048 && steps as usize > world.regions.len() {
            self.extend_sparse(start, target, world);
        } else {
            self.walk(start, target, world);
        }
    }

    fn walk(&mut self, (mut x, mut z): (i32, i32), target: (i32, i32), world: &World) {
        let dx = i64::from(target.0.abs_diff(x));
        let dz = -i64::from(target.1.abs_diff(z));
        let mut error = dx + dz;
        let step_x = if x < target.0 { 1 } else { -1 };
        let step_z = if z < target.1 { 1 } else { -1 };
        loop {
            if self.whole {
                let r = Region(x, z);
                if self.scope == Scope::Positions || world.regions.contains_key(&r) {
                    self.touched.set_mask(r, Mask::FULL)
                }
            } else {
                let (r, i) = Region::at(x, z);
                if self.scope == Scope::Positions
                    || world.regions.get(&r).is_some_and(|m| m.contains(i))
                {
                    self.touched.set(x, z, true)
                }
            }
            if (x, z) == target {
                break;
            }
            let twice = 2 * error;
            if twice >= dz {
                error += dz;
                x += step_x
            }
            if twice <= dx {
                error += dx;
                z += step_z
            }
        }
    }

    /// Visit only stored regions in the bounding box. The endpoints are in
    /// region coordinates for a whole-region brush, chunk coordinates otherwise.
    fn extend_sparse(&mut self, from: (i32, i32), to: (i32, i32), world: &World) {
        let steep = from.1.abs_diff(to.1) > from.0.abs_diff(to.0);
        let axes = |(x, z)| if steep { (z, x) } else { (x, z) };
        let (u0, v0) = axes(from);
        let (u1, v1) = axes(to);
        let run = u64::from(u0.abs_diff(u1));
        let rise = u64::from(v0.abs_diff(v1));
        // Round from the original start so exact half steps advance in
        // the stroke direction, even when entering a region from the right.
        // Products of two u32 differences plus half the run fit in u64.
        let minor_at = |u: i32| {
            let steps = u64::from(u.abs_diff(u0));
            let offset = (steps * rise + run / 2) / run;
            let signed = if v1 < v0 {
                -(offset as i64)
            } else {
                offset as i64
            };
            (i64::from(v0) + signed) as i32
        };

        let shift = if self.whole { 0 } else { 5 };
        let lo = Region(from.0.min(to.0) >> shift, from.1.min(to.1) >> shift);
        let hi = Region(from.0.max(to.0) >> shift, from.1.max(to.1) >> shift);
        for (&region, present) in world.regions.range(lo..=hi) {
            if !(lo.1..=hi.1).contains(&region.1) {
                continue;
            }
            let (column, row) = axes((region.0, region.1));
            if self.whole {
                if minor_at(column) == row {
                    self.touched.set_mask(region, Mask::FULL);
                }
                continue;
            }
            // Within a 32-chunk column the line can touch at most two rows.
            let first = (column << 5).max(u0.min(u1));
            let last = ((column << 5) | 31).min(u0.max(u1));
            let a = minor_at(first) >> 5;
            let b = minor_at(last) >> 5;
            if !(a.min(b)..=a.max(b)).contains(&row) {
                continue;
            }
            let mut paint = Mask::default();
            for u in first..=last {
                let v = minor_at(u);
                if v >> 5 == row {
                    let (x, z) = axes((u, v));
                    let (_, slot) = Region::at(x, z);
                    paint.set(slot, present.contains(slot));
                }
            }
            if !paint.is_empty() {
                self.touched.union_raw(region, paint);
            }
        }
    }

    // Source order matches the overview's vertical runs. The overview
    // intersects the Z range in each column when it clips those runs.
    pub(super) fn touched_regions(
        &self,
        [left, top, right, bottom]: [i32; 4],
    ) -> impl Iterator<Item = &Region> {
        self.touched
            .regions
            .range(Region(left, top)..=Region(right, bottom))
            .map(|(r, _)| r)
    }

    pub fn preview(&self, r: Region, current: Mask) -> Mask {
        let Some(paint) = self.touched.regions.get(&r) else {
            return current;
        };
        if self.add {
            Mask(std::array::from_fn(|i| current.0[i] | paint.0[i]))
        } else {
            current.intersect(paint.inverted())
        }
    }
    pub fn finish(self, base: &Selection) -> Option<SelectionEdit> {
        SelectionEdit::paint(
            base,
            self.add,
            self.touched.regions.into_iter().map(|(r, m)| (r, *m)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn freehand_stroke_is_continuous_and_invertible_across_region_zero() {
        let world = World {
            base: Default::default(),
            root: Default::default(),
            layers: Default::default(),
            revision: Default::default(),
            dimensions: vec![],
            dimension: 0,
            count: 2048,
            regions: [(Region(-1, 0), Mask::FULL), (Region(0, 0), Mask::FULL)].into(),
        };
        let mut stroke = Stroke::new((-5, 0), false, true, &world);
        stroke.extend((5, 10), &world);
        let apply = |stroke: Stroke, base: &Selection| {
            let mut next = Arc::new(base.clone());
            let mut count = world.count_selected(base);
            stroke
                .finish(base)
                .unwrap()
                .swap(&mut next, &mut count, Some(&world));
            assert_eq!(count, world.count_selected(&next));
            Arc::unwrap_or_clone(next)
        };
        let drawn = apply(stroke, &Selection::default());
        assert_eq!(world.count_selected(&drawn), 11);
        for i in 0..=10 {
            assert!(drawn.contains(i - 5, i))
        }
        let mut remove = Stroke::new((5, 10), false, false, &world);
        remove.extend((-5, 0), &world);
        assert_eq!(apply(remove, &drawn), Selection::default());
        let all = Selection {
            inverted: true,
            ..Default::default()
        };
        let mut regions = Stroke::new((-60, 1), true, false, &world);
        regions.extend((33, 4), &world);
        let erased = apply(regions, &all);
        assert_eq!(world.count_selected(&erased), 0);
        assert!(erased.contains(33, 4));
        assert!(
            Stroke::new((0, 0), false, true, &world)
                .finish(&all)
                .is_none()
        );
    }

    fn sparse_world() -> World {
        let mut world = World {
            base: Default::default(),
            root: Default::default(),
            layers: Default::default(),
            revision: Default::default(),
            dimensions: vec![],
            dimension: 0,
            count: 0,
            regions: Default::default(),
        };
        for x in -7..=7 {
            for z in -7..=7 {
                let mask = if (x + z) % 2 == 0 {
                    Mask::FULL
                } else {
                    Mask([0x93a1_76bc_5de8_912f; 16])
                };
                world.count += u64::from(mask.len());
                world.regions.insert(Region(x, z), mask);
            }
        }
        world
    }

    #[test]
    fn sparse_stroke_agrees_with_incremental_brush_in_all_directions() {
        let world = sparse_world();
        for whole in [true, false] {
            let units = |(x, z): (i32, i32)| if whole { (x >> 5, z >> 5) } else { (x, z) };
            for &Region(x, z) in world.regions.keys() {
                let start = (17, -15);
                let end = (x * 32 + 1, z * 32 + 17);
                if units(start) == units(end) {
                    continue;
                }
                for (a, b) in [(start, end), (end, start)] {
                    let mut direct = Stroke::new(a, whole, true, &world);
                    direct.extend(b, &world);
                    let mut sparse = Stroke::new(a, whole, true, &world);
                    sparse.extend_sparse(units(a), units(b), &world);
                    assert_eq!(
                        sparse.touched, direct.touched,
                        "{a:?} to {b:?}, whole={whole}"
                    );
                }
            }
        }
        let mut far = Stroke::new((-16_000_000, -8_000_000), true, true, &world);
        far.extend((16_000_000, 8_000_000), &world);
        assert!(far.touched.regions.contains_key(&Region(0, 0)));
        assert!(far.touched.regions.contains_key(&Region(-4, -2)));
        assert!(!far.touched.regions.contains_key(&Region(-4, 2)));
    }

    #[test]
    #[ignore = "compare long chunk brush segments after zooming out"]
    fn time_sparse_chunk_brush() {
        use std::time::Instant;

        let mut world = sparse_world();
        let start = (-1_800_000, -900_000);
        let end = (1_800_000, 900_000);
        for (x, z) in [start, end] {
            world.regions.insert(Region::at(x, z).0, Mask::FULL);
            world.count += 1024;
        }
        let measure = |sparse| {
            let mut brush = Stroke::new(start, false, true, &world);
            let now = Instant::now();
            if sparse {
                brush.extend(end, &world);
            } else {
                brush.walk(start, end, &world);
            }
            (now.elapsed(), brush.touched)
        };
        let mut direct = Vec::new();
        let mut indexed = Vec::new();
        for round in 0..=6 {
            let forward = round % 2 == 0;
            let (a, first) = measure(forward);
            let (b, second) = measure(!forward);
            assert_eq!(first, second);
            assert!(first.contains(start.0, start.1) && first.contains(end.0, end.1));
            assert!(first.contains(0, 0));
            if round > 0 {
                direct.push(if forward { b } else { a });
                indexed.push(if forward { a } else { b });
            }
        }
        direct.sort_unstable();
        indexed.sort_unstable();
        println!(
            "3,600,001 positions, {} regions, direct {direct:?}, indexed {indexed:?}",
            world.regions.len()
        );
    }

    #[test]
    fn zoom_changes_only_affect_the_next_selection() {
        use super::super::{Camera, Rect};
        let world = sparse_world();
        for whole in [false, true] {
            let mut camera = Camera {
                scale: if whole { 3. } else { 4. },
                ..Camera::default()
            };
            let brush = Stroke::new((0, 0), camera.region_mode(), true, &world);
            let rect = Rect {
                start: (0, 0),
                end: (1, 1),
                add: true,
                whole: camera.region_mode(),
            };
            camera.zoom((0., 0.), if whole { 2. } else { 0.5 });
            assert_eq!(camera.selection_region_mode(Some(rect), None), whole);
            assert_eq!(camera.selection_region_mode(None, Some(&brush)), whole);
            assert_eq!(camera.selection_region_mode(None, None), !whole);
        }
    }

    #[test]
    fn zooming_out_mid_stroke_keeps_only_present_chunks_and_prior_segments() {
        let world = sparse_world();
        let mut stroke = Stroke::new((10, 13), false, true, &world);
        stroke.extend((10, 10), &world);
        stroke.extend((i32::MIN, i32::MIN), &world);
        stroke.extend((i32::MAX, i32::MAX), &world);
        stroke.extend((i32::MAX, -3), &world);
        stroke.extend((i32::MIN, -3), &world);
        stroke.extend((-7, i32::MAX), &world);
        stroke.extend((-7, i32::MIN), &world);
        for (&r, mask) in &world.regions {
            let actual = stroke.preview(r, Mask::default());
            for i in 0..1024 {
                let (x, z) = r.chunk(i);
                let on_path = x == z || z == -3 || x == -7 || (x == 10 && (10..=13).contains(&z));
                assert_eq!(actual.contains(i), on_path && mask.contains(i), "{x}, {z}");
            }
        }
        assert!(
            stroke
                .touched
                .regions
                .keys()
                .all(|r| world.regions.contains_key(r))
        );
    }
}
