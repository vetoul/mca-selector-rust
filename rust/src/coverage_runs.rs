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
        for (&region, present) in world.regions.range(keys) {
            if region.1 < top || region.1 > bottom || present.is_empty() {
                continue;
            }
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
        if !self
            .bounds
            .is_some_and(|[x0, z0, x1, z1]| x0 <= left && z0 <= top && x1 >= right && z1 >= bottom)
        {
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
