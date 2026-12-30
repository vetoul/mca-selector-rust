//! Keep the display intensity of adjacent regions together. It depends only
//! on the world and committed selection, not the camera, palette or brush.
use super::{Mask, Region, Selection, Stroke, World};

// A fragmented overview can have a different intensity in every region.
// Stream batches at the limit instead of retaining a second world index.
const MAX_RUNS: usize = 1 << 17;
const _: () = assert!(size_of::<Run>() * MAX_RUNS <= 1536 * 1024);

#[derive(Clone, Copy)]
struct Run {
    first: Region,
    extra: u16,
    alpha: u8,
}

impl Run {
    fn last(self) -> i32 {
        self.first.1 + i32::from(self.extra)
    }
}

#[derive(Default)]
pub(super) struct Runs {
    bounds: Option<[i32; 4]>,
    occupied_rows: (i32, i32),
    data: Vec<Run>,
}

// Each class owns a disjoint alpha range. Only a fully selected region
// reaches 255. The largest alpha wins wherever markers overlap.
fn intensity(small: bool, density: u32, selected: u32) -> u8 {
    if selected != 0 {
        242 + (13 * selected / density) as u8
    } else if small {
        240
    } else {
        164 + (28 * density / 1024) as u8
    }
}

impl Runs {
    // Both indexes are ordered by X then Z. Walk each once, skipping empty
    // space even for worlds with outposts millions of chunks apart.
    fn scan(
        &mut self,
        world: &World,
        selection: &Selection,
        bounds: [i32; 4],
        mut flush: impl FnMut(&[Run]),
    ) {
        let [left, top, right, bottom] = bounds;
        let keys = Region(left, top)..=Region(right, bottom);
        let mut masks = selection.regions.range(keys.clone()).peekable();
        let small = world.regions.len() <= 128;
        self.data.clear();
        self.bounds = Some(bounds);
        self.occupied_rows = (i32::MAX, i32::MIN);
        for (&region, present) in world.regions.range(keys) {
            if region.1 < top || region.1 > bottom || present.is_empty() {
                continue;
            }
            self.occupied_rows.0 = self.occupied_rows.0.min(region.1);
            self.occupied_rows.1 = self.occupied_rows.1.max(region.1);
            while masks.peek().is_some_and(|(key, _)| **key < region) {
                masks.next();
            }
            let full = *present == Mask::FULL;
            let density = if full { 1024 } else { present.len() };
            let marked = masks
                .next_if(|(key, _)| **key == region)
                .map_or(0, |(_, mask)| {
                    if full {
                        mask.len()
                    } else {
                        mask.intersect(*present).len()
                    }
                });
            let selected = if selection.inverted {
                density - marked
            } else {
                marked
            };
            let alpha = intensity(small, density, selected);
            if let Some(prev) = self.data.last_mut()
                && prev.first.0 == region.0
                && prev.last() + 1 == region.1
                && prev.alpha == alpha
                && prev.extra < u16::MAX
            {
                prev.extra += 1;
                continue;
            }
            if self.data.len() == MAX_RUNS {
                flush(&self.data);
                self.data.clear();
                self.bounds = None;
            }
            self.data.push(Run {
                first: region,
                extra: 0,
                alpha,
            });
        }
    }

    pub(super) fn covers(&self, [left, top, right, bottom]: [i32; 4]) -> bool {
        self.bounds
            .is_some_and(|[x0, z0, x1, z1]| x0 <= left && z0 <= top && x1 >= right && z1 >= bottom)
    }

    /// Find the closest occupied region center in a covered window. A run
    /// contains consecutive nonempty rows, so only its nearest row can win.
    pub(super) fn nearest(
        &self,
        [left, top, right, bottom]: [i32; 4],
        (x, z): (f64, f64),
    ) -> Option<Region> {
        // Far above or below a thin strip of terrain, horizontal distance
        // alone would keep thousands of impossible candidates in the walk.
        let first = top.max(self.occupied_rows.0);
        let last = bottom.min(self.occupied_rows.1);
        if first > last {
            return None;
        }
        let center = |r: i32| f64::from(r) * 32. + 16.;
        let dz = z - z.clamp(center(first), center(last));
        let min_dz2 = dz * dz;
        let column = (x / 32.).floor() as i32;
        let row = (z / 32.).floor() as i32;
        let mid = self.data.partition_point(|run| run.first.0 < column);
        let mut best = None;
        let mut distance = f64::INFINITY;
        let mut visit = |run: &Run| {
            let Region(rx, rz) = run.first;
            let dx = center(rx) - x;
            let dx2 = dx * dx;
            // Both walks move away from the pointer. Keep equality for
            // ties, which the original X-then-Z traversal resolved by key.
            if rx < left || rx > right || dx2 + min_dz2 > distance {
                return false;
            }
            let start = top.max(rz);
            let end = bottom.min(run.last());
            if start <= end {
                let squared = |rz| {
                    let dz = center(rz) - z;
                    dx2 + dz * dz
                };
                let mut nearest = row.clamp(start, end);
                let d = squared(nearest);
                // Even just beyond a row boundary a large horizontal
                // distance can round the two squared distances to a tie.
                if nearest > start && squared(nearest - 1) == d {
                    nearest -= 1;
                }
                let candidate = Region(rx, nearest);
                if d < distance || (d == distance && Some(candidate) < best) {
                    distance = d;
                    best = Some(candidate);
                }
            }
            true
        };
        self.data[mid..].iter().all(&mut visit);
        self.data[..mid].iter().rev().all(visit);
        best
    }

    pub(super) fn visit(
        &mut self,
        world: &World,
        selection: &Selection,
        stroke: Option<&Stroke>,
        view: [i32; 4],
        mut paint: impl FnMut(i32, i32, i32, u8),
    ) -> usize {
        let [left, top, right, bottom] = view;
        let mut count = 0;
        let mut brush = stroke.map(|s| (s, s.touched_regions(view).peekable()));
        let mut emit = |runs: &[Run]| {
            let start = runs.partition_point(|run| run.first.0 < left);
            for &run in &runs[start..] {
                let Region(x, z) = run.first;
                if x > right {
                    break;
                }
                let mut first = top.max(z);
                let last = bottom.min(run.last());
                if first > last {
                    continue;
                }
                count += (last - first + 1) as usize;
                // Only split at touched locations. Recompute the exact
                // intersection there, including partial masks and erasures.
                if let Some((stroke, touched)) = &mut brush {
                    while let Some(&r) = touched.next_if(|&&r| r <= Region(x, last)) {
                        if r < Region(x, first) {
                            continue;
                        }
                        if r.1 > first {
                            paint(x, first, r.1 - 1, run.alpha);
                        }
                        let present = world.regions[&r];
                        let selected = stroke
                            .preview(r, selection.mask(r))
                            .intersect(present)
                            .len();
                        paint(
                            x,
                            r.1,
                            r.1,
                            intensity(world.regions.len() <= 128, present.len(), selected),
                        );
                        first = r.1 + 1;
                    }
                }
                if first <= last {
                    paint(x, first, last, run.alpha);
                }
            }
        };
        if !self.covers(view) {
            // Include a margin for short pans. Always clip to the original
            // view before counting regions or projecting their markers.
            let dx = (right - left) / 8;
            let dz = (bottom - top) / 8;
            self.scan(
                world,
                selection,
                [left - dx, top - dz, right + dx, bottom + dz],
                &mut emit,
            );
        }
        emit(&self.data);
        count
    }
}
