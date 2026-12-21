//! Choose how many source blocks each preview pixel covers. A 512-square
//! tile costs a MiB of raw pixels. Reserve space for visible terrain
//! first and reuse remaining space for nearby tiles during navigation.
use super::*;

use viewport::{Coverage, MAX_TERRAIN, TERRAIN_SCALE};
pub(super) const MAX_DETAIL: usize = 64;
const PIXELS: usize = mca_selector::tiles::WIDTH.pow(2);

/// Raw pixels retained by the map. Excludes staging buffers, the GPU
/// atlas, overlay values and the independent SQLite disk cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum Budget {
    MiB32 = 32,
    #[default]
    MiB64 = 64,
    MiB128 = 128,
    MiB256 = 256,
}

impl Budget {
    pub const ALL: [Self; 4] = [Self::MiB32, Self::MiB64, Self::MiB128, Self::MiB256];

    pub fn pixels(self) -> usize {
        self as usize * PIXELS
    }
}

#[derive(Clone, Copy)]
struct Plan {
    stride: usize,
    batch: usize,
}
impl Plan {
    fn new(count: usize, scale: f64, budget: Budget) -> Option<Self> {
        if count > MAX_TERRAIN {
            return None;
        }
        if count <= MAX_DETAIL.min(budget as usize) {
            return Some(Self {
                stride: 1,
                batch: 1,
            });
        }
        // Cover a chunk with at least one pixel. Avoid sampling many
        // more columns than the display can resolve at this scale.
        let stride = [2, 4, 8, 16].into_iter().find(|&n| {
            let pixels = PIXELS / n / n * count;
            if n == 16 {
                // All 8,192 visible regions fit in the smallest setting.
                pixels <= budget.pixels()
            } else {
                pixels <= budget.pixels() / 2 && scale * n as f64 >= 12.
            }
        })?;
        Some(Self {
            stride,
            batch: if count > 2048 { 16 } else { stride.min(8) },
        })
    }
    fn workers(self, workers: usize, overlay: bool) -> usize {
        // Coarse tiles have tiny upload buffers and no high-resolution atlas.
        // Leave at least half of a large Rayon pool free for filters and edits.
        if self.stride >= 8 && !overlay {
            (workers / 2).clamp(1, 12)
        } else if self.stride == 1 && workers >= 8 {
            // A view centered on a region corner needs all four neighbors.
            // Submit them together when half the pool can still run other jobs.
            4
        } else {
            workers.clamp(1, 3)
        }
    }
    fn pixels(self) -> usize {
        PIXELS / self.stride / self.stride
    }
}

/// Revisit the camera between regions. Holding this lock across decoding
/// or SQLite access would block input while a worker is reading a region.
#[derive(Default, Clone)]
pub(super) struct Demand(Arc<std::sync::Mutex<Option<View>>>);

#[derive(Clone, Copy)]
struct View {
    epoch: u64,
    stride: usize,
    bounds: [i32; 4],
}

impl Demand {
    pub(super) fn cancel(&self) {
        self.set(None);
    }

    fn set(&self, view: Option<View>) {
        *self.0.lock().unwrap() = view;
    }

    fn wants(&self, epoch: u64, stride: usize, Region(x, z): Region) -> bool {
        let Some(view) = *self.0.lock().unwrap() else {
            return false;
        };
        let [left, top, right, bottom] = view.bounds;
        view.epoch == epoch
            && view.stride == stride
            && (left..=right).contains(&x)
            && (top..=bottom).contains(&z)
    }
}

/// Reserve space for the entire viewport once, including outstanding
/// requests. Only offscreen tiles consume the remaining slots. Prefer
/// nearby terrain if a pan would put us over budget.
fn trim_offscreen<T>(
    images: &mut HashMap<Region, T>,
    [left, top, right, bottom]: [i32; 4],
    slots: usize,
) {
    if images.len() <= slots {
        return;
    }
    let visible = |r: Region| (left..=right).contains(&r.0) && (top..=bottom).contains(&r.1);
    if slots == 0 {
        images.retain(|&r, _| visible(r));
        return;
    }
    if images.keys().filter(|&&r| !visible(r)).nth(slots).is_none() {
        return;
    }
    let mut outside = Vec::new();
    for &r in images.keys().filter(|&&r| !visible(r)) {
        let dx = r.0.abs_diff(r.0.clamp(left, right));
        let dz = r.1.abs_diff(r.1.clamp(top, bottom));
        outside.push((u64::from(dx) + u64::from(dz), r));
    }
    outside.select_nth_unstable(slots);
    for &(_, region) in &outside[slots..] {
        images.remove(&region);
    }
}

impl Studio {
    pub(super) fn retained_pixels(&self) -> usize {
        self.images
            .values()
            .map(|img| PIXELS / img.stride / img.stride)
            .sum()
    }

    pub(super) fn preview_tiles(&mut self, headers: bool) -> (Vec<Tile>, Option<Coverage>) {
        let Some(w) = &self.world else {
            return (vec![], None);
        };
        let visible = if self.camera.scale < TERRAIN_SCALE {
            None
        } else {
            Some(self.visible.get(self.camera, w))
        };
        let Some(visible) = visible.filter(|v| v.len() <= MAX_TERRAIN) else {
            self.demand.cancel();
            self.ready_tiles = 0;
            let coverage = self.coverage_cache.get(
                self.camera,
                w,
                &self.selected,
                self.stroke.as_ref(),
                self.map.style.highlights(),
            );
            return (vec![], Some(coverage));
        };
        // Header masks were indexed on open. Do not queue cache reads,
        // decompression or structure scans when just showing occupancy.
        let budget = self.map.style.budget;
        let plan = if headers {
            None
        } else {
            Plan::new(visible.len(), self.camera.scale, budget)
        };
        let workers = plan.map_or(0, |p| {
            p.workers(rayon::current_num_threads(), self.map.active)
        });
        self.ready_tiles = if headers { visible.len() } else { 0 };
        let mut tiles = Vec::with_capacity(visible.len());
        let can_queue = matches!(self.cache_clear, CacheClear::Idle);
        let bounds = self.camera.region_bounds();
        self.demand.set(plan.filter(|_| can_queue).map(|p| View {
            epoch: self.epoch,
            stride: p.stride,
            bounds,
        }));
        let mut queue = Vec::new();
        let mut extra = plan.map_or(0, |p| budget.pixels() - visible.len() * p.pixels());
        // Keep offscreen textures only while there is room for the entire
        // viewport. A replacement request leaves its coarse tile on screen.
        if let Some(p) = plan {
            let capacity = (budget.pixels() / p.pixels()).min(MAX_TERRAIN);
            let mixed = self.images.values().any(|img| img.stride != p.stride);
            let spare = if mixed { 0 } else { capacity - visible.len() };
            trim_offscreen(&mut self.images, bounds, spare);
        }
        for &(r, present) in visible {
            let mut image = None;
            if let Some(p) = plan {
                if let Some(img) = self.images.get(&r) {
                    let surplus = (PIXELS / img.stride / img.stride).saturating_sub(p.pixels());
                    if surplus <= extra {
                        extra -= surplus;
                        self.ready_tiles += usize::from(img.stride == p.stride);
                        image = Some(img.image.clone());
                    } else {
                        self.images.remove(&r);
                    }
                }
                if can_queue
                    && self.batches < workers
                    && queue.len() < (workers - self.batches) * p.batch
                    && self.images.get(&r).is_none_or(|img| img.stride != p.stride)
                    && !self.failed.contains(&r)
                    && self.pending.insert((self.epoch, r))
                {
                    queue.push(r);
                }
            }
            let mask = self.selected.mask(r);
            tiles.push(Tile {
                region: r,
                present,
                selected: self.stroke.as_ref().map_or(mask, |s| s.preview(r, mask)),
                image,
            });
        }
        if let Some(p) = plan {
            // A single batch can finish on the CPU before device startup.
            // Large views keep rendering while wgpu initializes in parallel.
            if p.stride == 1
                && self.map.active
                && !self.map.overlay.smooth
                && visible.len() > workers
                && !queue.is_empty()
            {
                mca_selector::gpu::warm_overlay_pipeline();
            }
            for group in queue.chunks(p.batch) {
                let (tx, world, epoch, overlay, display, regions) = (
                    self.tx.clone(),
                    w.clone(),
                    self.epoch,
                    self.map.current(),
                    self.display,
                    group.to_vec(),
                );
                let demand = self.demand.clone();
                self.batches += 1;
                rayon::spawn(move || {
                    let rendered =
                        jobs::render_batch(&world, &regions, overlay, display, p.stride, |r| {
                            demand.wants(epoch, p.stride, r)
                        });
                    let _ = tx.try_send(Message::Tiles {
                        epoch,
                        requested: regions,
                        rendered,
                    });
                });
            }
        }
        (tiles, None)
    }
}

#[cfg(test)]
mod tests {
    use super::{Budget, MAX_TERRAIN, Plan};
    #[test]
    fn batches_follow_the_latest_bounds_resolution_and_world() {
        use super::{Demand, Region, View};
        let demand = Demand::default();
        let worker = demand.clone();
        let view = View {
            epoch: 7,
            stride: 16,
            bounds: [-1, -2, 2, 0],
        };
        demand.set(Some(view));
        let first = Region(-1, -2);
        let last = Region(2, 0);
        assert!(worker.wants(7, 16, first) && worker.wants(7, 16, last));
        assert!(!worker.wants(7, 16, Region(3, 0)));
        demand.set(Some(View {
            bounds: [0, 0, 4, 4],
            ..view
        }));
        assert!(!worker.wants(7, 16, first) && worker.wants(7, 16, last));
        demand.set(Some(View { stride: 1, ..view }));
        assert!(!worker.wants(7, 16, last) && worker.wants(7, 1, last));
        demand.set(Some(View { epoch: 8, ..view }));
        assert!(!worker.wants(7, 16, last));
        demand.cancel();
        assert!(!worker.wants(8, 16, last));
    }
    #[test]
    fn keep_visible_and_nearby_tiles_until_the_limit() {
        use super::{Region, trim_offscreen};
        use std::collections::HashMap;

        let mut images: HashMap<_, _> = (-6..=6).map(|x| (Region(x, 0), ())).collect();
        trim_offscreen(&mut images, [-2, 0, 2, 0], 4);
        assert_eq!(images.len(), 9);
        for x in -4..=4 {
            assert!(images.contains_key(&Region(x, 0)));
        }
        trim_offscreen(&mut images, [0, 0, 4, 0], 4);
        assert_eq!(images.len(), 9);
        trim_offscreen(&mut images, [1, 0, 4, 0], 0);
        assert_eq!(images.len(), 4);
        trim_offscreen(&mut images, [5, 5, 7, 7], 0);
        assert!(images.is_empty());
    }

    #[test]
    fn reserve_for_pending_tiles_without_evicting_overlapping_views() {
        use super::{Region, trim_offscreen};
        use std::collections::HashMap;
        for budget in Budget::ALL {
            let mut images = HashMap::new();
            for center in (-3..=3).chain((-3..3).rev()) {
                let bounds = [center - 3, -2, center + 2, 1];
                trim_offscreen(&mut images, bounds, budget as usize - 24);
                for x in bounds[0]..=bounds[2] {
                    for z in bounds[1]..=bounds[3] {
                        images.insert(Region(x, z), ());
                    }
                }
                assert!(images.len() <= budget as usize);
            }
            assert_eq!(images.len(), (budget as usize).min(48));
        }
    }

    #[test]
    fn parallel_detail_reserves_workers_for_other_jobs() {
        let detail = Plan::new(4, 16., Budget::MiB32).unwrap();
        let coarse = Plan::new(4096, 0.25, Budget::MiB32).unwrap();
        for n in 1..=32 {
            for overlay in [false, true] {
                assert_eq!(
                    detail.workers(n, overlay),
                    if n >= 8 { 4 } else { n.min(3) }
                );
            }
            assert_eq!(coarse.workers(n, true), n.min(3));
        }
    }

    #[test]
    fn bound_texture_residency() {
        for budget in Budget::ALL {
            for n in 1..=MAX_TERRAIN {
                for scale in [0.25, 0.4, 0.67, 1., 2., 4., 6., 10., 160.] {
                    let p = Plan::new(n, scale, budget).unwrap();
                    assert!(p.pixels() * n <= budget.pixels());
                    assert!(p.stride <= 16 && p.stride.is_power_of_two());
                    assert!(p.batch <= 16);
                    assert_eq!(p.workers(1, false), 1);
                    assert!(p.workers(32, true) <= if p.stride == 1 { 4 } else { 3 });
                    assert!(p.workers(32, false) <= 12);
                    assert!(p.pixels() * p.batch <= super::PIXELS);
                }
            }
            assert_eq!(Plan::new(1024, 0.67, budget).unwrap().stride, 16);
            assert!(Plan::new(MAX_TERRAIN + 1, 0.4, budget).is_none());
        }
    }
}
